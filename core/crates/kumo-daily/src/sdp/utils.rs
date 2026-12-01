//! mediasoup-client 3.21.0's `sdp/commonUtils.ts` and `sdp/unifiedPlanUtils.ts`.
//! Ported from mediasoup-client (ISC License, Copyright © 2015, Iñaki Baz Castillo).

use indexmap::IndexMap;

use super::{MediaDescription, SessionDescription, parse_params, write_params};
use crate::rtp::{
    DtlsFingerprint, DtlsParameters, DtlsRole, MediaKind, ParamValue, RtcpFeedback,
    RtpCapabilities, RtpCodecCapability, RtpEncodingParameters, RtpHeaderExtension, RtpParameters,
    RtxParameters,
};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum SdpError {
    #[error("no a=setup found at SDP session or media level")]
    NoSetup,
    #[error("no a=fingerprint found at SDP session or media level")]
    NoFingerprint,
    #[error("no a=ssrc lines found")]
    NoSsrc,
    #[error("no m-section with mid {0}")]
    NoMid(String),
}

/// `extractRtpCapabilities`: the codecs and header extensions of a local description.
pub fn extract_rtp_capabilities(sdp: &SessionDescription) -> RtpCapabilities {
    let mut codecs: IndexMap<u8, RtpCodecCapability> = IndexMap::new();
    let mut exts: IndexMap<u8, RtpHeaderExtension> = IndexMap::new();
    for m in &sdp.media {
        let Some(kind) =
            MediaKind::parse(&m.kind).filter(|_| m.kind == "audio" || m.kind == "video")
        else {
            continue;
        };
        for rtp in &m.rtp {
            codecs.insert(
                rtp.payload,
                RtpCodecCapability {
                    kind: Some(kind),
                    mime_type: format!("{}/{}", m.kind, rtp.codec),
                    preferred_payload_type: Some(rtp.payload),
                    clock_rate: rtp.rate.unwrap_or_default(),
                    channels: rtp.encoding,
                    parameters: Default::default(),
                    rtcp_feedback: Vec::new(),
                },
            );
        }
        for fmtp in &m.fmtp {
            let mut parameters = parse_params(&fmtp.config);
            let Some(codec) = codecs.get_mut(&fmtp.payload) else {
                continue;
            };
            if let Some(v) = parameters.get_mut("profile-level-id") {
                *v = ParamValue::Str(v.to_string());
            }
            codec.parameters = parameters;
        }
        for fb in m.rtcp_fb.iter().flatten() {
            let feedback = RtcpFeedback {
                kind: fb.kind.clone(),
                parameter: fb.subtype.clone().filter(|s| !s.is_empty()),
            };
            if fb.payload != "*" {
                let Some(codec) = fb
                    .payload
                    .parse::<u8>()
                    .ok()
                    .and_then(|pt| codecs.get_mut(&pt))
                else {
                    continue;
                };
                codec.rtcp_feedback.push(feedback);
            } else {
                for codec in codecs.values_mut() {
                    if codec.kind == Some(kind) && !crate::ortc::is_rtx(&codec.mime_type) {
                        codec.rtcp_feedback.push(feedback.clone());
                    }
                }
            }
        }
        for ext in m.ext.iter().flatten() {
            if ext.encrypt_uri.is_some() {
                continue;
            }
            exts.insert(
                ext.value,
                RtpHeaderExtension {
                    kind: Some(kind),
                    uri: ext.uri.clone(),
                    preferred_id: ext.value,
                    preferred_encrypt: false,
                    direction: None,
                },
            );
        }
    }
    RtpCapabilities {
        codecs: codecs.into_values().collect(),
        header_extensions: exts.into_values().collect(),
    }
}

/// `extractDtlsParameters`.
pub fn extract_dtls_parameters(sdp: &SessionDescription) -> Result<DtlsParameters, SdpError> {
    let first = sdp.media.iter().find(|m| m.port != 0);
    let setup = sdp
        .setup
        .clone()
        .or_else(|| first.and_then(|m| m.setup.clone()))
        .ok_or(SdpError::NoSetup)?;
    let fingerprint = sdp
        .fingerprint
        .clone()
        .or_else(|| first.and_then(|m| m.fingerprint.clone()))
        .ok_or(SdpError::NoFingerprint)?;
    let role = match setup.as_str() {
        "active" => Some(DtlsRole::Client),
        "passive" => Some(DtlsRole::Server),
        "actpass" => Some(DtlsRole::Auto),
        _ => None,
    };
    Ok(DtlsParameters {
        role,
        fingerprints: vec![DtlsFingerprint {
            algorithm: fingerprint.kind,
            value: fingerprint.hash,
        }],
    })
}

/// `getCname`.
pub fn get_cname(m: &MediaDescription) -> String {
    m.ssrcs
        .iter()
        .flatten()
        .find(|s| s.attribute == "cname")
        .and_then(|s| s.value.clone())
        .unwrap_or_default()
}

/// `unifiedPlanUtils.getRtpEncodings`: one encoding per media SSRC, with RTX from FID groups.
pub fn get_rtp_encodings(
    m: &MediaDescription,
    codec_count: usize,
) -> Result<Vec<RtpEncodingParameters>, SdpError> {
    let mut ssrcs: Vec<u32> = Vec::new();
    for s in m.ssrcs.iter().flatten() {
        if s.id != 0 && !ssrcs.contains(&s.id) {
            ssrcs.push(s.id);
        }
    }
    if ssrcs.is_empty() {
        return Err(SdpError::NoSsrc);
    }
    let mut map: IndexMap<u32, Option<u32>> = IndexMap::new();
    for g in m.ssrc_groups.iter().flatten() {
        if g.semantics != "FID" {
            continue;
        }
        let mut it = g
            .ssrcs
            .split_whitespace()
            .map(|s| s.parse::<u32>().unwrap_or_default());
        let (ssrc, rtx) = (it.next().unwrap_or_default(), it.next().unwrap_or_default());
        if let Some(pos) = ssrcs.iter().position(|s| *s == ssrc) {
            ssrcs.remove(pos);
            ssrcs.retain(|s| *s != rtx);
            map.insert(ssrc, Some(rtx));
        }
    }
    for s in ssrcs {
        map.insert(s, None);
    }
    Ok(map
        .into_iter()
        .map(|(ssrc, rtx)| RtpEncodingParameters {
            ssrc: Some(ssrc),
            rtx: rtx
                .filter(|r| *r != 0 && codec_count > 1)
                .map(|ssrc| RtxParameters { ssrc }),
            ..Default::default()
        })
        .collect())
}

/// `getMsidStreamIdAndTrackId`.
pub fn msid_stream_id(msid: Option<&str>) -> Option<String> {
    msid.and_then(|m| m.split_whitespace().next())
        .map(str::to_string)
}

/// `applyCodecParameters` on a local answer, as text: sets Opus `stereo` from the offer's
/// `sprop-stereo` in the m-section with `mid`. Other lines are left untouched.
pub fn apply_codec_parameters(
    answer: &str,
    mid: &str,
    offer: &RtpParameters,
) -> Result<String, SdpError> {
    let mut lines: Vec<String> = answer.split("\r\n").map(str::to_string).collect();
    let trailing = lines.last().is_some_and(String::is_empty);
    if trailing {
        lines.pop();
    }
    // Locate the m-section.
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("m="))
        .map(|(i, _)| i)
        .collect();
    let section = starts
        .iter()
        .enumerate()
        .map(|(n, &s)| (s, starts.get(n + 1).copied().unwrap_or(lines.len())))
        .find(|&(s, e)| {
            lines[s..e]
                .iter()
                .any(|l| l.strip_prefix("a=mid:").is_some_and(|m| m.trim() == mid))
        })
        .ok_or_else(|| SdpError::NoMid(mid.to_string()))?;
    let (start, mut end) = section;
    for codec in &offer.codecs {
        if !codec.mime_type.eq_ignore_ascii_case("audio/opus") {
            continue;
        }
        let pt = codec.payload_type;
        let rtpmap = format!("a=rtpmap:{pt} ");
        let Some(rtp_idx) = (start..end).find(|&i| lines[i].starts_with(&rtpmap)) else {
            continue;
        };
        let fmtp_prefix = format!("a=fmtp:{pt} ");
        let fmtp_idx = match (start..end).find(|&i| lines[i].starts_with(&fmtp_prefix)) {
            Some(i) => i,
            None => {
                lines.insert(rtp_idx + 1, fmtp_prefix.clone());
                end += 1;
                rtp_idx + 1
            }
        };
        let mut params = parse_params(&lines[fmtp_idx][fmtp_prefix.len()..]);
        if let Some(sprop) = codec.parameters.get("sprop-stereo") {
            params.insert(
                "stereo".into(),
                ParamValue::Int(i64::from(sprop.truthy_number())),
            );
        }
        lines[fmtp_idx] = format!("{fmtp_prefix}{}", write_params(&params));
    }
    let mut out = lines.join("\r\n");
    if trailing {
        out.push_str("\r\n");
    }
    Ok(out)
}
