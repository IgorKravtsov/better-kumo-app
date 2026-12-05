//! Daily's signalling frames as daily-js 0.92.2's call machine writes and reads them.
//!
//! Every frame is JSON `{"msgStr": "<type>", "msgData": …}`; `join-for-sig` also carries
//! `mtgStr` (`domain/room`) and `from` (our session id). Server frames may add `from`
//! (a peer's session id), `serverTS`, `lTs` and, for the SFU, `tag: "soup"`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const JOIN_FOR_SIG: &str = "join-for-sig";
pub const SIG_ACK: &str = "sig-ack";
pub const SIG_PRESENCE: &str = "sig-presence";
pub const SIG_BATCH: &str = "sig-batch";
pub const SIG_BYE: &str = "sig-bye";
pub const SIG_MSG: &str = "sig-msg";
pub const SIG_DISCONNECT_PRESENCE: &str = "sig-disconnect";
pub const SIG_SESSION_DATA_UPDATED: &str = "sig-session-data-updated";
pub const ROOM_DELETED: &str = "room-deleted";
pub const TOPOLOGY_SFU: &str = "sfu";

/// The mediasoup requests (`sendSoupMsg`), answered by a `tag: "soup"` frame whose
/// `msgData._kTs` echoes our `_sendTs`.
pub mod soup {
    pub const JOIN_AS_NEW_PEER: &str = "join-as-new-peer";
    pub const CREATE_TRANSPORT: &str = "create-transport";
    pub const CONNECT_TRANSPORT: &str = "connect-transport";
    pub const RESTART_ICE: &str = "restart-ice";
    pub const SEND_TRACK: &str = "send-track";
    pub const RECV_TRACK: &str = "recv-track";
    pub const PAUSE_CONSUMER: &str = "pause-consumer";
    pub const RESUME_CONSUMER: &str = "resume-consumer";
    pub const CLOSE_CONSUMER: &str = "close-consumer";
    pub const SET_CONSUMER_LAYERS: &str = "set-consumer-layers";
    pub const PAUSE_PRODUCER: &str = "pause-producer";
    pub const RESUME_PRODUCER: &str = "resume-producer";
    pub const CLOSE_PRODUCER: &str = "close-producer";
    pub const CLOSE_CONNECTION: &str = "close-connection";
}

/// Media tags of the tracks a participant publishes.
pub mod tags {
    pub const CAM_AUDIO: &str = "cam-audio";
    pub const CAM_VIDEO: &str = "cam-video";
    pub const SCREEN_AUDIO: &str = "screen-audio";
    pub const SCREEN_VIDEO: &str = "screen-video";
}

/// Serialises a frame: `join-for-sig` with `mtgStr`/`from`, everything else plain.
pub fn frame(msg_str: &str, msg_data: Value, join: Option<(&str, &str)>) -> String {
    match join {
        Some((mtg_str, from)) => {
            json!({ "mtgStr": mtg_str, "from": from, "msgStr": msg_str, "msgData": msg_data })
        }
        None => json!({ "msgStr": msg_str, "msgData": msg_data }),
    }
    .to_string()
}

/// `_sendTs`: `"<ms>.<seq>"`.
pub fn send_ts(now_ms: u64, seq: u64) -> String {
    format!("{now_ms}.{seq}")
}

/// A participant's presence, merged onto daily-js's defaults (absent fields are defaults:
/// presence only carries non-default values). Media states are mute-reason strings: `""` is
/// on, `"U"` user-muted, `"B"` blocked, …
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Presence {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default = "muted")]
    pub audio_state: String,
    #[serde(default = "muted")]
    pub video_state: String,
    #[serde(default)]
    pub screen_video_state: Option<String>,
    #[serde(default)]
    pub screen_audio_state: Option<String>,
    #[serde(default)]
    pub screen_video: Option<bool>,
    #[serde(default)]
    pub screen_audio: Option<bool>,
    #[serde(default)]
    pub participation_type: Option<String>,
    #[serde(default)]
    pub joined_at: Option<Value>,
    #[serde(default)]
    pub user_data: Option<Value>,
}

fn muted() -> String {
    "U".into()
}

impl Presence {
    pub fn from_value(v: &Value) -> Option<Self> {
        // `user_id` is snake case on the wire.
        let mut p: Presence = serde_json::from_value(v.clone()).ok()?;
        if p.user_id.is_none() {
            p.user_id = v.get("user_id").and_then(Value::as_str).map(str::to_string);
        }
        Some(p)
    }

    pub fn audio_on(&self) -> bool {
        self.audio_state.is_empty()
    }

    pub fn video_on(&self) -> bool {
        self.video_state.is_empty()
    }

    pub fn screen_on(&self) -> bool {
        match (&self.screen_video_state, self.screen_video) {
            (Some(s), _) => s.is_empty(),
            (None, Some(on)) => on,
            _ => false,
        }
    }

    /// Hidden or audio-conference participants are not in the call's tile list.
    pub fn is_full(&self) -> bool {
        self.participation_type
            .as_deref()
            .is_none_or(|t| t == "full")
    }
}

/// Our own minimal presence: only non-default fields, as `getMinimalNonDefaultPresenceData`.
pub fn local_presence(
    id: &str,
    name: Option<&str>,
    user_id: Option<&str>,
    mic: bool,
    camera: bool,
) -> Value {
    let mut p = serde_json::Map::new();
    p.insert("id".into(), json!(id));
    p.insert("rtcType".into(), json!({ "impl": TOPOLOGY_SFU }));
    if let Some(name) = name.filter(|n| !n.is_empty()) {
        p.insert("name".into(), json!(name));
    }
    if let Some(user_id) = user_id.filter(|u| !u.is_empty()) {
        p.insert("user_id".into(), json!(user_id));
    }
    if mic {
        p.insert("audioState".into(), json!(""));
    }
    if camera {
        p.insert("videoState".into(), json!(""));
    }
    Value::Object(p)
}

/// The SFU's view of tracks, from `tag: "soup"` frames.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackUpdate {
    /// `tracks`: the full list, `[peerId, mediaTag]` pairs.
    All(BTreeMap<String, Vec<String>>),
    /// `ptracks`: per-peer replacements; an empty list removes the peer.
    Peers(BTreeMap<String, Vec<String>>),
}

/// A frame from the server, classified.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Ack(Ack),
    /// `sig-presence`: `None` presence means the peer left.
    Presence {
        peer_id: String,
        presence: Option<Presence>,
        left_reason: Option<String>,
    },
    /// A `tag: "soup"` frame.
    Soup(Soup),
    AppMessage {
        from: Option<String>,
        data: Value,
    },
    MoveMeeting {
        wss_uri: Option<String>,
        worker_id: Option<String>,
    },
    RoomDeleted,
    Other(Value),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ack {
    pub topology: Option<String>,
    pub mtg_session_id: Option<String>,
    pub sig_authz: Option<String>,
    pub presences: Vec<(String, Presence)>,
    pub l_ts: Option<u64>,
    /// `serverTS`: the server clock (ms) when it sent the ack.
    pub server_ts: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Soup {
    /// The `_sendTs` this answers, if it is an answer.
    pub k_ts: Option<String>,
    pub data: Value,
    pub tracks: Option<TrackUpdate>,
    pub consumers_closed: Vec<String>,
    pub producers_closed: Vec<String>,
    /// `activeSpeaker` with its `volume`.
    pub active_speaker: Option<(String, f64)>,
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_soup(data: Value) -> Soup {
    let mut soup = Soup {
        // We send `_sendTs` as a string; a number could not keep its digits.
        k_ts: data.get("_kTs").and_then(Value::as_str).map(str::to_string),
        ..Default::default()
    };
    if let Some(list) = data.get("tracks").and_then(Value::as_array) {
        let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for pair in list {
            if let (Some(peer), Some(tag)) = (
                pair.get(0).and_then(Value::as_str),
                pair.get(1).and_then(Value::as_str),
            ) {
                all.entry(peer.to_string())
                    .or_default()
                    .push(tag.to_string());
            }
        }
        soup.tracks = Some(TrackUpdate::All(all));
    } else if let Some(map) = data.get("ptracks").and_then(Value::as_object) {
        soup.tracks = Some(TrackUpdate::Peers(
            map.iter()
                .map(|(peer, tags)| (peer.clone(), strings(Some(tags))))
                .collect(),
        ));
    }
    soup.consumers_closed = strings(data.get("consumersClosed"));
    if let Some(id) = data.get("consumerClosed").and_then(Value::as_str) {
        soup.consumers_closed.push(id.to_string());
    }
    soup.producers_closed = strings(data.get("producersClosed"));
    if let (Some(volume), Some(peer)) = (
        data.get("volume").and_then(Value::as_f64),
        data.get("activeSpeaker").and_then(Value::as_str),
    ) {
        soup.active_speaker = Some((peer.to_string(), volume));
    }
    soup.data = data;
    soup
}

/// Classifies one server frame; `sig-batch` frames are flattened.
pub fn parse(text: &str) -> Vec<Incoming> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    classify(v)
}

fn classify(v: Value) -> Vec<Incoming> {
    let msg_str = v
        .get("msgStr")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if v.get("tag").and_then(Value::as_str) == Some("soup") {
        return vec![Incoming::Soup(parse_soup(
            v.get("msgData").cloned().unwrap_or(Value::Null),
        ))];
    }
    match msg_str.as_str() {
        SIG_BATCH => v
            .get("msgs")
            .and_then(Value::as_array)
            .map(|msgs| msgs.iter().cloned().flat_map(classify).collect())
            .unwrap_or_default(),
        SIG_ACK => {
            let presences = v
                .get("presences")
                .and_then(Value::as_array)
                .map(|ps| {
                    ps.iter()
                        .filter_map(|p| {
                            let id = p.get("id").and_then(Value::as_str)?.to_string();
                            Some((id, Presence::from_value(p)?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            vec![Incoming::Ack(Ack {
                topology: v
                    .get("topology")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                mtg_session_id: v
                    .pointer("/mtgSession/id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                sig_authz: v
                    .get("sigAuthz")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                presences,
                l_ts: v.get("lTs").and_then(Value::as_u64),
                server_ts: v.get("serverTS").and_then(Value::as_u64),
            })]
        }
        SIG_PRESENCE => {
            let Some(peer_id) = v.get("from").and_then(Value::as_str) else {
                return Vec::new();
            };
            let data = v.get("msgData").cloned().unwrap_or(Value::Null);
            let presence = if data.is_null() || data.as_str() == Some(SIG_DISCONNECT_PRESENCE) {
                None
            } else {
                Presence::from_value(&data)
            };
            vec![Incoming::Presence {
                peer_id: peer_id.to_string(),
                presence,
                left_reason: v
                    .get("leftReason")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }]
        }
        SIG_MSG => vec![Incoming::AppMessage {
            from: v.get("from").and_then(Value::as_str).map(str::to_string),
            data: v.get("msgData").cloned().unwrap_or(Value::Null),
        }],
        ROOM_DELETED => vec![Incoming::RoomDeleted],
        _ if v.get("moveMeeting").is_some() => {
            let m = &v["moveMeeting"];
            vec![Incoming::MoveMeeting {
                wss_uri: m.get("wssUri").and_then(Value::as_str).map(str::to_string),
                worker_id: m
                    .get("workerId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            }]
        }
        _ => vec![Incoming::Other(v)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_for_sig_carries_mtg_str_and_from() {
        let f: Value = serde_json::from_str(&frame(
            JOIN_FOR_SIG,
            json!({"sfuRequired": true}),
            Some(("acme/r1", "me")),
        ))
        .unwrap();
        assert_eq!(f["mtgStr"], "acme/r1");
        assert_eq!(f["from"], "me");
        assert_eq!(f["msgStr"], "join-for-sig");
        let f: Value = serde_json::from_str(&frame(SIG_ACK, json!({"lTs": 5}), None)).unwrap();
        assert!(f.get("from").is_none());
    }

    #[test]
    fn classifies_frames() {
        let ack = r#"{"msgStr":"sig-ack","topology":"sfu","mtgSession":{"id":"m1"},"serverTS":1,
            "presences":[{"id":"p1","name":"Ada","user_id":"e1","audioState":""}]}"#;
        let Incoming::Ack(a) = &parse(ack)[0] else {
            panic!()
        };
        assert_eq!(a.topology.as_deref(), Some("sfu"));
        assert_eq!(a.mtg_session_id.as_deref(), Some("m1"));
        assert_eq!(a.presences[0].1.user_id.as_deref(), Some("e1"));
        assert!(a.presences[0].1.audio_on() && !a.presences[0].1.video_on());

        let batch = r#"{"msgStr":"sig-batch","msgs":[
            {"msgStr":"sig-presence","from":"p2","msgData":{"id":"p2","name":"Bo","videoState":""}},
            {"msgStr":"sig-presence","from":"p3","msgData":"sig-disconnect","leftReason":"left"}]}"#;
        let got = parse(batch);
        assert!(
            matches!(&got[0], Incoming::Presence { peer_id, presence: Some(p), .. } if peer_id == "p2" && p.video_on())
        );
        assert!(
            matches!(&got[1], Incoming::Presence { presence: None, left_reason: Some(r), .. } if r == "left")
        );

        let soup = r#"{"tag":"soup","msgData":{"_kTs":"17.3","tracks":[["p1","cam-audio"],["p1","cam-video"],["p2","cam-audio"]]}}"#;
        let Incoming::Soup(s) = &parse(soup)[0] else {
            panic!()
        };
        assert_eq!(s.k_ts.as_deref(), Some("17.3"));
        let Some(TrackUpdate::All(all)) = &s.tracks else {
            panic!()
        };
        assert_eq!(all["p1"], vec!["cam-audio", "cam-video"]);

        let soup = r#"{"tag":"soup","msgData":{"ptracks":{"p1":[],"p4":["screen-video"]},"activeSpeaker":"p4","volume":0.4,"consumerClosed":"c9"}}"#;
        let Incoming::Soup(s) = &parse(soup)[0] else {
            panic!()
        };
        assert_eq!(s.active_speaker, Some(("p4".into(), 0.4)));
        assert_eq!(s.consumers_closed, vec!["c9"]);
        assert!(matches!(&s.tracks, Some(TrackUpdate::Peers(p)) if p["p1"].is_empty()));
        assert!(parse("PING{}").is_empty());
    }

    #[test]
    fn local_presence_is_minimal() {
        let p = local_presence("me", Some("Ada"), Some("e1"), true, false);
        assert_eq!(
            p,
            json!({"id": "me", "rtcType": {"impl": "sfu"}, "name": "Ada", "user_id": "e1", "audioState": ""})
        );
    }
}
