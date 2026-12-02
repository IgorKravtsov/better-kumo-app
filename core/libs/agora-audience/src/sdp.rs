//! The gateway's side of the one PeerConnection, synthesised as AgoraRTC 4.19.2's `RemoteSDP`
//! (inside `P2PConnection.connect`) does: the gateway is ICE-lite, sends from the edge's
//! address, and never sends SDP itself; the client turns the ORTC-like parameters of
//! `join_v3`'s answer into a description, and adds an m-section per subscribed track with the
//! publisher's SSRC (from `on_add_*_stream`).
//!
//! Naming follows the gateway's point of view, as the SDK's: [`RemoteSdp::send`] is the
//! gateway sending us a track (a subscription), [`RemoteSdp::stop_sending`] its end.

use serde_json::{Value, json};

use crate::caps::{Codec, Extension, Merged, RtpCapabilities};
use webrtc_engine::sdp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub foundation: String,
    pub transport: String,
    pub priority: String,
    pub ip: String,
    pub port: String,
    pub kind: String,
}

/// The gateway's transport: `QP(joinResponse.ortc, gatewayAddress)`.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteTransport {
    pub ice_ufrag: String,
    pub ice_pwd: String,
    /// `(algorithm, fingerprint)`.
    pub fingerprints: Vec<(String, String)>,
    pub candidates: Vec<Candidate>,
    /// `a=setup` from the gateway's DTLS role.
    pub setup: String,
    pub cname: Option<String>,
    pub capabilities: Merged,
}

/// Whether a string from the gateway can go into the SDP as one field: printable ASCII without
/// spaces (a space splits a field, a CR or LF adds a line).
pub fn sdp_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_graphic())
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl RemoteTransport {
    /// `QP`: with the edge's address from the access point, the only candidate is that
    /// address over UDP (and its IPv6); otherwise the gateway's own candidates.
    pub fn from_ortc(
        ortc: &Value,
        edge: Option<(&str, u16, Option<&str>)>,
    ) -> Result<Self, String> {
        let ice = ortc.get("iceParameters").ok_or("no iceParameters")?;
        let dtls = ortc.get("dtlsParameters").ok_or("no dtlsParameters")?;
        let host = |ip: &str, port: u16| Candidate {
            foundation: "udpcandidate".into(),
            transport: "udp".into(),
            priority: "2103266323".into(),
            ip: ip.to_string(),
            port: port.to_string(),
            kind: "host".into(),
        };
        let mut candidates = match edge {
            Some((ip, port, ip6)) => {
                let mut c = vec![host(ip, port)];
                if let Some(ip6) = ip6 {
                    c.push(host(ip6, port));
                }
                c
            }
            None => ice
                .get("candidates")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|c| Candidate {
                    foundation: c.get("foundation").and_then(text).unwrap_or_default(),
                    transport: c
                        .get("protocol")
                        .and_then(text)
                        .unwrap_or_else(|| "udp".into()),
                    priority: c.get("priority").and_then(text).unwrap_or_default(),
                    ip: c.get("ip").and_then(text).unwrap_or_default(),
                    port: c.get("port").and_then(text).unwrap_or_default(),
                    kind: c
                        .get("type")
                        .and_then(text)
                        .unwrap_or_else(|| "host".into()),
                })
                .collect(),
        };
        candidates.retain(|c| {
            [
                &c.foundation,
                &c.transport,
                &c.priority,
                &c.ip,
                &c.port,
                &c.kind,
            ]
            .into_iter()
            .all(|f| sdp_token(f))
        });
        let setup = match dtls.get("role").and_then(Value::as_str) {
            Some("server") => "passive",
            Some("client") => "active",
            _ => "actpass",
        };
        let caps: RtpCapabilities =
            serde_json::from_value(ortc.get("rtpCapabilities").cloned().unwrap_or(Value::Null))
                .map_err(|e| format!("rtpCapabilities: {e}"))?;
        let merged = caps.merged()?;
        Ok(RemoteTransport {
            ice_ufrag: ice
                .get("iceUfrag")
                .and_then(text)
                .filter(|s| sdp_token(s))
                .ok_or("no iceUfrag")?,
            ice_pwd: ice
                .get("icePwd")
                .and_then(text)
                .filter(|s| sdp_token(s))
                .ok_or("no icePwd")?,
            fingerprints: dtls
                .get("fingerprints")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|f| {
                    Some((
                        f.get("algorithm").and_then(text)?,
                        f.get("fingerprint").and_then(text)?,
                    ))
                })
                .filter(|(a, f)| sdp_token(a) && sdp_token(f))
                .collect(),
            candidates,
            setup: setup.into(),
            cname: ortc.get("cname").and_then(text).filter(|s| sdp_token(s)),
            capabilities: Merged {
                send: merged.send.sanitized(),
                recv: merged.recv.sanitized(),
            },
        })
    }
}

/// One publisher SSRC to receive (`{ssrcId, rtx}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SsrcSpec {
    pub ssrc: u32,
    pub rtx: Option<u32>,
}

/// Congestion-control hints from a subscribe answer's `attributes` (`nL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SendAttributes {
    pub twcc: Option<bool>,
    pub remb: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
struct Section {
    kind: Kind,
    mid: String,
    closed: bool,
    direction: &'static str,
    codecs: Vec<Codec>,
    extensions: Vec<Extension>,
    /// `(ssrc, [(attribute, value)])`.
    ssrcs: Vec<(u32, Vec<(String, String)>)>,
    /// `(semantics, ssrcs)`.
    groups: Vec<(String, Vec<u32>)>,
}

const TWCC: &str = "http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01";
const ABS_SEND_TIME: &str = "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time";

/// `cL`: Opus in stereo.
fn opus_stereo(codecs: &mut [Codec]) {
    for c in codecs.iter_mut().filter(|c| c.name() == "opus") {
        let f = c.fmtp.get_or_insert_with(Default::default);
        f.parameters.insert("stereo".into(), json!("1"));
        f.parameters.insert("sprop-stereo".into(), json!("1"));
    }
}

/// The gateway's description.
#[derive(Debug, Clone)]
pub struct RemoteSdp {
    transport: RemoteTransport,
    /// What we can receive (`localCapabilities.recv`), for `nL`.
    local_recv: crate::caps::Capabilities,
    sections: Vec<Section>,
    current_mid: u32,
    /// Numbers the SSRC labels (`track-1`, …) instead of `track-<random>`, for tests.
    counted_labels: Option<u32>,
}

impl RemoteSdp {
    /// The template of `connect`: a sendonly video (mid 0) and audio (mid 1) without SSRCs,
    /// answering our recvonly offer.
    pub fn new(transport: RemoteTransport, local: &Merged) -> Self {
        let send = &transport.capabilities.send;
        let mut audio = send.audio_codecs.clone();
        opus_stereo(&mut audio);
        let sections = vec![
            Section {
                kind: Kind::Video,
                mid: "0".into(),
                closed: false,
                direction: "sendonly",
                codecs: send.video_codecs.clone(),
                extensions: send.video_extensions.clone(),
                ssrcs: vec![],
                groups: vec![],
            },
            Section {
                kind: Kind::Audio,
                mid: "1".into(),
                closed: false,
                direction: "sendonly",
                codecs: audio,
                extensions: send.audio_extensions.clone(),
                ssrcs: vec![],
                groups: vec![],
            },
        ];
        RemoteSdp {
            local_recv: local.recv.clone(),
            transport,
            sections,
            current_mid: 1,
            counted_labels: None,
        }
    }

    #[cfg(test)]
    fn with_counted_labels(mut self) -> Self {
        self.counted_labels = Some(0);
        self
    }

    fn label(&mut self) -> String {
        match &mut self.counted_labels {
            Some(n) => {
                *n += 1;
                format!("track-{n}")
            }
            None => format!("track-{}", crate::ap::random_hex(8)),
        }
    }

    /// `nL` + `cL` on a section the gateway sends.
    fn mung_send(&self, s: &mut Section, attrs: Option<SendAttributes>) {
        if let Some(a) = attrs {
            let (local_ext, local_codecs) = match s.kind {
                Kind::Video => (
                    &self.local_recv.video_extensions,
                    &self.local_recv.video_codecs,
                ),
                Kind::Audio => (
                    &self.local_recv.audio_extensions,
                    &self.local_recv.audio_codecs,
                ),
            };
            for (flag, uri, fb) in [
                (a.twcc, TWCC, "transport-cc"),
                (a.remb, ABS_SEND_TIME, "goog-remb"),
            ] {
                match flag {
                    Some(true) => {
                        if let Some(e) = local_ext.iter().find(|e| e.extension_name == uri) {
                            if !s.extensions.iter().any(|x| x.extension_name == uri) {
                                s.extensions.push(Extension {
                                    entry: e.entry,
                                    direction: None,
                                    extension_name: uri.into(),
                                });
                            }
                            for c in s.codecs.iter_mut() {
                                let local_has = local_codecs.iter().any(|l| {
                                    l.payload_type == c.payload_type
                                        && l.rtcp_feedbacks.iter().any(|f| f.kind == fb)
                                });
                                if local_has && !c.rtcp_feedbacks.iter().any(|f| f.kind == fb) {
                                    c.rtcp_feedbacks.push(crate::caps::Feedback {
                                        kind: fb.into(),
                                        parameter: None,
                                        additional: None,
                                        interval: None,
                                    });
                                }
                            }
                        }
                    }
                    Some(false) => {
                        s.extensions.retain(|e| e.extension_name != uri);
                        for c in s.codecs.iter_mut() {
                            c.rtcp_feedbacks.retain(|f| f.kind != fb);
                        }
                    }
                    None => {}
                }
            }
        }
        if s.kind == Kind::Audio {
            opus_stereo(&mut s.codecs);
        }
    }

    /// `ZP`: the SSRC lines of one publisher (label, mslabel, msid, cname) and its groups.
    fn ssrc_lines(&mut self, specs: &[SsrcSpec], mslabel: &str) -> Section {
        let mut ssrcs = Vec::new();
        let mut groups = Vec::new();
        for spec in specs {
            let label = self.label();
            let mut attrs = vec![
                ("label".to_string(), label.clone()),
                ("mslabel".to_string(), mslabel.to_string()),
                ("msid".to_string(), format!("{mslabel} {label}")),
            ];
            if let Some(c) = &self.transport.cname {
                attrs.push(("cname".into(), c.clone()));
            }
            ssrcs.push((spec.ssrc, attrs.clone()));
            if let Some(rtx) = spec.rtx {
                ssrcs.push((rtx, attrs));
                groups.push(("FID".to_string(), vec![spec.ssrc, rtx]));
            }
        }
        if specs.len() > 1 {
            groups.push(("SIM".into(), specs.iter().map(|s| s.ssrc).collect()));
        }
        Section {
            kind: Kind::Video,
            mid: String::new(),
            closed: false,
            direction: "sendonly",
            codecs: vec![],
            extensions: vec![],
            ssrcs,
            groups,
        }
    }

    /// `RemoteSDP.send`: the gateway starts sending a publisher's track. Reuses an idle
    /// section of that kind (Chrome), else adds one (recycling a closed slot). Returns the mid.
    pub fn send(
        &mut self,
        kind: Kind,
        specs: &[SsrcSpec],
        mslabel: &str,
        attrs: Option<SendAttributes>,
    ) -> String {
        let lines = self.ssrc_lines(specs, mslabel);
        let idle = self.sections.iter().position(|s| {
            s.kind == kind && !s.closed && s.direction == "sendonly" && s.ssrcs.is_empty()
        });
        match idle {
            Some(i) => {
                let mut s = self.sections[i].clone();
                s.direction = "sendonly";
                s.ssrcs = lines.ssrcs;
                s.groups = lines.groups;
                self.mung_send(&mut s, attrs);
                let mid = s.mid.clone();
                self.sections[i] = s;
                mid
            }
            None => {
                self.current_mid += 1;
                let send = &self.transport.capabilities.send;
                let (codecs, extensions) = match kind {
                    Kind::Video => (send.video_codecs.clone(), send.video_extensions.clone()),
                    Kind::Audio => (send.audio_codecs.clone(), send.audio_extensions.clone()),
                };
                let mut s = Section {
                    kind,
                    mid: self.current_mid.to_string(),
                    closed: false,
                    direction: "sendonly",
                    codecs,
                    extensions,
                    ssrcs: lines.ssrcs,
                    groups: lines.groups,
                };
                self.mung_send(&mut s, attrs);
                let mid = s.mid.clone();
                // `findFirstClosedMedia`: Chrome recycles any closed section.
                match self.sections.iter().position(|s| s.closed) {
                    Some(i) => self.sections[i] = s,
                    None => self.sections.push(s),
                }
                mid
            }
        }
    }

    /// `RemoteSDP.stopSending`: mid 0 only loses its SSRCs; the others are closed (port 0,
    /// inactive) and leave the bundle.
    pub fn stop_sending(&mut self, mids: &[String]) {
        for s in self.sections.iter_mut().filter(|s| mids.contains(&s.mid)) {
            s.ssrcs.clear();
            s.groups.clear();
            if s.mid != "0" {
                s.direction = "inactive";
                s.closed = true;
            }
        }
    }

    pub fn kind_of(&self, mid: &str) -> Option<Kind> {
        self.sections.iter().find(|s| s.mid == mid).map(|s| s.kind)
    }

    /// `KP.print`.
    pub fn to_sdp(&self) -> String {
        let t = &self.transport;
        let bundle: Vec<&str> = self
            .sections
            .iter()
            .filter(|s| !s.closed)
            .map(|s| s.mid.as_str())
            .collect();
        let mut out = vec![
            "v=0".to_string(),
            "o=- 0 0 IN IP4 127.0.0.1".into(),
            "s=AgoraGateway".into(),
            "t=0 0".into(),
            format!("a=group:BUNDLE {}", bundle.join(" ")),
            "a=msid-semantic: WMS".into(),
            "a=ice-lite".into(),
        ];
        for s in &self.sections {
            let pts: Vec<String> = s
                .codecs
                .iter()
                .map(|c| c.payload_type.to_string())
                .collect();
            out.push(format!(
                "m={} {} UDP/TLS/RTP/SAVPF {}",
                s.kind.as_str(),
                if s.closed { 0 } else { 9 },
                pts.join(" ")
            ));
            out.push("c=IN IP4 127.0.0.1".into());
            out.push("a=rtcp:9 IN IP4 0.0.0.0".into());
            out.push(format!("a=ice-ufrag:{}", t.ice_ufrag));
            out.push(format!("a=ice-pwd:{}", t.ice_pwd));
            for (alg, fp) in &t.fingerprints {
                out.push(format!("a=fingerprint:{alg} {fp}"));
            }
            for c in &t.candidates {
                out.push(format!(
                    "a=candidate:{} 1 {} {} {} {} typ {}",
                    c.foundation, c.transport, c.priority, c.ip, c.port, c.kind
                ));
            }
            out.push(format!("a=setup:{}", t.setup));
            out.push(format!("a=mid:{}", s.mid));
            for e in &s.extensions {
                match &e.direction {
                    Some(d) => out.push(format!("a=extmap:{}/{d} {}", e.entry, e.extension_name)),
                    None => out.push(format!("a=extmap:{} {}", e.entry, e.extension_name)),
                }
            }
            out.push(format!("a={}", s.direction));
            out.push("a=rtcp-mux".into());
            out.push("a=rtcp-rsize".into());
            for c in &s.codecs {
                if let Some(r) = &c.rtp_map {
                    match r.encoding_parameters {
                        Some(p) => out.push(format!(
                            "a=rtpmap:{} {}/{}/{p}",
                            c.payload_type, r.encoding_name, r.clock_rate
                        )),
                        None => out.push(format!(
                            "a=rtpmap:{} {}/{}",
                            c.payload_type, r.encoding_name, r.clock_rate
                        )),
                    }
                }
                for f in &c.rtcp_feedbacks {
                    let mut line = format!("a=rtcp-fb:{} {}", c.payload_type, f.kind);
                    for extra in [&f.parameter, &f.additional, &f.interval]
                        .into_iter()
                        .flatten()
                    {
                        line.push(' ');
                        line.push_str(extra);
                    }
                    out.push(line);
                }
                if let Some(f) = &c.fmtp {
                    let params: Vec<String> = f
                        .parameters
                        .iter()
                        .filter_map(|(k, v)| match v {
                            Value::String(v) => Some(format!("{k}={v}")),
                            Value::Number(_) | Value::Bool(_) => Some(format!("{k}={v}")),
                            Value::Null => Some(k.clone()),
                            Value::Array(_) | Value::Object(_) => None,
                        })
                        .collect();
                    out.push(format!("a=fmtp:{} {}", c.payload_type, params.join(";")));
                }
            }
            for (sem, ids) in &s.groups {
                let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
                out.push(format!("a=ssrc-group:{sem} {}", ids.join(" ")));
            }
            for (id, attrs) in &s.ssrcs {
                for (k, v) in attrs {
                    out.push(format!("a=ssrc:{id} {k}:{v}"));
                }
            }
        }
        let mut sdp = out.join("\r\n");
        sdp.push_str("\r\n");
        sdp
    }
}

/// `zP`: our ICE and DTLS parameters as `join_v3` sends them.
pub fn local_transport(offer: &str) -> Result<Value, String> {
    let parsed = sdp::parse(offer);
    let m = parsed.media.first().ok_or("no media in the offer")?;
    let ufrag = m.ice_ufrag.clone().ok_or("no ice-ufrag")?;
    let pwd = m.ice_pwd.clone().ok_or("no ice-pwd")?;
    let fp = m
        .fingerprint
        .clone()
        .or_else(|| parsed.fingerprint.clone())
        .ok_or("no fingerprint")?;
    Ok(json!({
        "iceParameters": {"iceUfrag": ufrag, "icePwd": pwd},
        "dtlsParameters": {"fingerprints": [{"hashFunction": fp.kind, "fingerprint": fp.hash}]},
    }))
}

/// `cL` on one of our descriptions, as text (nothing else is rewritten): Opus in stereo in
/// the audio section `mid`, or the first audio section.
pub fn local_opus_stereo(desc: &str, mid: Option<&str>) -> String {
    let eol = if desc.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = desc.split(eol).collect();
    // The sections' line ranges.
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("m="))
        .map(|(i, _)| i)
        .collect();
    let mut target = None;
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(lines.len());
        let section = &lines[start..end];
        if !section[0].starts_with("m=audio") {
            continue;
        }
        let this_mid = section.iter().find_map(|l| l.strip_prefix("a=mid:"));
        if mid.is_none() || this_mid == mid {
            target = Some((start, end));
            break;
        }
    }
    let Some((start, end)) = target else {
        return desc.to_string();
    };
    let opus: Vec<String> = lines[start..end]
        .iter()
        .filter_map(|l| l.strip_prefix("a=rtpmap:"))
        .filter_map(|r| {
            let (pt, codec) = r.split_once(' ')?;
            codec
                .to_lowercase()
                .starts_with("opus/")
                .then(|| pt.to_string())
        })
        .collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
    for (i, l) in lines.iter().enumerate() {
        let in_section = i >= start && i < end;
        let fmtp_pt = l
            .strip_prefix("a=fmtp:")
            .and_then(|r| r.split_once(' '))
            .map(|(pt, _)| pt);
        match fmtp_pt {
            Some(pt) if in_section && opus.iter().any(|o| o == pt) => {
                let mut line = l.to_string();
                for p in ["stereo=1", "sprop-stereo=1"] {
                    let key = p.split('=').next().unwrap_or(p);
                    let has = line
                        .split_once(' ')
                        .map(|(_, cfg)| {
                            cfg.split(';')
                                .any(|kv| kv.trim().split('=').next() == Some(key))
                        })
                        .unwrap_or(false);
                    if !has {
                        line.push(';');
                        line.push_str(p);
                    }
                }
                out.push(line);
            }
            _ => out.push(l.to_string()),
        }
        // An Opus payload without fmtp gets one after its rtpmap.
        if in_section
            && let Some(r) = l.strip_prefix("a=rtpmap:")
            && let Some((pt, _)) = r.split_once(' ')
            && opus.iter().any(|o| o == pt)
            && !lines[start..end]
                .iter()
                .any(|x| x.starts_with(&format!("a=fmtp:{pt} ")))
        {
            out.push(format!("a=fmtp:{pt} stereo=1;sprop-stereo=1"));
        }
    }
    out.join(eol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::{Capabilities, Fmtp, RtpMap};

    fn codec(pt: u8, name: &str, rate: u32, ch: Option<u32>) -> Codec {
        Codec {
            payload_type: pt,
            rtp_map: Some(RtpMap {
                encoding_name: name.into(),
                clock_rate: rate,
                encoding_parameters: ch,
            }),
            rtcp_feedbacks: vec![],
            fmtp: None,
        }
    }

    pub fn join_ortc() -> Value {
        json!({
            "iceParameters": {"iceUfrag": "gwufrag", "icePwd": "gwpwd",
                              "candidates": [{"foundation": "f1", "protocol": "udp", "priority": 100, "ip": "1.2.3.4", "port": 4700, "type": "host"}]},
            "dtlsParameters": {"fingerprints": [{"algorithm": "sha-256", "fingerprint": "AA:BB"}], "role": "server"},
            "rtpCapabilities": {
                "sendrecv": {
                    "videoCodecs": [{"payloadType": 96, "rtpMap": {"encodingName": "VP8", "clockRate": 90000},
                                     "rtcpFeedbacks": [{"type": "nack"}, {"type": "nack", "parameter": "pli"}]}],
                    "videoExtensions": [{"entry": 3, "extensionName": "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time"}],
                    "audioCodecs": [{"payloadType": 111, "rtpMap": {"encodingName": "opus", "clockRate": 48000, "encodingParameters": 2},
                                     "rtcpFeedbacks": [], "fmtp": {"parameters": {"minptime": "10", "useinbandfec": "1"}}}],
                    "audioExtensions": [{"entry": 1, "extensionName": "urn:ietf:params:rtp-hdrext:ssrc-audio-level"}]
                }
            },
            "cname": "gwcname"
        })
    }

    fn remote() -> RemoteSdp {
        let t =
            RemoteTransport::from_ortc(&join_ortc(), Some(("148.153.66.10", 4703, None))).unwrap();
        RemoteSdp::new(t, &Merged::default()).with_counted_labels()
    }

    #[test]
    fn transport_from_the_join_answer() {
        let t = RemoteTransport::from_ortc(&join_ortc(), None).unwrap();
        assert_eq!(t.setup, "passive");
        assert_eq!(t.fingerprints, vec![("sha-256".into(), "AA:BB".into())]);
        assert_eq!(t.candidates[0].port, "4700");
        assert_eq!(t.candidates[0].priority, "100");
        assert_eq!(t.capabilities.send.video_codecs[0].payload_type, 96);
        let with_edge =
            RemoteTransport::from_ortc(&join_ortc(), Some(("5.6.7.8", 4701, Some("::1")))).unwrap();
        assert_eq!(with_edge.candidates.len(), 2);
        assert_eq!(with_edge.candidates[0].ip, "5.6.7.8");
        assert_eq!(with_edge.candidates[0].priority, "2103266323");
    }

    #[test]
    fn gateway_strings_that_would_break_the_sdp_are_left_out() {
        let mut ortc = join_ortc();
        ortc["cname"] = json!("gw cname");
        ortc["iceParameters"]["candidates"]
            .as_array_mut()
            .unwrap()
            .push(json!({"foundation": "x\r\na=bad", "protocol": "udp", "priority": 1, "ip": "1.2.3.4", "port": 1, "type": "host"}));
        let caps = &mut ortc["rtpCapabilities"]["sendrecv"];
        caps["videoCodecs"].as_array_mut().unwrap().push(
            json!({"payloadType": 97, "rtpMap": {"encodingName": "VP9\r\na=x", "clockRate": 90000}, "rtcpFeedbacks": []}),
        );
        caps["videoCodecs"][0]["rtcpFeedbacks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "ccm", "parameter": "fir x"}));
        caps["audioCodecs"][0]["fmtp"]["parameters"]["bad"] = json!("a\nb");
        caps["audioCodecs"][0]["fmtp"]["parameters"]["maxplaybackrate"] = json!(48000);
        caps["audioCodecs"][0]["fmtp"]["parameters"]["cbr"] = json!(true);
        caps["audioCodecs"][0]["fmtp"]["parameters"]["nested"] = json!({"x": 1});
        caps["audioCodecs"][0]["fmtp"]["parameters"]["list"] = json!([1, 2]);
        caps["audioExtensions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"entry": 2, "extensionName": "urn:x y"}));
        let t = RemoteTransport::from_ortc(&ortc, None).unwrap();
        assert_eq!(t.cname, None);
        assert_eq!(t.candidates.len(), 1);
        let send = &t.capabilities.send;
        assert_eq!(send.video_codecs.len(), 1);
        assert_eq!(send.video_codecs[0].rtcp_feedbacks.len(), 2);
        assert_eq!(send.audio_extensions.len(), 1);
        let sdp = RemoteSdp::new(t, &Merged::default()).to_sdp();
        assert!(
            sdp.lines()
                .all(|l| !l.contains('\r') && !l.contains("a=bad"))
        );
        assert!(!sdp.contains("a=x") && !sdp.contains("bad="));
        // Scalars keep their value; arrays and objects are left out.
        let fmtp = sdp.lines().find(|l| l.starts_with("a=fmtp:111 ")).unwrap();
        assert!(
            fmtp.contains("maxplaybackrate=48000") && fmtp.contains("cbr=true"),
            "{fmtp}"
        );
        assert!(!fmtp.contains("nested") && !fmtp.contains("list"), "{fmtp}");

        let mut ortc = join_ortc();
        ortc["iceParameters"]["iceUfrag"] = json!("uf rag");
        assert!(RemoteTransport::from_ortc(&ortc, None).is_err());
    }

    #[test]
    fn the_template_answers_our_recvonly_offer() {
        let sdp = remote().to_sdp();
        assert_eq!(
            sdp,
            "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=AgoraGateway\r\nt=0 0\r\n\
a=group:BUNDLE 0 1\r\na=msid-semantic: WMS\r\na=ice-lite\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 96\r\nc=IN IP4 127.0.0.1\r\na=rtcp:9 IN IP4 0.0.0.0\r\n\
a=ice-ufrag:gwufrag\r\na=ice-pwd:gwpwd\r\na=fingerprint:sha-256 AA:BB\r\n\
a=candidate:udpcandidate 1 udp 2103266323 148.153.66.10 4703 typ host\r\na=setup:passive\r\na=mid:0\r\n\
a=extmap:3 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time\r\na=sendonly\r\na=rtcp-mux\r\na=rtcp-rsize\r\n\
a=rtpmap:96 VP8/90000\r\na=rtcp-fb:96 nack\r\na=rtcp-fb:96 nack pli\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 127.0.0.1\r\na=rtcp:9 IN IP4 0.0.0.0\r\n\
a=ice-ufrag:gwufrag\r\na=ice-pwd:gwpwd\r\na=fingerprint:sha-256 AA:BB\r\n\
a=candidate:udpcandidate 1 udp 2103266323 148.153.66.10 4703 typ host\r\na=setup:passive\r\na=mid:1\r\n\
a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\na=sendonly\r\na=rtcp-mux\r\na=rtcp-rsize\r\n\
a=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;sprop-stereo=1;stereo=1;useinbandfec=1\r\n"
        );
    }

    #[test]
    fn subscriptions_fill_idle_sections_then_add_and_recycle() {
        let mut r = remote();
        let spec = |ssrc| [SsrcSpec { ssrc, rtx: None }];
        assert_eq!(r.send(Kind::Video, &spec(1001), "7", None), "0");
        assert_eq!(r.send(Kind::Audio, &spec(2001), "7", None), "1");
        // A second publisher's video: a new section.
        assert_eq!(r.send(Kind::Video, &spec(1002), "8", None), "2");
        let sdp = r.to_sdp();
        assert!(sdp.contains("a=group:BUNDLE 0 1 2\r\n"));
        assert!(sdp.contains(
            "a=ssrc:1001 label:track-1\r\na=ssrc:1001 mslabel:7\r\na=ssrc:1001 msid:7 track-1\r\na=ssrc:1001 cname:gwcname\r\n"
        ));
        // Unsubscribing: mid 0 stays open without SSRCs, mid 2 closes and leaves the bundle.
        r.stop_sending(&["0".into(), "2".into()]);
        let sdp = r.to_sdp();
        assert!(sdp.contains("a=group:BUNDLE 0 1\r\n"));
        assert!(sdp.contains("m=video 0 UDP/TLS/RTP/SAVPF 96"));
        assert!(!sdp.contains("a=ssrc:1001") && !sdp.contains("a=ssrc:1002"));
        assert_eq!(sdp.matches("a=inactive").count(), 1);
        // mid 0 is idle again; another video after that recycles the closed slot as mid 3.
        assert_eq!(r.send(Kind::Video, &spec(1003), "9", None), "0");
        assert_eq!(r.send(Kind::Video, &spec(1004), "9", None), "3");
        let sdp = r.to_sdp();
        assert!(sdp.contains("a=group:BUNDLE 0 1 3\r\n"));
        assert_eq!(sdp.matches("m=video").count(), 2);
    }

    #[test]
    fn rtx_and_attributes_shape_the_section() {
        let mut r = remote();
        r.local_recv = Capabilities {
            video_extensions: vec![Extension {
                entry: 5,
                direction: None,
                extension_name: TWCC.into(),
            }],
            video_codecs: vec![Codec {
                rtcp_feedbacks: vec![crate::caps::Feedback {
                    kind: "transport-cc".into(),
                    parameter: None,
                    additional: None,
                    interval: None,
                }],
                ..codec(96, "VP8", 90000, None)
            }],
            ..Default::default()
        };
        let attrs = SendAttributes {
            twcc: Some(true),
            remb: Some(false),
        };
        r.send(
            Kind::Video,
            &[SsrcSpec {
                ssrc: 10,
                rtx: Some(11),
            }],
            "7",
            Some(attrs),
        );
        let sdp = r.to_sdp();
        assert!(sdp.contains("a=ssrc-group:FID 10 11\r\n"));
        assert!(sdp.contains("a=extmap:5 http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01\r\n"));
        assert!(sdp.contains("a=rtcp-fb:96 transport-cc\r\n"));
        assert!(!sdp.contains("abs-send-time"));
        let _ = Fmtp::default();
    }

    #[test]
    fn our_transport_parameters_come_from_the_offer() {
        let offer = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n\
a=ice-ufrag:uf\r\na=ice-pwd:pw\r\na=fingerprint:sha-256 11:22\r\na=mid:0\r\na=recvonly\r\na=rtpmap:96 VP8/90000\r\n";
        assert_eq!(
            local_transport(offer).unwrap(),
            json!({"iceParameters": {"iceUfrag": "uf", "icePwd": "pw"},
                   "dtlsParameters": {"fingerprints": [{"hashFunction": "sha-256", "fingerprint": "11:22"}]}})
        );
    }

    #[test]
    fn opus_goes_stereo_in_one_audio_section_only() {
        let desc = "v=0\r\nm=audio 9 X 111 0\r\na=mid:1\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=1\r\na=rtpmap:0 PCMU/8000\r\n\
m=audio 9 X 111\r\na=mid:3\r\na=rtpmap:111 opus/48000/2\r\n";
        let first = local_opus_stereo(desc, None);
        assert!(
            first.contains("a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1\r\n")
        );
        assert!(!first.contains("a=fmtp:111 stereo=1;sprop-stereo=1"));
        let third = local_opus_stereo(desc, Some("3"));
        assert!(
            third.ends_with("a=rtpmap:111 opus/48000/2\r\na=fmtp:111 stereo=1;sprop-stereo=1\r\n")
        );
        assert!(third.contains("a=fmtp:111 minptime=10;useinbandfec=1\r\n"));
        // Idempotent.
        assert_eq!(local_opus_stereo(&first, None), first);
    }

    #[test]
    fn closed_sections_are_recycled_whatever_their_kind() {
        let mut r = remote();
        r.send(Kind::Video, &[SsrcSpec { ssrc: 4, rtx: None }], "7", None);
        r.send(Kind::Audio, &[SsrcSpec { ssrc: 5, rtx: None }], "7", None);
        r.stop_sending(&["1".into()]);
        assert_eq!(r.kind_of("1"), Some(Kind::Audio));
        let mid = r.send(Kind::Video, &[SsrcSpec { ssrc: 6, rtx: None }], "7", None);
        assert_eq!(mid, "2");
        // The video took the closed audio's place (Chrome's `findFirstClosedMedia`).
        assert_eq!(r.kind_of("1"), None);
        assert_eq!(r.kind_of("2"), Some(Kind::Video));
        let _ = codec(0, "x", 0, None);
    }
}
