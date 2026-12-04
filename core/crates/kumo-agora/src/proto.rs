//! The gateway's WebSocket messages (AgoraRTC 4.19.2's `GatewaySignal` / `QI`, `getJoinMessage`,
//! `GatewayClient.subscribe` …). Text frames of JSON:
//!
//! - a request `{"_id": <6 hex>, "_type": <type>, "_message": {...}}` (no `_message` when the
//!   SDK passes none);
//! - its answer `{"_id", "_result": "success" | …, "_message"}`;
//! - an event `{"_type", "_message"}`.

use serde_json::{Map, Value, json};

use crate::sdp::Kind;

/// `store.p2pId`: 0, incremented once by the first PeerConnection.
pub const P2P_ID: u32 = 1;

pub mod types {
    pub const JOIN: &str = "join_v3";
    pub const LEAVE: &str = "leave";
    pub const PING: &str = "ping";
    pub const PING_BACK: &str = "ping_back";
    pub const SUBSCRIBE: &str = "subscribe";
    pub const UNSUBSCRIBE: &str = "unsubscribe";
    pub const SET_CLIENT_ROLE: &str = "set_client_role";
}

/// A remote user's id as the gateway sends it: a number, or the string uid the user joined
/// with (Kumospace joins with census ids). Sent back as it came (`stream_id`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Uid(pub String, pub bool);

impl Uid {
    pub fn from_value(v: &Value) -> Option<Uid> {
        match v {
            Value::String(s) => Some(Uid(s.clone(), true)),
            Value::Number(n) => Some(Uid(n.to_string(), false)),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        if self.1 {
            json!(self.0)
        } else {
            self.0
                .parse::<u64>()
                .map(Value::from)
                .unwrap_or_else(|_| json!(self.0))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What `join_v3` needs beyond our transport.
#[derive(Clone)]
pub struct JoinParams<'a> {
    pub session_id: &'a str,
    pub app_id: &'a str,
    pub token: &'a str,
    pub channel: &'a str,
    pub string_uid: Option<&'a str>,
    /// [`crate::ap::ChooseServer::ap_response`] for the gateway we are on.
    pub ap_response: Value,
    /// `{iceParameters, dtlsParameters}` ([`crate::sdp::local_transport`]).
    pub transport: Value,
    pub rtp_capabilities: Value,
    pub process_id: &'a str,
    pub browser: &'a str,
    pub join_ts: u64,
}

impl std::fmt::Debug for JoinParams<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinParams")
            .field("channel", &self.channel)
            .field("string_uid", &self.string_uid)
            .finish_non_exhaustive()
    }
}

/// `getJoinMessage({ortc})` for an audience member in `live` mode with VP8, the SDK's defaults
/// otherwise (published-user lists on, at most 50 subscriptions).
pub fn join_message(p: &JoinParams<'_>) -> Value {
    let mut details = Map::new();
    if let Some(s) = p.string_uid {
        details.insert("6".into(), json!(s));
    }
    let mut ortc = p.transport.clone();
    if let Some(o) = ortc.as_object_mut() {
        o.insert("rtpCapabilities".into(), p.rtp_capabilities.clone());
        o.insert("version".into(), json!("2"));
    }
    let mut m = json!({
        "p2p_id": P2P_ID,
        "session_id": p.session_id,
        "app_id": p.app_id,
        "channel_key": p.token,
        "channel_name": p.channel,
        "sdk_version": crate::ap::SDK_VERSION,
        "browser": p.browser,
        "process_id": p.process_id,
        "mode": "live",
        "codec": "vp8",
        "role": "audience",
        "has_changed_gateway": false,
        "ap_response": p.ap_response,
        "extend": "",
        "details": details,
        "features": {"rejoin": true},
        "attributes": {"userAttributes": {
            "enablePublishedUserList": true,
            "maxSubscription": 50,
            "enableUserLicenseCheck": true,
            "enableDataStream2": false,
            "enableUserAutoRebalanceCheck": true,
            "enableXR": false
        }},
        "join_ts": p.join_ts,
        "ortc": ortc,
    });
    if let (Some(s), Some(o)) = (p.string_uid, m.as_object_mut()) {
        o.insert("string_uid".into(), json!(s));
    }
    m
}

/// `GatewayClient.subscribe(uid, {stream_type, ssrcId})`.
pub fn subscribe_message(stream_id: &Uid, kind: Kind, ssrc: u32) -> Value {
    json!({
        "stream_id": stream_id.to_value(),
        "stream_type": kind.as_str(),
        "mode": "live",
        "codec": "vp8",
        "p2p_id": P2P_ID,
        "twcc": false,
        "rtx": false,
        "extend": "",
        "ssrcId": ssrc,
    })
}

/// `GatewayClient.unsubscribe(createUnsubscribeMessage(…), uid)`.
pub fn unsubscribe_message(stream_id: &Uid, streams: &[(Kind, u32)]) -> Value {
    json!({
        "p2p_id": P2P_ID,
        "ortc": streams
            .iter()
            .map(|(k, ssrc)| json!({"stream_type": k.as_str(), "ssrcId": ssrc}))
            .collect::<Vec<_>>(),
        "stream_id": stream_id.to_value(),
    })
}

/// A request frame.
pub fn request(id: &str, kind: &str, message: Option<Value>) -> String {
    // In the SDK's key order (serde_json's maps are sorted).
    let message = message
        .map(|m| format!(",\"_message\":{m}"))
        .unwrap_or_default();
    format!(
        "{{\"_id\":{},\"_type\":{}{message}}}",
        json!(id),
        json!(kind)
    )
}

/// A frame that is not an answer (`QI.send`/`upload`).
pub fn notice(kind: &str, message: Value) -> String {
    format!("{{\"_type\":{},\"_message\":{message}}}", json!(kind))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        id: String,
        ok: bool,
        message: Value,
    },
    Event {
        kind: String,
        message: Value,
    },
}

pub fn parse_incoming(text: &str) -> Option<Incoming> {
    let v: Value = serde_json::from_str(text).ok()?;
    let message = v.get("_message").cloned().unwrap_or(Value::Null);
    if let Some(id) = v.get("_id").and_then(Value::as_str) {
        return Some(Incoming::Response {
            id: id.to_string(),
            ok: v.get("_result").and_then(Value::as_str) == Some("success"),
            message,
        });
    }
    Some(Incoming::Event {
        kind: v.get("_type")?.as_str()?.to_string(),
        message,
    })
}

/// The error code of a failed answer (`error_code` or `code`).
pub fn error_code(message: &Value) -> Option<i64> {
    message
        .get("error_code")
        .or_else(|| message.get("code"))
        .and_then(|c| c.as_i64().or_else(|| c.as_str()?.parse().ok()))
}

/// A user in `on_published_user_list`.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedUser {
    pub uid: Uid,
    pub uint_id: Option<u64>,
    pub audio: Option<u32>,
    pub video: Option<u32>,
    pub video_rtx: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    UserOnline {
        uid: Uid,
        uint_id: Option<u64>,
    },
    UserOffline {
        uid: Uid,
        reason: Option<Value>,
    },
    /// `on_add_audio_stream` / `on_add_video_stream`: a track is published.
    AddStream {
        kind: Kind,
        uid: Uid,
        uint_id: Option<u64>,
        ssrc: Option<u32>,
        rtx: Option<u32>,
        /// Present when the gateway answers with ORTC parameters (`_videoOrtc`).
        ortc: Option<Value>,
    },
    /// `on_remove_stream`: the user unpublished everything.
    RemoveStream {
        uid: Uid,
    },
    Mute {
        kind: Kind,
        uid: Uid,
        muted: bool,
    },
    /// `enable_local_*` / `disable_local_*`.
    LocalEnabled {
        kind: Kind,
        uid: Uid,
        enabled: bool,
    },
    PublishedUsers(Vec<PublishedUser>),
    TokenWillExpire,
    TokenDidExpire,
    /// `on_user_banned` (14 uid, 15 ip, 16 channel) or `on_user_license_banned`.
    Banned {
        code: Option<i64>,
    },
    /// `on_notification {code}`.
    Notification {
        code: Option<i64>,
    },
    /// `on_p2p_lost {p2pid}`: the gateway lost our media path (the SDK reconnects).
    P2pLost {
        p2p_id: Option<u64>,
    },
    Other(String),
}

fn u32_of(v: Option<&Value>) -> Option<u32> {
    let v = v?;
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .and_then(|n| u32::try_from(n).ok())
}

fn u64_of(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

pub fn parse_event(kind: &str, m: &Value) -> Event {
    let uid = || m.get("uid").and_then(Uid::from_value);
    let with_uid = |f: &dyn Fn(Uid) -> Event| uid().map(f).unwrap_or(Event::Other(kind.into()));
    match kind {
        "on_user_online" => with_uid(&|uid| Event::UserOnline {
            uid,
            uint_id: u64_of(m.get("uint_id")),
        }),
        "on_user_offline" => with_uid(&|uid| Event::UserOffline {
            uid,
            reason: m.get("reason").cloned(),
        }),
        "on_add_audio_stream" | "on_add_video_stream" => {
            let k = if kind == "on_add_audio_stream" {
                Kind::Audio
            } else {
                Kind::Video
            };
            with_uid(&|uid| Event::AddStream {
                kind: k,
                uid,
                uint_id: u64_of(m.get("uint_id")),
                ssrc: u32_of(m.get("ssrcId")),
                rtx: u32_of(m.get("rtxSsrcId")),
                ortc: m.get("ortc").filter(|o| !o.is_null()).cloned(),
            })
        }
        "on_remove_stream" => with_uid(&|uid| Event::RemoveStream { uid }),
        "mute_audio" | "unmute_audio" | "mute_video" | "unmute_video" => {
            let k = if kind.ends_with("audio") {
                Kind::Audio
            } else {
                Kind::Video
            };
            with_uid(&|uid| Event::Mute {
                kind: k,
                uid,
                muted: kind.starts_with("mute"),
            })
        }
        "enable_local_audio"
        | "disable_local_audio"
        | "enable_local_video"
        | "disable_local_video" => {
            let k = if kind.ends_with("audio") {
                Kind::Audio
            } else {
                Kind::Video
            };
            with_uid(&|uid| Event::LocalEnabled {
                kind: k,
                uid,
                enabled: kind.starts_with("enable"),
            })
        }
        "on_published_user_list" => Event::PublishedUsers(
            m.get("users")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|u| {
                    // `string_id || stream_id`.
                    let uid = u
                        .get("string_id")
                        .filter(|s| s.as_str().is_some_and(|s| !s.is_empty()))
                        .or_else(|| u.get("stream_id"))
                        .and_then(Uid::from_value)?;
                    let bits = u64_of(u.get("stream_type")).unwrap_or(0);
                    Some(PublishedUser {
                        uid,
                        uint_id: u64_of(u.get("stream_id")),
                        // iI: Audio 1, LwoVideo 2, Video 4.
                        audio: (bits & 1 != 0)
                            .then(|| u32_of(u.get("audio_ssrc")))
                            .flatten(),
                        video: (bits & 6 != 0)
                            .then(|| u32_of(u.get("video_ssrc")))
                            .flatten(),
                        video_rtx: u32_of(u.get("video_rtx")),
                    })
                })
                .collect(),
        ),
        "on_token_privilege_will_expire" => Event::TokenWillExpire,
        "on_token_privilege_did_expire" => Event::TokenDidExpire,
        "on_user_banned" | "on_user_license_banned" => Event::Banned {
            code: error_code(m),
        },
        "on_notification" => Event::Notification {
            code: m.get("code").and_then(Value::as_i64),
        },
        "on_p2p_lost" => Event::P2pLost {
            p2p_id: u64_of(m.get("p2pid")),
        },
        _ => Event::Other(kind.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_message_is_getjoinmessage_for_an_audience_member() {
        let p = JoinParams {
            session_id: "SID",
            app_id: "APP",
            token: "TOKEN",
            channel: "chan",
            string_uid: Some("census-1"),
            ap_response: json!({"ticket": "CERT"}),
            transport: json!({"iceParameters": {"iceUfrag": "u", "icePwd": "p"},
                              "dtlsParameters": {"fingerprints": []}}),
            rtp_capabilities: json!({"send": {}, "recv": {}, "sendrecv": {}}),
            process_id: "process-1",
            browser: "Kumo",
            join_ts: 5,
        };
        let m = join_message(&p);
        assert_eq!(m["role"], "audience");
        assert_eq!(m["mode"], "live");
        assert_eq!(m["codec"], "vp8");
        assert_eq!(m["channel_key"], "TOKEN");
        assert_eq!(m["sdk_version"], "4.19.2");
        assert_eq!(m["p2p_id"], 1);
        assert_eq!(m["string_uid"], "census-1");
        assert_eq!(m["details"], json!({"6": "census-1"}));
        assert_eq!(m["ortc"]["version"], "2");
        assert_eq!(m["ortc"]["iceParameters"]["iceUfrag"], "u");
        assert_eq!(
            m["ortc"]["rtpCapabilities"],
            json!({"send": {}, "recv": {}, "sendrecv": {}})
        );
        assert_eq!(
            m["attributes"]["userAttributes"]["enablePublishedUserList"],
            true
        );
        assert_eq!(m["ap_response"]["ticket"], "CERT");
        assert!(!format!("{p:?}").contains("TOKEN"));
    }

    #[test]
    fn requests_and_answers() {
        assert_eq!(
            request("abc123", "leave", None),
            r#"{"_id":"abc123","_type":"leave"}"#
        );
        assert_eq!(
            request("abc123", "ping", Some(json!({}))),
            r#"{"_id":"abc123","_type":"ping","_message":{}}"#
        );
        assert_eq!(
            parse_incoming(r#"{"_id":"abc123","_result":"success","_message":{"uid":5}}"#),
            Some(Incoming::Response {
                id: "abc123".into(),
                ok: true,
                message: json!({"uid": 5})
            })
        );
        assert_eq!(
            parse_incoming(r#"{"_type":"on_user_online","_message":{"uid":"a"}}"#),
            Some(Incoming::Event {
                kind: "on_user_online".into(),
                message: json!({"uid": "a"})
            })
        );
        assert_eq!(
            error_code(&json!({"error_code": 17, "error_str": "x"})),
            Some(17)
        );
        assert_eq!(
            notice("ping_back", json!({"pingpongElapse": 12})),
            r#"{"_type":"ping_back","_message":{"pingpongElapse":12}}"#
        );
    }

    #[test]
    fn subscriptions_send_the_uid_back_as_it_came() {
        let s = Uid::from_value(&json!("census-1")).unwrap();
        let n = Uid::from_value(&json!(42)).unwrap();
        assert_eq!(
            subscribe_message(&s, Kind::Video, 777),
            json!({"stream_id": "census-1", "stream_type": "video", "mode": "live", "codec": "vp8",
                   "p2p_id": 1, "twcc": false, "rtx": false, "extend": "", "ssrcId": 777})
        );
        assert_eq!(subscribe_message(&n, Kind::Audio, 1)["stream_id"], 42);
        assert_eq!(
            unsubscribe_message(&n, &[(Kind::Audio, 1)]),
            json!({"p2p_id": 1, "ortc": [{"stream_type": "audio", "ssrcId": 1}], "stream_id": 42})
        );
    }

    #[test]
    fn events() {
        assert_eq!(
            parse_event(
                "on_add_video_stream",
                &json!({"uid": "census-1", "uint_id": 99, "ssrcId": 1234, "cname": "x", "rtxSsrcId": 1235})
            ),
            Event::AddStream {
                kind: Kind::Video,
                uid: Uid("census-1".into(), true),
                uint_id: Some(99),
                ssrc: Some(1234),
                rtx: Some(1235),
                ortc: None
            }
        );
        assert_eq!(
            parse_event("mute_audio", &json!({"uid": 7})),
            Event::Mute {
                kind: Kind::Audio,
                uid: Uid("7".into(), false),
                muted: true
            }
        );
        assert_eq!(
            parse_event("disable_local_video", &json!({"uid": 7})),
            Event::LocalEnabled {
                kind: Kind::Video,
                uid: Uid("7".into(), false),
                enabled: false
            }
        );
        assert_eq!(
            parse_event(
                "on_published_user_list",
                &json!({"users": [{"stream_id": 99, "string_id": "census-1", "stream_type": 5,
                                   "audio_ssrc": 11, "video_ssrc": 22, "video_rtx": 23},
                                  {"stream_id": 100, "stream_type": 1, "audio_ssrc": 33}]})
            ),
            Event::PublishedUsers(vec![
                PublishedUser {
                    uid: Uid("census-1".into(), true),
                    uint_id: Some(99),
                    audio: Some(11),
                    video: Some(22),
                    video_rtx: Some(23)
                },
                PublishedUser {
                    uid: Uid("100".into(), false),
                    uint_id: Some(100),
                    audio: Some(33),
                    video: None,
                    video_rtx: None
                }
            ])
        );
        assert_eq!(
            parse_event("on_token_privilege_did_expire", &json!({})),
            Event::TokenDidExpire
        );
        assert_eq!(
            parse_event("on_user_banned", &json!({"error_code": 14})),
            Event::Banned { code: Some(14) }
        );
        assert_eq!(
            parse_event("on_p2p_lost", &json!({"p2pid": "1"})),
            Event::P2pLost { p2p_id: Some(1) }
        );
    }
}
