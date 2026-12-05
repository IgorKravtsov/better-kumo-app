//! mediasoup-client 3.21.0's `ortc.ts`: RTP capability matching between this client and the
//! SFU's router, and the RTP parameters derived from it.
//!
//! Ported from mediasoup-client (ISC License, Copyright © 2015, Iñaki Baz Castillo
//! <ibc@aliax.net>). Like the original, matching may rewrite H.264 `profile-level-id`
//! in both capability sets, so the functions take them mutably.

use thiserror::Error;

use crate::h264;
use crate::rtp::{
    Direction, MediaKind, ParamValue, Parameters, RtcpFeedback, RtcpParameters, RtpCapabilities,
    RtpCodecCapability, RtpCodecParameters, RtpEncodingParameters, RtpHeaderExtension,
    RtpHeaderExtensionParameters, RtpParameters,
};

pub const TRANSPORT_CC_URI: &str =
    "http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01";
pub const ABS_SEND_TIME_URI: &str = "http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OrtcError {
    #[error("invalid {0}")]
    Invalid(String),
    #[error("no matching codec found")]
    NoMatchingCodec,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtendedCodec {
    pub kind: MediaKind,
    pub mime_type: String,
    pub clock_rate: u32,
    pub channels: Option<u8>,
    pub local_payload_type: u8,
    pub local_rtx_payload_type: Option<u8>,
    pub remote_payload_type: u8,
    pub remote_rtx_payload_type: Option<u8>,
    pub local_parameters: Parameters,
    pub remote_parameters: Parameters,
    pub rtcp_feedback: Vec<RtcpFeedback>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtendedHeaderExtension {
    pub kind: Option<MediaKind>,
    pub uri: String,
    pub send_id: u8,
    pub recv_id: u8,
    pub encrypt: bool,
    pub direction: Direction,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExtendedRtpCapabilities {
    pub codecs: Vec<ExtendedCodec>,
    pub header_extensions: Vec<ExtendedHeaderExtension>,
}

fn mime_kind(mime: &str) -> Result<MediaKind, OrtcError> {
    let (kind, rest) = mime
        .split_once('/')
        .ok_or_else(|| OrtcError::Invalid("codec.mimeType".into()))?;
    if rest.is_empty() {
        return Err(OrtcError::Invalid("codec.mimeType".into()));
    }
    MediaKind::parse(kind).ok_or_else(|| OrtcError::Invalid("codec.mimeType".into()))
}

fn normalize_feedback(fb: &mut [RtcpFeedback]) {
    for f in fb {
        if f.parameter.is_none() {
            f.parameter = Some(String::new());
        }
    }
}

fn check_apt(params: &Parameters) -> Result<(), OrtcError> {
    match params.get("apt") {
        Some(ParamValue::Str(_)) => Err(OrtcError::Invalid("codec apt parameter".into())),
        _ => Ok(()),
    }
}

/// `validateAndNormalizeRtpCapabilities`.
pub fn validate_rtp_capabilities(caps: &mut RtpCapabilities) -> Result<(), OrtcError> {
    for codec in &mut caps.codecs {
        let kind = mime_kind(&codec.mime_type)?;
        codec.kind = Some(kind);
        if codec.preferred_payload_type.is_none() {
            return Err(OrtcError::Invalid("codec.preferredPayloadType".into()));
        }
        match kind {
            MediaKind::Audio => {
                codec.channels.get_or_insert(1);
            }
            MediaKind::Video => codec.channels = None,
        }
        check_apt(&codec.parameters)?;
        normalize_feedback(&mut codec.rtcp_feedback);
    }
    for ext in &mut caps.header_extensions {
        if ext.kind.is_none() {
            return Err(OrtcError::Invalid("ext.kind".into()));
        }
        ext.direction.get_or_insert(Direction::Sendrecv);
    }
    Ok(())
}

/// `validateAndNormalizeRtpParameters`.
pub fn validate_rtp_parameters(params: &mut RtpParameters) -> Result<(), OrtcError> {
    for codec in &mut params.codecs {
        match mime_kind(&codec.mime_type)? {
            MediaKind::Audio => {
                codec.channels.get_or_insert(1);
            }
            MediaKind::Video => codec.channels = None,
        }
        check_apt(&codec.parameters)?;
        normalize_feedback(&mut codec.rtcp_feedback);
    }
    for enc in &mut params.encodings {
        if enc.dtx != Some(true) {
            enc.dtx = Some(false);
        }
    }
    if params.rtcp.reduced_size != Some(true) {
        params.rtcp.reduced_size = Some(true);
    }
    Ok(())
}

pub fn is_rtx(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    lower.len() > 4 && lower.ends_with("/rtx")
}

fn param_or_zero(params: &Parameters, key: &str) -> ParamValue {
    params.get(key).cloned().unwrap_or(ParamValue::Int(0))
}

/// The fields of a capability or parameter codec that `matchCodecs` looks at.
struct CodecRef<'a> {
    mime: &'a str,
    clock: u32,
    channels: Option<u8>,
    params: &'a mut Parameters,
}

/// `matchCodecs`.
fn match_codecs(a: CodecRef<'_>, b: CodecRef<'_>, strict: bool, modify: bool) -> bool {
    let a_mime = a.mime.to_ascii_lowercase();
    if a_mime != b.mime.to_ascii_lowercase() || a.clock != b.clock || a.channels != b.channels {
        return false;
    }
    if !strict {
        return true;
    }
    match a_mime.as_str() {
        "video/h264" => {
            if param_or_zero(a.params, "packetization-mode")
                != param_or_zero(b.params, "packetization-mode")
                || !h264::is_same_profile(a.params, b.params)
            {
                return false;
            }
            let Ok(selected) =
                h264::generate_profile_level_id_string_for_answer(a.params, b.params)
            else {
                return false;
            };
            if modify {
                match selected {
                    Some(id) => {
                        a.params
                            .insert("profile-level-id".into(), ParamValue::Str(id.clone()));
                        b.params
                            .insert("profile-level-id".into(), ParamValue::Str(id));
                    }
                    None => {
                        a.params.shift_remove("profile-level-id");
                        b.params.shift_remove("profile-level-id");
                    }
                }
            }
            true
        }
        "video/vp9" => {
            param_or_zero(a.params, "profile-id") == param_or_zero(b.params, "profile-id")
        }
        _ => true,
    }
}

fn match_capabilities(
    a: &mut RtpCodecCapability,
    b: &mut RtpCodecCapability,
    modify: bool,
) -> bool {
    match_codecs(
        CodecRef {
            mime: &a.mime_type,
            clock: a.clock_rate,
            channels: a.channels,
            params: &mut a.parameters,
        },
        CodecRef {
            mime: &b.mime_type,
            clock: b.clock_rate,
            channels: b.channels,
            params: &mut b.parameters,
        },
        true,
        modify,
    )
}

fn reduce_rtcp_feedback(a: &[RtcpFeedback], b: &[RtcpFeedback]) -> Vec<RtcpFeedback> {
    a.iter()
        .filter_map(|af| {
            b.iter()
                .find(|bf| bf.kind == af.kind && (bf.param() == af.param()))
                .cloned()
        })
        .collect()
}

/// `getExtendedRtpCapabilities`. Like the original it may rewrite H.264 parameters in both
/// inputs; the extended codecs see the parameters as they are once all matching is done.
pub fn get_extended_rtp_capabilities(
    local: &mut RtpCapabilities,
    remote: &mut RtpCapabilities,
    prefer_local_codecs_order: bool,
) -> ExtendedRtpCapabilities {
    // (local index, remote index, reduced feedback)
    let mut pairs: Vec<(usize, usize, Vec<RtcpFeedback>)> = Vec::new();
    if prefer_local_codecs_order {
        for li in 0..local.codecs.len() {
            if is_rtx(&local.codecs[li].mime_type) {
                continue;
            }
            let found = (0..remote.codecs.len()).find(|&ri| {
                let (l, r) = (&mut local.codecs[li], &mut remote.codecs[ri]);
                match_capabilities(r, l, true)
            });
            if let Some(ri) = found {
                let fb = reduce_rtcp_feedback(
                    &local.codecs[li].rtcp_feedback,
                    &remote.codecs[ri].rtcp_feedback,
                );
                pairs.push((li, ri, fb));
            }
        }
    } else {
        for ri in 0..remote.codecs.len() {
            if is_rtx(&remote.codecs[ri].mime_type) {
                continue;
            }
            let found = (0..local.codecs.len()).find(|&li| {
                let (l, r) = (&mut local.codecs[li], &mut remote.codecs[ri]);
                match_capabilities(l, r, true)
            });
            if let Some(li) = found {
                let fb = reduce_rtcp_feedback(
                    &local.codecs[li].rtcp_feedback,
                    &remote.codecs[ri].rtcp_feedback,
                );
                pairs.push((li, ri, fb));
            }
        }
    }

    let mut out = ExtendedRtpCapabilities::default();
    for (li, ri, rtcp_feedback) in pairs {
        let l = &local.codecs[li];
        let r = &remote.codecs[ri];
        let local_pt = l.preferred_payload_type.unwrap_or_default();
        let remote_pt = r.preferred_payload_type.unwrap_or_default();
        let mut codec = ExtendedCodec {
            kind: l
                .kind
                .or_else(|| MediaKind::of_mime(&l.mime_type))
                .unwrap_or(MediaKind::Audio),
            mime_type: l.mime_type.clone(),
            clock_rate: l.clock_rate,
            channels: l.channels,
            local_payload_type: local_pt,
            local_rtx_payload_type: None,
            remote_payload_type: remote_pt,
            remote_rtx_payload_type: None,
            local_parameters: l.parameters.clone(),
            remote_parameters: r.parameters.clone(),
            rtcp_feedback,
        };
        let apt_is = |c: &RtpCodecCapability, pt: u8| {
            is_rtx(&c.mime_type)
                && c.parameters.get("apt").and_then(ParamValue::as_i64) == Some(i64::from(pt))
        };
        let local_rtx = local.codecs.iter().find(|c| apt_is(c, local_pt));
        let remote_rtx = remote.codecs.iter().find(|c| apt_is(c, remote_pt));
        if let (Some(lr), Some(rr)) = (local_rtx, remote_rtx) {
            codec.local_rtx_payload_type = lr.preferred_payload_type;
            codec.remote_rtx_payload_type = rr.preferred_payload_type;
        }
        out.codecs.push(codec);
    }

    for remote_ext in &remote.header_extensions {
        let Some(local_ext) = local
            .header_extensions
            .iter()
            .find(|l| match_header_extensions(l, remote_ext))
        else {
            continue;
        };
        let direction = match remote_ext.direction {
            Some(Direction::Recvonly) => Direction::Sendonly,
            Some(Direction::Sendonly) => Direction::Recvonly,
            Some(Direction::Inactive) => Direction::Inactive,
            _ => Direction::Sendrecv,
        };
        out.header_extensions.push(ExtendedHeaderExtension {
            kind: remote_ext.kind,
            uri: remote_ext.uri.clone(),
            send_id: local_ext.preferred_id,
            recv_id: remote_ext.preferred_id,
            encrypt: local_ext.preferred_encrypt,
            direction,
        });
    }
    out
}

fn match_header_extensions(a: &RtpHeaderExtension, b: &RtpHeaderExtension) -> bool {
    if let (Some(ak), Some(bk)) = (a.kind, b.kind)
        && ak != bk
    {
        return false;
    }
    a.uri == b.uri
}

fn get_rtp_capabilities(direction: Direction, ext: &ExtendedRtpCapabilities) -> RtpCapabilities {
    let mut caps = RtpCapabilities::default();
    for c in &ext.codecs {
        caps.codecs.push(RtpCodecCapability {
            kind: Some(c.kind),
            mime_type: c.mime_type.clone(),
            preferred_payload_type: Some(c.remote_payload_type),
            clock_rate: c.clock_rate,
            channels: c.channels,
            parameters: c.local_parameters.clone(),
            rtcp_feedback: c.rtcp_feedback.clone(),
        });
        if let Some(rtx_pt) = c.remote_rtx_payload_type {
            let mut parameters = Parameters::new();
            parameters.insert(
                "apt".into(),
                ParamValue::Int(i64::from(c.remote_payload_type)),
            );
            caps.codecs.push(RtpCodecCapability {
                kind: Some(c.kind),
                mime_type: format!("{}/rtx", c.kind.as_str()),
                preferred_payload_type: Some(rtx_pt),
                clock_rate: c.clock_rate,
                channels: None,
                parameters,
                rtcp_feedback: Vec::new(),
            });
        }
    }
    for e in &ext.header_extensions {
        if e.direction != Direction::Sendrecv && e.direction != direction {
            continue;
        }
        caps.header_extensions.push(RtpHeaderExtension {
            kind: e.kind,
            uri: e.uri.clone(),
            preferred_id: e.recv_id,
            preferred_encrypt: e.encrypt,
            direction: Some(e.direction),
        });
    }
    caps
}

/// `getRecvRtpCapabilities`.
pub fn get_recv_rtp_capabilities(ext: &ExtendedRtpCapabilities) -> RtpCapabilities {
    get_rtp_capabilities(Direction::Recvonly, ext)
}

/// `getSendRtpCapabilities`.
pub fn get_send_rtp_capabilities(ext: &ExtendedRtpCapabilities) -> RtpCapabilities {
    get_rtp_capabilities(Direction::Sendonly, ext)
}

fn sending_parameters(
    kind: MediaKind,
    ext: &ExtendedRtpCapabilities,
    remote: bool,
) -> RtpParameters {
    let mut params = RtpParameters::default();
    for c in ext.codecs.iter().filter(|c| c.kind == kind) {
        params.codecs.push(RtpCodecParameters {
            mime_type: c.mime_type.clone(),
            payload_type: c.local_payload_type,
            clock_rate: c.clock_rate,
            channels: c.channels,
            parameters: if remote {
                c.remote_parameters.clone()
            } else {
                c.local_parameters.clone()
            },
            rtcp_feedback: c.rtcp_feedback.clone(),
        });
        if let Some(rtx_pt) = c.local_rtx_payload_type {
            let mut parameters = Parameters::new();
            parameters.insert(
                "apt".into(),
                ParamValue::Int(i64::from(c.local_payload_type)),
            );
            params.codecs.push(RtpCodecParameters {
                mime_type: format!("{}/rtx", c.kind.as_str()),
                payload_type: rtx_pt,
                clock_rate: c.clock_rate,
                channels: None,
                parameters,
                rtcp_feedback: Vec::new(),
            });
        }
    }
    for e in &ext.header_extensions {
        if e.kind.is_some_and(|k| k != kind)
            || (e.direction != Direction::Sendrecv && e.direction != Direction::Sendonly)
        {
            continue;
        }
        params.header_extensions.push(RtpHeaderExtensionParameters {
            uri: e.uri.clone(),
            id: e.send_id,
            encrypt: e.encrypt,
            parameters: Parameters::new(),
        });
    }
    params
}

/// `getSendingRtpParameters` (mid, encodings and rtcp left empty).
pub fn get_sending_rtp_parameters(kind: MediaKind, ext: &ExtendedRtpCapabilities) -> RtpParameters {
    sending_parameters(kind, ext, false)
}

/// `getSendingRemoteRtpParameters`: the parameters for the SDP answer, with RTCP feedback
/// reduced to transport-cc or REMB.
pub fn get_sending_remote_rtp_parameters(
    kind: MediaKind,
    ext: &ExtendedRtpCapabilities,
) -> RtpParameters {
    let mut params = sending_parameters(kind, ext, true);
    let has = |uri: &str| params.header_extensions.iter().any(|e| e.uri == uri);
    let drop: &[&str] = if has(TRANSPORT_CC_URI) {
        &["goog-remb"]
    } else if has(ABS_SEND_TIME_URI) {
        &["transport-cc"]
    } else {
        &["transport-cc", "goog-remb"]
    };
    for codec in &mut params.codecs {
        codec
            .rtcp_feedback
            .retain(|fb| !drop.contains(&fb.kind.as_str()));
    }
    params
}

/// `reduceCodecs`: the first codec (and its RTX), or the one matching `cap`.
pub fn reduce_codecs(
    codecs: &[RtpCodecParameters],
    cap: Option<&RtpCodecCapability>,
) -> Result<Vec<RtpCodecParameters>, OrtcError> {
    let mut out = Vec::new();
    match cap {
        None => {
            if let Some(first) = codecs.first() {
                out.push(first.clone());
            }
            if let Some(second) = codecs.get(1).filter(|c| is_rtx(&c.mime_type)) {
                out.push(second.clone());
            }
        }
        Some(cap) => {
            for (idx, codec) in codecs.iter().enumerate() {
                let mut a = codec.parameters.clone();
                let mut b = cap.parameters.clone();
                if match_codecs(
                    CodecRef {
                        mime: &codec.mime_type,
                        clock: codec.clock_rate,
                        channels: codec.channels,
                        params: &mut a,
                    },
                    CodecRef {
                        mime: &cap.mime_type,
                        clock: cap.clock_rate,
                        channels: cap.channels,
                        params: &mut b,
                    },
                    true,
                    false,
                ) {
                    out.push(codec.clone());
                    if let Some(next) = codecs.get(idx + 1).filter(|c| is_rtx(&c.mime_type)) {
                        out.push(next.clone());
                    }
                    break;
                }
            }
            if out.is_empty() {
                return Err(OrtcError::NoMatchingCodec);
            }
        }
    }
    Ok(out)
}

pub const RTP_PROBATOR_MID: &str = "probator";
pub const RTP_PROBATOR_SSRC: u32 = 1234;
pub const RTP_PROBATOR_CODEC_PAYLOAD_TYPE: u8 = 127;

/// `generateProbatorRtpParameters`: the extra recv m-section mediasoup-client adds after the
/// first video consumer, used by the SFU for bandwidth probation.
pub fn generate_probator_rtp_parameters(video: &RtpParameters) -> Result<RtpParameters, OrtcError> {
    let mut video = video.clone();
    validate_rtp_parameters(&mut video)?;
    let mut codec = video
        .codecs
        .first()
        .cloned()
        .ok_or_else(|| OrtcError::Invalid("codecs".into()))?;
    codec.payload_type = RTP_PROBATOR_CODEC_PAYLOAD_TYPE;
    Ok(RtpParameters {
        mid: Some(RTP_PROBATOR_MID.into()),
        codecs: vec![codec],
        header_extensions: video.header_extensions,
        encodings: vec![RtpEncodingParameters {
            ssrc: Some(RTP_PROBATOR_SSRC),
            ..Default::default()
        }],
        rtcp: RtcpParameters {
            cname: Some("probator".into()),
            reduced_size: None,
        },
        msid: None,
    })
}

/// `canSend`.
pub fn can_send(kind: MediaKind, caps: &RtpCapabilities) -> bool {
    caps.codecs.iter().any(|c| c.kind == Some(kind))
}

/// `canReceive`: the first codec's payload type is one of ours.
pub fn can_receive(params: &RtpParameters, caps: &RtpCapabilities) -> bool {
    let Some(first) = params.codecs.first() else {
        return false;
    };
    caps.codecs
        .iter()
        .any(|c| c.preferred_payload_type == Some(first.payload_type))
}

/// `ortc/utils.addNackSupportForOpus`: libwebrtc supports NACK for Opus without announcing it.
pub fn add_nack_support_for_opus(caps: &mut RtpCapabilities) {
    for codec in &mut caps.codecs {
        let mime = codec.mime_type.to_ascii_lowercase();
        if (mime == "audio/opus" || mime == "audio/multiopus")
            && !codec
                .rtcp_feedback
                .iter()
                .any(|fb| fb.kind == "nack" && fb.param().is_empty())
        {
            codec.rtcp_feedback.push(RtcpFeedback::new("nack", None));
        }
    }
}

/// `ortc/utils.addHeaderExtensionSupport`.
pub fn add_header_extension_support(
    caps: &mut RtpCapabilities,
    kind: MediaKind,
    uri: &str,
    direction: Direction,
) {
    let mut preferred_id = None;
    if let Some(existing) = caps.header_extensions.iter().find(|e| e.uri == uri) {
        if existing.kind == Some(kind) {
            return;
        }
        preferred_id = Some(existing.preferred_id);
    }
    let preferred_id = preferred_id.unwrap_or_else(|| {
        let mut id = 1u8;
        while caps.header_extensions.iter().any(|e| e.preferred_id == id) {
            id += 1;
        }
        id
    });
    caps.header_extensions.push(RtpHeaderExtension {
        kind: Some(kind),
        uri: uri.to_string(),
        preferred_id,
        preferred_encrypt: false,
        direction: Some(direction),
    });
}
