//! mediasoup-client 3.21.0's `RemoteSdp` and `RemoteMediaSection`: the SFU's side of each
//! negotiation, synthesised from transport and RTP parameters.
//! Ported from mediasoup-client (ISC License, Copyright © 2015, Iñaki Baz Castillo).

use std::collections::HashMap;

use super::{
    Candidate, Extmap, Fingerprint, Fmtp, Group, MediaDescription, Msid, Origin, Rid, RtcpFb,
    Rtpmap, SessionDescription, Simulcast, Ssrc, SsrcGroup, write,
};
use crate::rtp::{
    DtlsParameters, DtlsRole, IceCandidate, IceParameters, MediaKind, ParamValue, Parameters,
    RtcpFeedback, RtpCodecParameters, RtpParameters,
};

pub const MEDIASOUP_CLIENT_VERSION: &str = "3.21.0";
const DEPENDENCY_DESCRIPTOR_URI: &str =
    "https://aomediacodec.github.io/av1-rtp-spec/#dependency-descriptor-rtp-header-extension";

/// mediasoup-client's `ProducerCodecOptions`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodecOptions {
    pub opus_stereo: Option<bool>,
    pub opus_fec: Option<bool>,
    pub opus_dtx: Option<bool>,
    pub opus_max_playback_rate: Option<u32>,
    pub opus_max_average_bitrate: Option<u32>,
    pub opus_ptime: Option<u32>,
    pub opus_nack: Option<bool>,
    pub video_google_start_bitrate: Option<u32>,
    pub video_google_max_bitrate: Option<u32>,
    pub video_google_min_bitrate: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Answer,
    Offer,
}

#[derive(Debug, Clone)]
struct MediaSection {
    kind: SectionKind,
    object: MediaDescription,
}

fn codec_name(mime: &str) -> String {
    mime.split_once('/')
        .map(|(_, n)| n.to_string())
        .unwrap_or_default()
}

fn bool_param(b: bool) -> ParamValue {
    ParamValue::Int(i64::from(b))
}

impl MediaSection {
    fn base(
        kind: SectionKind,
        ice: Option<&IceParameters>,
        candidates: Option<&[IceCandidate]>,
        dtls: Option<&DtlsParameters>,
    ) -> Self {
        let mut s = MediaSection {
            kind,
            object: MediaDescription::default(),
        };
        if let Some(ice) = ice {
            s.set_ice_parameters(ice);
        }
        if let Some(candidates) = candidates {
            s.object.candidates = Some(
                candidates
                    .iter()
                    .map(|c| Candidate {
                        foundation: c.foundation.clone(),
                        component: 1,
                        ip: c
                            .address
                            .clone()
                            .or_else(|| c.ip.clone())
                            .unwrap_or_default(),
                        port: c.port,
                        priority: c.priority,
                        transport: c.protocol.clone(),
                        kind: c.kind.clone(),
                        tcptype: c.tcp_type.clone(),
                    })
                    .collect(),
            );
            s.object.end_of_candidates = Some("end-of-candidates".into());
            s.object.ice_options = Some("renomination".into());
        }
        if let Some(dtls) = dtls {
            s.set_dtls_role(dtls.role);
        }
        s
    }

    fn mid(&self) -> String {
        self.object.mid.clone().unwrap_or_default()
    }

    fn closed(&self) -> bool {
        self.object.port == 0
    }

    fn set_ice_parameters(&mut self, ice: &IceParameters) {
        self.object.ice_ufrag = Some(ice.username_fragment.clone());
        self.object.ice_pwd = Some(ice.password.clone());
    }

    fn set_dtls_role(&mut self, role: Option<DtlsRole>) {
        match self.kind {
            SectionKind::Offer => self.object.setup = Some("actpass".into()),
            SectionKind::Answer => match role {
                Some(DtlsRole::Client) => self.object.setup = Some("active".into()),
                Some(DtlsRole::Server) => self.object.setup = Some("passive".into()),
                Some(DtlsRole::Auto) => self.object.setup = Some("actpass".into()),
                None => {}
            },
        }
    }

    fn pause(&mut self) {
        self.object.direction = Some("inactive".into());
    }

    fn resume(&mut self) {
        self.object.direction = Some(match self.kind {
            SectionKind::Answer => "recvonly".into(),
            SectionKind::Offer => "sendonly".into(),
        });
    }

    fn close(&mut self) {
        self.pause();
        let o = &mut self.object;
        o.port = 0;
        o.candidates = None;
        o.end_of_candidates = None;
        o.ice_ufrag = None;
        o.ice_pwd = None;
        o.ice_options = None;
        o.rtp.clear();
        o.fmtp.clear();
        o.rtcp_fb = None;
        o.ssrcs = None;
        o.ssrc_groups = None;
        o.simulcast = None;
        o.simulcast_03 = None;
        o.rids = None;
        o.extmap_allow_mixed = None;
    }

    #[allow(clippy::too_many_arguments)]
    fn answer(
        ice: Option<&IceParameters>,
        candidates: Option<&[IceCandidate]>,
        dtls: Option<&DtlsParameters>,
        offer: &MediaDescription,
        offer_rtp: &mut RtpParameters,
        answer_rtp: &RtpParameters,
        codec_options: Option<&CodecOptions>,
    ) -> Self {
        let mut s = Self::base(SectionKind::Answer, ice, candidates, dtls);
        let o = &mut s.object;
        o.mid = offer.mid.clone();
        o.kind = offer.kind.clone();
        o.protocol = offer.protocol.clone();
        o.connection = Some((4, "127.0.0.1".into()));
        o.port = 7;
        if offer.kind == "audio" || offer.kind == "video" {
            o.direction = Some("recvonly".into());
            let mut rtcp_fb = Vec::new();
            for codec in &answer_rtp.codecs {
                o.rtp.push(Rtpmap {
                    payload: codec.payload_type,
                    codec: codec_name(&codec.mime_type),
                    rate: Some(codec.clock_rate),
                    encoding: codec.channels.filter(|c| *c > 1),
                });
                let mut params = codec.parameters.clone();
                let mut feedback = codec.rtcp_feedback.clone();
                if let Some(opts) = codec_options {
                    apply_codec_options(codec, offer_rtp, opts, &mut params, &mut feedback);
                }
                let config = super::write_params(&params);
                if !config.is_empty() {
                    o.fmtp.push(Fmtp {
                        payload: codec.payload_type,
                        config,
                    });
                }
                for fb in feedback {
                    rtcp_fb.push(RtcpFb {
                        payload: codec.payload_type.to_string(),
                        kind: fb.kind,
                        subtype: fb.parameter,
                    });
                }
            }
            o.rtcp_fb = Some(rtcp_fb);
            o.payloads = join_payloads(&answer_rtp.codecs);
            let offered = offer.ext.as_deref().unwrap_or_default();
            o.ext = Some(
                answer_rtp
                    .header_extensions
                    .iter()
                    .filter(|e| offered.iter().any(|l| l.uri == e.uri))
                    .map(|e| Extmap {
                        value: e.id,
                        uri: e.uri.clone(),
                        ..Default::default()
                    })
                    .collect(),
            );
            if offer.extmap_allow_mixed.as_deref() == Some("extmap-allow-mixed") {
                o.extmap_allow_mixed = Some("extmap-allow-mixed".into());
            }
            let recv_rids = || -> Vec<Rid> {
                offer
                    .rids
                    .iter()
                    .flatten()
                    .filter(|r| r.direction == "send")
                    .map(|r| Rid {
                        id: r.id.clone(),
                        direction: "recv".into(),
                        params: None,
                    })
                    .collect()
            };
            if let Some(sim) = &offer.simulcast {
                o.simulcast = Some(Simulcast {
                    dir1: "recv".into(),
                    list1: sim.list1.clone(),
                    dir2: None,
                    list2: None,
                });
                o.rids = Some(recv_rids());
            } else if let Some(sim) = &offer.simulcast_03 {
                o.simulcast_03 = Some(sim.replace("send", "recv"));
                o.rids = Some(recv_rids());
            }
            o.rtcp_mux = Some("rtcp-mux".into());
            o.rtcp_rsize = Some("rtcp-rsize".into());
        }
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn offer(
        ice: Option<&IceParameters>,
        candidates: Option<&[IceCandidate]>,
        dtls: Option<&DtlsParameters>,
        mid: &str,
        kind: MediaKind,
        offer_rtp: &RtpParameters,
        stream_id: &str,
        track_id: &str,
    ) -> Self {
        let mut s = Self::base(SectionKind::Offer, ice, candidates, dtls);
        let o = &mut s.object;
        o.mid = Some(mid.to_string());
        o.kind = kind.as_str().to_string();
        o.connection = Some((4, "127.0.0.1".into()));
        o.protocol = "UDP/TLS/RTP/SAVPF".into();
        o.port = 7;
        o.extmap_allow_mixed = Some("extmap-allow-mixed".into());
        o.direction = Some("sendonly".into());
        o.msid = Some(vec![Msid {
            id: stream_id.into(),
            appdata: track_id.into(),
        }]);
        let mut rtcp_fb = Vec::new();
        for codec in &offer_rtp.codecs {
            o.rtp.push(Rtpmap {
                payload: codec.payload_type,
                codec: codec_name(&codec.mime_type),
                rate: Some(codec.clock_rate),
                encoding: codec.channels.filter(|c| *c > 1),
            });
            let config = super::write_params(&codec.parameters);
            if !config.is_empty() {
                o.fmtp.push(Fmtp {
                    payload: codec.payload_type,
                    config,
                });
            }
            for fb in &codec.rtcp_feedback {
                rtcp_fb.push(RtcpFb {
                    payload: codec.payload_type.to_string(),
                    kind: fb.kind.clone(),
                    subtype: fb.parameter.clone(),
                });
            }
        }
        o.rtcp_fb = Some(rtcp_fb);
        o.payloads = join_payloads(&offer_rtp.codecs);
        o.ext = Some(
            offer_rtp
                .header_extensions
                .iter()
                .map(|e| Extmap {
                    value: e.id,
                    uri: e.uri.clone(),
                    ..Default::default()
                })
                .collect(),
        );
        o.rtcp_mux = Some("rtcp-mux".into());
        o.rtcp_rsize = Some("rtcp-rsize".into());
        let encoding = offer_rtp.encodings.first();
        let ssrc = encoding.and_then(|e| e.ssrc);
        let rtx = encoding.and_then(|e| e.rtx).map(|r| r.ssrc);
        let cname = offer_rtp.rtcp.cname.clone().filter(|c| !c.is_empty());
        let mut ssrcs = Vec::new();
        let mut groups = Vec::new();
        if let (Some(ssrc), Some(cname)) = (ssrc, &cname) {
            ssrcs.push(Ssrc {
                id: ssrc,
                attribute: "cname".into(),
                value: Some(cname.clone()),
            });
        }
        if let Some(rtx) = rtx {
            if let Some(cname) = &cname {
                ssrcs.push(Ssrc {
                    id: rtx,
                    attribute: "cname".into(),
                    value: Some(cname.clone()),
                });
            }
            if let Some(ssrc) = ssrc {
                groups.push(SsrcGroup {
                    semantics: "FID".into(),
                    ssrcs: format!("{ssrc} {rtx}"),
                });
            }
        }
        o.ssrcs = Some(ssrcs);
        o.ssrc_groups = Some(groups);
        s
    }
}

fn join_payloads(codecs: &[RtpCodecParameters]) -> String {
    codecs
        .iter()
        .map(|c| c.payload_type.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn apply_codec_options(
    codec: &RtpCodecParameters,
    offer_rtp: &mut RtpParameters,
    opts: &CodecOptions,
    params: &mut Parameters,
    feedback: &mut Vec<RtcpFeedback>,
) {
    let mime = codec.mime_type.to_ascii_lowercase();
    let offer_codec = offer_rtp
        .codecs
        .iter_mut()
        .find(|c| c.payload_type == codec.payload_type);
    match mime.as_str() {
        "audio/opus" | "audio/multiopus" => {
            let Some(offer_codec) = offer_codec else {
                return;
            };
            if let Some(v) = opts.opus_stereo {
                offer_codec
                    .parameters
                    .insert("sprop-stereo".into(), bool_param(v));
                params.insert("stereo".into(), bool_param(v));
            }
            if let Some(v) = opts.opus_fec {
                offer_codec
                    .parameters
                    .insert("useinbandfec".into(), bool_param(v));
                params.insert("useinbandfec".into(), bool_param(v));
            }
            if let Some(v) = opts.opus_dtx {
                offer_codec
                    .parameters
                    .insert("usedtx".into(), bool_param(v));
                params.insert("usedtx".into(), bool_param(v));
            }
            if let Some(v) = opts.opus_max_playback_rate {
                params.insert("maxplaybackrate".into(), ParamValue::Int(v.into()));
            }
            if let Some(v) = opts.opus_max_average_bitrate {
                params.insert("maxaveragebitrate".into(), ParamValue::Int(v.into()));
            }
            if let Some(v) = opts.opus_ptime {
                offer_codec
                    .parameters
                    .insert("ptime".into(), ParamValue::Int(v.into()));
                params.insert("ptime".into(), ParamValue::Int(v.into()));
            }
            if opts.opus_nack != Some(true) {
                offer_codec
                    .rtcp_feedback
                    .retain(|fb| fb.kind != "nack" || !fb.param().is_empty());
                feedback.retain(|fb| fb.kind != "nack" || !fb.param().is_empty());
            }
        }
        "video/vp8" | "video/vp9" | "video/h264" | "video/h265" | "video/av1" => {
            if let Some(v) = opts.video_google_start_bitrate {
                params.insert("x-google-start-bitrate".into(), ParamValue::Int(v.into()));
            }
            if let Some(v) = opts.video_google_max_bitrate {
                params.insert("x-google-max-bitrate".into(), ParamValue::Int(v.into()));
            }
            if let Some(v) = opts.video_google_min_bitrate {
                params.insert("x-google-min-bitrate".into(), ParamValue::Int(v.into()));
            }
        }
        _ => {}
    }
}

/// The remote side of one mediasoup transport's PeerConnection.
#[derive(Debug, Clone)]
pub struct RemoteSdp {
    ice: Option<IceParameters>,
    candidates: Option<Vec<IceCandidate>>,
    dtls: Option<DtlsParameters>,
    sections: Vec<MediaSection>,
    mid_to_index: HashMap<String, usize>,
    first_mid: Option<String>,
    sdp: SessionDescription,
}

/// Where the next send m-section goes: a closed one is reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextSection {
    pub idx: usize,
    pub reuse_mid: Option<String>,
}

impl RemoteSdp {
    pub fn new(ice: IceParameters, candidates: Vec<IceCandidate>, dtls: DtlsParameters) -> Self {
        let mut sdp = SessionDescription {
            version: 0,
            origin: Origin {
                username: format!("mediasoup-client-v{MEDIASOUP_CLIENT_VERSION}"),
                session_id: "10000".into(),
                session_version: 0,
                net_type: "IN".into(),
                ip_ver: 4,
                address: "0.0.0.0".into(),
            },
            name: "-".into(),
            timing: (0, 0),
            ice_options: Some("ice2".into()),
            ..Default::default()
        };
        if ice.ice_lite == Some(true) {
            sdp.icelite = Some("ice-lite".into());
        }
        sdp.msid_semantic = Some(("WMS".into(), "*".into()));
        if let Some(fp) = dtls.fingerprints.last() {
            sdp.fingerprint = Some(Fingerprint {
                kind: fp.algorithm.clone(),
                hash: fp.value.clone(),
            });
        }
        sdp.groups = vec![Group {
            kind: "BUNDLE".into(),
            mids: String::new(),
        }];
        Self {
            ice: Some(ice),
            candidates: Some(candidates),
            dtls: Some(dtls),
            sections: Vec::new(),
            mid_to_index: HashMap::new(),
            first_mid: None,
            sdp,
        }
    }

    pub fn update_ice_parameters(&mut self, ice: IceParameters) {
        self.sdp.icelite = (ice.ice_lite == Some(true)).then(|| "ice-lite".into());
        for s in &mut self.sections {
            s.set_ice_parameters(&ice);
        }
        self.ice = Some(ice);
    }

    pub fn update_dtls_role(&mut self, role: DtlsRole) {
        if let Some(d) = self.dtls.as_mut() {
            d.role = Some(role);
        }
        for s in &mut self.sections {
            s.set_dtls_role(Some(role));
        }
    }

    pub fn set_session_extmap_allow_mixed(&mut self) {
        self.sdp.extmap_allow_mixed = Some("extmap-allow-mixed".into());
    }

    pub fn next_media_section_idx(&self) -> NextSection {
        match self.sections.iter().position(MediaSection::closed) {
            Some(idx) => NextSection {
                idx,
                reuse_mid: Some(self.sections[idx].mid()),
            },
            None => NextSection {
                idx: self.sections.len(),
                reuse_mid: None,
            },
        }
    }

    /// `send()`: the answer m-section for a producer. Codec options may add parameters to
    /// `offer_rtp` (they are then sent to the SFU), as in mediasoup-client.
    pub fn send(
        &mut self,
        offer_media: &MediaDescription,
        reuse_mid: Option<&str>,
        offer_rtp: &mut RtpParameters,
        answer_rtp: &RtpParameters,
        codec_options: Option<&CodecOptions>,
    ) -> Result<(), String> {
        let mut section = MediaSection::answer(
            self.ice.as_ref(),
            self.candidates.as_deref(),
            self.dtls.as_ref(),
            offer_media,
            offer_rtp,
            answer_rtp,
            codec_options,
        );
        let dd_codec = section
            .object
            .rtp
            .iter()
            .any(|r| matches!(r.codec.to_ascii_lowercase().as_str(), "av1" | "h264"));
        if !dd_codec && let Some(ext) = section.object.ext.as_mut() {
            ext.retain(|e| e.uri != DEPENDENCY_DESCRIPTOR_URI);
        }
        let mid = section.mid();
        if let Some(reuse) = reuse_mid {
            self.replace_section(section, Some(reuse))
        } else if !self.mid_to_index.contains_key(&mid) {
            self.add_section(section);
            Ok(())
        } else {
            self.replace_section(section, None)
        }
    }

    /// `receive()`: an offer m-section for a consumer.
    pub fn receive(
        &mut self,
        mid: &str,
        kind: MediaKind,
        offer_rtp: &RtpParameters,
        stream_id: &str,
        track_id: &str,
    ) -> Result<(), String> {
        self.set_session_extmap_allow_mixed();
        let section = MediaSection::offer(
            self.ice.as_ref(),
            self.candidates.as_deref(),
            self.dtls.as_ref(),
            mid,
            kind,
            offer_rtp,
            stream_id,
            track_id,
        );
        let old = self
            .sections
            .iter()
            .find(|s| s.closed() && s.object.kind == kind.as_str())
            .map(MediaSection::mid);
        match old {
            Some(old_mid) => self.replace_section(section, Some(&old_mid)),
            None => {
                self.add_section(section);
                Ok(())
            }
        }
    }

    pub fn pause_media_section(&mut self, mid: &str) -> Result<(), String> {
        self.find_mut(mid)?.pause();
        Ok(())
    }

    pub fn resume_media_section(&mut self, mid: &str) -> Result<(), String> {
        self.find_mut(mid)?.resume();
        Ok(())
    }

    /// Closes an m-section; the first one is only disabled since it carries the bundle.
    /// Returns whether it was closed.
    pub fn close_media_section(&mut self, mid: &str) -> Result<bool, String> {
        if self.first_mid.as_deref() == Some(mid) {
            self.find_mut(mid)?.pause();
            return Ok(false);
        }
        self.find_mut(mid)?.close();
        self.regenerate_bundle_mids();
        Ok(true)
    }

    /// `getSdp()`: bumps the session version and writes the description.
    pub fn get_sdp(&mut self) -> String {
        self.sdp.origin.session_version += 1;
        self.sdp.media = self.sections.iter().map(|s| s.object.clone()).collect();
        write(&self.sdp)
    }

    fn find_mut(&mut self, mid: &str) -> Result<&mut MediaSection, String> {
        let idx = *self
            .mid_to_index
            .get(mid)
            .ok_or_else(|| format!("no media section found with mid '{mid}'"))?;
        Ok(&mut self.sections[idx])
    }

    fn add_section(&mut self, section: MediaSection) {
        if self.first_mid.is_none() {
            self.first_mid = Some(section.mid());
        }
        self.mid_to_index.insert(section.mid(), self.sections.len());
        self.sections.push(section);
        self.regenerate_bundle_mids();
    }

    fn replace_section(
        &mut self,
        section: MediaSection,
        reuse_mid: Option<&str>,
    ) -> Result<(), String> {
        match reuse_mid {
            Some(reuse) => {
                let idx = *self
                    .mid_to_index
                    .get(reuse)
                    .ok_or_else(|| format!("no media section found for reuseMid '{reuse}'"))?;
                let old_mid = self.sections[idx].mid();
                self.mid_to_index.remove(&old_mid);
                self.mid_to_index.insert(section.mid(), idx);
                self.sections[idx] = section;
                self.regenerate_bundle_mids();
            }
            None => {
                let mid = section.mid();
                let idx = *self
                    .mid_to_index
                    .get(&mid)
                    .ok_or_else(|| format!("no media section found with mid '{mid}'"))?;
                self.sections[idx] = section;
            }
        }
        Ok(())
    }

    fn regenerate_bundle_mids(&mut self) {
        if self.dtls.is_none() {
            return;
        }
        let mids = self
            .sections
            .iter()
            .filter(|s| !s.closed())
            .map(MediaSection::mid)
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(g) = self.sdp.groups.first_mut() {
            g.mids = mids;
        }
    }
}
