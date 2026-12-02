//! RTP capabilities as the AgoraRTC Web SDK exchanges them with the gateway: its own SDP
//! parser's objects (`KP`), split into what we can only send, only receive, or both.
//!
//! - [`local_capabilities`] is `sL` + `JP` + `oL`: the codecs and header extensions of a
//!   sendonly and a recvonly offer, without RTX and without video FEC (the SDK's defaults
//!   `USE_PUB_RTX`/`USE_SUB_RTX` off, `FILTER_VIDEO_FEC` on), H.264 baseline raised
//!   (`RAISE_H264_BASELINE_PRIORITY`).
//! - [`RtpCapabilities::merged`] is `aL`: `send` + `sendrecv`, `recv` + `sendrecv`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use webrtc_engine::sdp::{self, MediaDescription};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtpMap {
    pub encoding_name: String,
    pub clock_rate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding_parameters: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Feedback {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Fmtp {
    /// Values are strings, or `null` for a bare key.
    pub parameters: Map<String, Value>,
}

/// One payload type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Codec {
    pub payload_type: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtp_map: Option<RtpMap>,
    #[serde(default)]
    pub rtcp_feedbacks: Vec<Feedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmtp: Option<Fmtp>,
}

impl Codec {
    pub fn name(&self) -> String {
        self.rtp_map
            .as_ref()
            .map(|r| r.encoding_name.to_lowercase())
            .unwrap_or_default()
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.fmtp.as_ref()?.parameters.get(key)?.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    pub entry: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    pub extension_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default)]
    pub audio_codecs: Vec<Codec>,
    #[serde(default)]
    pub audio_extensions: Vec<Extension>,
    #[serde(default)]
    pub video_codecs: Vec<Codec>,
    #[serde(default)]
    pub video_extensions: Vec<Extension>,
}

impl Capabilities {
    fn concat(&self, other: &Capabilities) -> Capabilities {
        let cat = |a: &[Codec], b: &[Codec]| a.iter().chain(b).cloned().collect();
        let catx = |a: &[Extension], b: &[Extension]| a.iter().chain(b).cloned().collect();
        Capabilities {
            audio_codecs: cat(&self.audio_codecs, &other.audio_codecs),
            audio_extensions: catx(&self.audio_extensions, &other.audio_extensions),
            video_codecs: cat(&self.video_codecs, &other.video_codecs),
            video_extensions: catx(&self.video_extensions, &other.video_extensions),
        }
    }
}

/// `{send, recv, sendrecv}` as sent in `join_v3`; the gateway answers in the same shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RtpCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recv: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sendrecv: Option<Capabilities>,
}

/// [`RtpCapabilities::merged`]: what each side sends and receives.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Merged {
    pub send: Capabilities,
    pub recv: Capabilities,
}

impl RtpCapabilities {
    /// `aL`.
    pub fn merged(&self) -> Result<Merged, String> {
        match &self.sendrecv {
            None => match (&self.send, &self.recv) {
                (Some(s), Some(r)) => Ok(Merged {
                    send: s.clone(),
                    recv: r.clone(),
                }),
                _ => Err("cannot merge rtp capabilities: send or recv missing".into()),
            },
            Some(both) => Ok(Merged {
                send: self
                    .send
                    .as_ref()
                    .map_or_else(|| both.clone(), |s| s.concat(both)),
                recv: self
                    .recv
                    .as_ref()
                    .map_or_else(|| both.clone(), |r| r.concat(both)),
            }),
        }
    }
}

impl Capabilities {
    /// Without what cannot go into an SDP line as it is ([`crate::sdp::sdp_token`]).
    pub fn sanitized(mut self) -> Self {
        use crate::sdp::sdp_token;
        for codecs in [&mut self.audio_codecs, &mut self.video_codecs] {
            codecs.retain(|c| {
                c.rtp_map
                    .as_ref()
                    .is_none_or(|r| sdp_token(&r.encoding_name))
            });
            for c in codecs.iter_mut() {
                c.rtcp_feedbacks.retain(|f| {
                    sdp_token(&f.kind)
                        && [&f.parameter, &f.additional, &f.interval]
                            .into_iter()
                            .flatten()
                            .all(|s| sdp_token(s))
                });
                if let Some(f) = &mut c.fmtp {
                    f.parameters.retain(|k, v| {
                        sdp_token(k)
                            && !v.is_array()
                            && !v.is_object()
                            && v.as_str().is_none_or(sdp_token)
                    });
                }
            }
        }
        for exts in [&mut self.audio_extensions, &mut self.video_extensions] {
            exts.retain(|e| {
                sdp_token(&e.extension_name) && e.direction.as_deref().is_none_or(sdp_token)
            });
        }
        self
    }
}

/// `KP`'s fmtp parameters: `a=b;c` → `{a: "b", c: null}`, trimmed.
pub fn parse_fmtp(config: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for part in config.split(';') {
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), Value::String(v.trim().to_string())),
            None => (part.trim(), Value::Null),
        };
        if !k.is_empty() {
            out.insert(k.to_string(), v);
        }
    }
    out
}

/// The payloads of an m-section as `KP` lists them (in m-line order).
pub fn codecs_of(m: &MediaDescription) -> Vec<Codec> {
    m.payloads
        .split_whitespace()
        .filter_map(|p| p.parse::<u8>().ok())
        .map(|pt| Codec {
            payload_type: pt,
            rtp_map: m.rtp.iter().find(|r| r.payload == pt).map(|r| RtpMap {
                encoding_name: r.codec.clone(),
                clock_rate: r.rate.unwrap_or(0),
                encoding_parameters: r.encoding.map(u32::from),
            }),
            rtcp_feedbacks: m
                .rtcp_fb
                .iter()
                .flatten()
                .filter(|f| f.payload == pt.to_string())
                .map(|f| {
                    let (parameter, additional) = match f.subtype.as_deref() {
                        Some(sub) => match sub.split_once(' ') {
                            Some((p, a)) => (Some(p.to_string()), Some(a.to_string())),
                            None => (Some(sub.to_string()), None),
                        },
                        None => (None, None),
                    };
                    Feedback {
                        kind: f.kind.clone(),
                        parameter,
                        additional,
                        interval: None,
                    }
                })
                .collect(),
            fmtp: m.fmtp.iter().find(|f| f.payload == pt).map(|f| Fmtp {
                parameters: parse_fmtp(&f.config),
            }),
        })
        .collect()
}

pub fn extensions_of(m: &MediaDescription) -> Vec<Extension> {
    m.ext
        .iter()
        .flatten()
        .map(|e| Extension {
            entry: e.value,
            direction: e.direction.clone(),
            extension_name: e.uri.clone(),
        })
        .collect()
}

fn is_fec(c: &Codec) -> bool {
    let n = c.name();
    n.contains("red") || n.contains("ulpfec") || n.contains("flexfec")
}

/// `JP(sdp, filters, direction)`: the first video and audio m-section with that direction.
fn capabilities_in(
    offer: &sdp::SessionDescription,
    direction: &str,
) -> Result<Capabilities, String> {
    // `MediaEngine::capability_offers` makes its recvonly offer with the legacy
    // `offerToReceive*: false`, which writes those sections `inactive`; same codecs.
    let wanted = |d: Option<&str>| {
        d == Some(direction) || (direction == "recvonly" && d == Some("inactive"))
    };
    let first = |kind: &str| {
        offer
            .media
            .iter()
            .find(|m| m.kind == kind && wanted(m.direction.as_deref()))
    };
    let video = first("video").ok_or("Cannot get video capabilities from SDP.")?;
    let audio = first("audio").ok_or("Cannot get audio capabilities from SDP.")?;
    let not_rtx = |c: &Codec| c.name() != "rtx";
    Ok(Capabilities {
        audio_codecs: codecs_of(audio).into_iter().filter(not_rtx).collect(),
        audio_extensions: extensions_of(audio),
        video_codecs: codecs_of(video)
            .into_iter()
            .filter(not_rtx)
            .filter(|c| !is_fec(c))
            .collect(),
        video_extensions: extensions_of(video),
    })
}

/// `sL`: from a sendonly and a recvonly offer (each with one audio and one video section,
/// as `MediaEngine::capability_offers` makes them).
pub fn local_capabilities(send_offer: &str, recv_offer: &str) -> Result<RtpCapabilities, String> {
    let send = capabilities_in(&sdp::parse(send_offer), "sendonly")?;
    let recv = capabilities_in(&sdp::parse(recv_offer), "recvonly")?;
    Ok(split(send, recv))
}

/// What an audience member sends in `join_v3`: the codecs and extensions of the recvonly
/// offer of the PeerConnection it will use, as both what it receives and what it could send.
///
/// The SDK reads them from a throwaway PeerConnection; Chrome numbers header extensions the
/// same way in every PeerConnection, LiveKit's libwebrtc does not, and an answer whose ids
/// differ from the offer's is refused ("RTP extension ID reassignment"). An audience never
/// sends, so the send side only has to be plausible.
pub fn audience_capabilities(offer: &str) -> Result<RtpCapabilities, String> {
    let recv = capabilities_in(&sdp::parse(offer), "recvonly")?;
    Ok(split(recv.clone(), recv))
}

fn split(send: Capabilities, recv: Capabilities) -> RtpCapabilities {
    let mut only_send = Capabilities::default();
    let mut only_recv = Capabilities::default();
    let mut both = Capabilities::default();
    // `oL`: a codec is shared when the same payload type is identical on both sides.
    fn split_codecs(
        s: &[Codec],
        r: &[Codec],
        os: &mut Vec<Codec>,
        or: &mut Vec<Codec>,
        b: &mut Vec<Codec>,
    ) {
        let mut matched = Vec::new();
        for c in s {
            match r
                .iter()
                .position(|x| x.payload_type == c.payload_type && x == c)
            {
                Some(i) => {
                    matched.push(i);
                    b.push(c.clone());
                }
                None => os.push(c.clone()),
            }
        }
        or.extend(
            r.iter()
                .enumerate()
                .filter(|(i, _)| !matched.contains(i))
                .map(|(_, c)| c.clone()),
        );
    }
    fn split_ext(
        s: &[Extension],
        r: &[Extension],
        os: &mut Vec<Extension>,
        or: &mut Vec<Extension>,
        b: &mut Vec<Extension>,
    ) {
        let mut matched = Vec::new();
        for e in s {
            match r
                .iter()
                .position(|x| x.entry == e.entry && x.extension_name == e.extension_name)
            {
                Some(i) => {
                    matched.push(i);
                    b.push(e.clone());
                }
                None => os.push(e.clone()),
            }
        }
        or.extend(
            r.iter()
                .enumerate()
                .filter(|(i, _)| !matched.contains(i))
                .map(|(_, e)| e.clone()),
        );
    }
    split_ext(
        &send.video_extensions,
        &recv.video_extensions,
        &mut only_send.video_extensions,
        &mut only_recv.video_extensions,
        &mut both.video_extensions,
    );
    split_codecs(
        &send.video_codecs,
        &recv.video_codecs,
        &mut only_send.video_codecs,
        &mut only_recv.video_codecs,
        &mut both.video_codecs,
    );
    split_ext(
        &send.audio_extensions,
        &recv.audio_extensions,
        &mut only_send.audio_extensions,
        &mut only_recv.audio_extensions,
        &mut both.audio_extensions,
    );
    split_codecs(
        &send.audio_codecs,
        &recv.audio_codecs,
        &mut only_send.audio_codecs,
        &mut only_recv.audio_codecs,
        &mut both.audio_codecs,
    );
    // RAISE_H264_BASELINE_PRIORITY.
    let is_h264 = |c: &Codec| c.name() == "h264";
    if let Some(e) = both
        .video_codecs
        .iter()
        .position(|c| is_h264(c) && c.param("profile-level-id") == Some("42001f"))
    {
        let t = both.video_codecs.iter().position(is_h264);
        if let Some(t) = t {
            if t < e {
                let c = both.video_codecs.remove(e);
                both.video_codecs.insert(t, c);
            }
            only_recv
                .video_codecs
                .retain(|c| !(is_h264(c) && c.param("profile-level-id") != Some("42001f")));
        }
    }
    RtpCapabilities {
        send: Some(only_send),
        recv: Some(only_recv),
        sendrecv: Some(both),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub const SEND_OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0 1\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111 63\r\nc=IN IP4 0.0.0.0\r\na=mid:0\r\n\
a=extmap:1 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\na=sendonly\r\n\
a=rtpmap:111 opus/48000/2\r\na=rtcp-fb:111 transport-cc\r\na=fmtp:111 minptime=10;useinbandfec=1\r\n\
a=rtpmap:63 red/48000/2\r\na=fmtp:63 111/111\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 96 97 102 103 116\r\nc=IN IP4 0.0.0.0\r\na=mid:1\r\n\
a=extmap:3 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time\r\na=extmap:13 urn:3gpp:video-orientation\r\na=sendonly\r\n\
a=rtpmap:96 VP8/90000\r\na=rtcp-fb:96 goog-remb\r\na=rtcp-fb:96 nack\r\na=rtcp-fb:96 nack pli\r\na=rtcp-fb:96 ccm fir\r\n\
a=rtpmap:97 rtx/90000\r\na=fmtp:97 apt=96\r\n\
a=rtpmap:102 H264/90000\r\na=fmtp:102 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f\r\n\
a=rtpmap:103 H264/90000\r\na=fmtp:103 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42001f\r\n\
a=rtpmap:116 ulpfec/90000\r\n";

    #[test]
    fn local_capabilities_split_filter_and_raise_h264_baseline() {
        let recv = SEND_OFFER
            .replace("a=sendonly", "a=recvonly")
            .replace("a=extmap:13 urn:3gpp:video-orientation\r\n", "");
        let caps = local_capabilities(SEND_OFFER, &recv).unwrap();
        let both = caps.sendrecv.as_ref().unwrap();
        let names: Vec<String> = both
            .video_codecs
            .iter()
            .map(|c| c.payload_type.to_string())
            .collect();
        // No rtx (97) nor ulpfec (116); the 42001f H.264 before the other one.
        assert_eq!(names, ["96", "103", "102"]);
        // Audio RED stays (FILTER_AUDIO_FEC is off).
        assert_eq!(both.audio_codecs.len(), 2);
        // The orientation extension is in the send offer only.
        let send = caps.send.as_ref().unwrap();
        assert_eq!(
            send.video_extensions[0].extension_name,
            "urn:3gpp:video-orientation"
        );
        assert_eq!(both.video_extensions.len(), 1);
        // The codec JSON is KP's.
        assert_eq!(
            serde_json::to_value(&both.video_codecs[0]).unwrap(),
            json!({"payloadType": 96, "rtpMap": {"encodingName": "VP8", "clockRate": 90000},
                   "rtcpFeedbacks": [{"type": "goog-remb"}, {"type": "nack"},
                                     {"type": "nack", "parameter": "pli"},
                                     {"type": "ccm", "parameter": "fir"}]})
        );
        assert_eq!(
            serde_json::to_value(&both.audio_codecs[0]).unwrap(),
            json!({"payloadType": 111, "rtpMap": {"encodingName": "opus", "clockRate": 48000, "encodingParameters": 2},
                   "rtcpFeedbacks": [{"type": "transport-cc"}],
                   "fmtp": {"parameters": {"minptime": "10", "useinbandfec": "1"}}})
        );
    }

    #[test]
    fn an_audience_shares_everything_it_receives() {
        let recv = SEND_OFFER.replace("a=sendonly", "a=recvonly");
        let caps = audience_capabilities(&recv).unwrap();
        assert_eq!(caps.send, Some(Capabilities::default()));
        assert_eq!(caps.recv, Some(Capabilities::default()));
        assert_eq!(caps.sendrecv.unwrap().video_codecs.len(), 3);
    }

    #[test]
    fn merging_appends_shared_capabilities() {
        let c = |pt| Codec {
            payload_type: pt,
            rtp_map: None,
            rtcp_feedbacks: vec![],
            fmtp: None,
        };
        let caps = RtpCapabilities {
            send: Some(Capabilities {
                video_codecs: vec![c(1)],
                ..Default::default()
            }),
            recv: None,
            sendrecv: Some(Capabilities {
                video_codecs: vec![c(2)],
                ..Default::default()
            }),
        };
        let m = caps.merged().unwrap();
        assert_eq!(m.send.video_codecs, vec![c(1), c(2)]);
        assert_eq!(m.recv.video_codecs, vec![c(2)]);
        assert!(RtpCapabilities::default().merged().is_err());
    }

    #[test]
    fn fmtp_parameters_keep_bare_keys() {
        assert_eq!(
            Value::Object(parse_fmtp("111/111")),
            json!({"111/111": null})
        );
        assert_eq!(
            Value::Object(parse_fmtp("a=1; b=x")),
            json!({"a": "1", "b": "x"})
        );
    }
}
