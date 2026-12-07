//! Meetings (recording and transcription), through Kumo: Better Kumo's meetings service reads a
//! call from the official app's page with a small script (`window.__kumoMeet.tick(capture)`,
//! `kumo-meetings`' `page.js`): who is in the call, who you hear, the Zone, and every voice as
//! 16 kHz mono PCM. Kumo answers the same calls from its own call, with the audio
//! `calls/heard.rs` taps from the WebRTC engine, as `bridge.rs` answers the Desktop bridge's.
//!
//! The taps run only while the service asks for capture (recording, or listening for a meeting
//! to start); otherwise nothing is captured or kept.

// The browser build has no Relay to answer: the page interface is native only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::sync::Weak;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
#[cfg(not(target_arch = "wasm32"))]
use futures_util::future::BoxFuture;
use kumo_core::call::{CallPhase, CallView};
use kumo_core::desktop::NearbyRoom;
#[cfg(not(target_arch = "wasm32"))]
use kumo_relay::MeetingPage;
use serde_json::{Value, json};

use crate::backend::Backend;
use crate::bridge::KumoPage;

/// 16 kHz mono PCM heard in the call; `peer_id` is the Daily participant, `None` is you.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub peer_id: Option<String>,
    pub at_ms: i64,
    pub samples: Vec<i16>,
}

/// What the meetings service asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// `page.js` itself: there is nothing to install.
    Install,
    Tick {
        capture: bool,
    },
}

fn ask(expression: &str) -> Option<Ask> {
    let e = expression.trim();
    if e.starts_with("(() =>") {
        return Some(Ask::Install);
    }
    if !e.contains("window.__kumoMeet") {
        return None;
    }
    if e.contains(".tick(true)") {
        Some(Ask::Tick { capture: true })
    } else if e.contains(".tick(false)") {
        Some(Ask::Tick { capture: false })
    } else {
        None
    }
}

/// The call as meetings read it, at one poll.
#[derive(Debug, Clone)]
pub struct Reading {
    pub view: CallView,
    /// Your Zone's name, empty outside Zones.
    pub zone: String,
    /// How many voices are being captured now.
    pub capturing: usize,
    /// The audio heard since the last poll.
    pub heard: Vec<Heard>,
    /// Why the call's audio cannot be captured (a microphone that does not open), once.
    pub error: Option<String>,
    /// Names by census key, for Broadcast presenters (heard as `agora:<kind>:<generation>:<census key>`).
    pub names: HashMap<String, String>,
}

/// Kumo's call, as meetings reach it: [`LiveCall`] in the app, a fake in tests.
/// Send and Sync natively, where the Relay reads it from its own tasks.
pub trait MeetingCall: kumo_core::platform::MaybeSend + kumo_core::platform::MaybeSync {
    /// Reads the call; `capture` keeps the audio taps running, `false` stops them. Fails when
    /// Kumo is closing or has another space or account open than the Relay was started for.
    fn read(&self, capture: bool) -> anyhow::Result<Reading>;
    /// Posts `text` to Nearby Chat.
    fn send_nearby(&self, text: &str) -> anyhow::Result<()>;
}

/// `window.__kumoMeet.tick(capture)`'s answer: `me` and `people` by census key (as the official
/// app's Daily `user_id`), the people you hear being the ones in the call with you. `known`
/// keeps who each Daily participant was during this call, so the last words of someone who
/// just left earshot still carry their name (the page script keeps them too).
fn tick(r: Reading, known: &mut HashMap<String, (String, String)>) -> Value {
    let Reading {
        view,
        zone,
        capturing,
        heard,
        error,
        names,
    } = r;
    if view.phase != CallPhase::Joined {
        known.clear();
        return json!({
            "inCall": false, "me": null, "people": [], "zone": "", "capturing": 0,
            "error": error, "chunks": [],
        });
    }
    let person = |t: &kumo_core::call::CallTile| json!({"id": t.key, "name": t.name});
    let me = view.tiles.iter().find(|t| t.is_local);
    let people: Vec<_> = view
        .tiles
        .iter()
        // You in another app (the official one beside Kumo) are not someone you meet.
        .filter(|t| !t.is_local && t.in_call && me.is_none_or(|m| m.key != t.key))
        .collect();
    for t in &people {
        if let Some(peer) = &t.participant_id {
            known.insert(peer.clone(), (t.key.clone(), t.name.clone()));
        }
    }
    // A camera Broadcast's presenter is silenced in the call but still tapped there: their
    // voice is taken from the Broadcast only. A screen presenter stays heard in the call
    // (`Overlay::voiced_presenters`), so their Daily voice is kept.
    let presenters: HashSet<&str> = heard
        .iter()
        .filter_map(|h| broadcast_peer(h.peer_id.as_deref()?))
        .filter(|(kind, _)| *kind == "camera")
        .map(|(_, key)| key)
        .collect();
    let chunks: Vec<Value> = heard
        .iter()
        .filter_map(|h| {
            let (id, name, is_me) = match &h.peer_id {
                None => me.map(|t| (t.key.as_str(), t.name.as_str(), true))?,
                Some(peer) => match broadcast_key(peer) {
                    Some(key) => (
                        key,
                        names
                            .get(key)
                            .map(String::as_str)
                            .or_else(|| {
                                view.tiles
                                    .iter()
                                    .find(|t| t.key == key)
                                    .map(|t| t.name.as_str())
                            })
                            .unwrap_or("Someone"),
                        false,
                    ),
                    None => known
                        .get(peer)
                        .filter(|(k, _)| !presenters.contains(k.as_str()))
                        .map(|(k, n)| (k.as_str(), n.as_str(), false))?,
                },
            };
            let bytes: Vec<u8> = h.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            Some(json!({
                "id": id, "name": name, "me": is_me, "at": h.at_ms,
                "pcm": STANDARD.encode(bytes),
            }))
        })
        .collect();
    json!({
        "inCall": true,
        "me": me.map(person),
        "people": people.iter().map(|t| person(t)).collect::<Vec<_>>(),
        "zone": zone,
        "capturing": capturing,
        "error": error,
        "chunks": chunks,
    })
}

/// The census key of a Broadcast track's peer id (`crate::broadcast::peer_prefix` + key).
fn broadcast_key(peer: &str) -> Option<&str> {
    broadcast_peer(peer).map(|(_, key)| key)
}

/// `agora:<kind>:<generation>:<key>` as `(kind, key)`.
fn broadcast_peer(peer: &str) -> Option<(&str, &str)> {
    let rest = peer.strip_prefix(crate::broadcast::PEER_PREFIX)?;
    let (kind, rest) = rest.split_once(':')?;
    let (_, key) = rest.split_once(':')?;
    (!key.is_empty()).then_some((kind, key))
}

/// Kumo's own call, for the Relay it was started for.
pub struct LiveCall {
    backend: Weak<Backend>,
    owner: crate::bridge::RelayOwner,
}

impl LiveCall {
    fn backend(&self) -> anyhow::Result<std::sync::Arc<Backend>> {
        let backend = self
            .backend
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("Kumo is closing"))?;
        Ok(backend)
    }
}

impl MeetingCall for LiveCall {
    fn read(&self, capture: bool) -> anyhow::Result<Reading> {
        let backend = self.backend()?;
        // Another space or account: its Relay may be polling the taps already, so these are
        // left alone (they stop by themselves when nobody polls).
        self.owner.check(&backend)?;
        let view = backend.calls.view();
        let joined = view.phase == CallPhase::Joined;
        let heard = backend.calls.heard(capture && joined);
        let space = backend.space_snapshot_quiet();
        let names = heard
            .iter()
            .filter_map(|h| broadcast_key(h.peer_id.as_deref()?))
            .filter_map(|key| {
                let person = space.as_ref()?.people.get(key)?;
                Some((key.to_string(), person.name.clone()))
            })
            .collect();
        Ok(Reading {
            capturing: backend.calls.capturing(),
            error: backend.calls.meeting_error(),
            zone: space
                .as_ref()
                .map(crate::bridge::call_room_name)
                .unwrap_or_default(),
            view,
            heard,
            names,
        })
    }

    /// As the official app's page sends it.
    fn send_nearby(&self, text: &str) -> anyhow::Result<()> {
        let page = KumoPage::new(self.backend.clone(), self.owner.clone());
        for _ in 0..3 {
            let room = NearbyRoom::from_page(page.answer("window.__kumo.nearby()")?)?;
            let expression = format!(
                "window.__kumo.sendNearby({}, {})",
                Value::String(room.outgoing(text).to_frame()),
                Value::from(room.floor_id())
            );
            match page.answer(&expression)? {
                Value::Bool(true) => return Ok(()),
                Value::String(s) if s == "moved" => continue,
                _ => anyhow::bail!("Kumo is not connected to the office"),
            }
        }
        anyhow::bail!("the people nearby keep changing, try again")
    }
}

/// Kumo as the meetings service's page.
pub struct KumoMeetings {
    call: std::sync::Arc<dyn MeetingCall>,
    /// Who each Daily participant of the current call was.
    known: std::sync::Mutex<HashMap<String, (String, String)>>,
}

impl KumoMeetings {
    pub fn new(backend: Weak<Backend>, owner: crate::bridge::RelayOwner) -> Self {
        Self::with_call(std::sync::Arc::new(LiveCall { backend, owner }))
    }

    pub fn with_call(call: std::sync::Arc<dyn MeetingCall>) -> Self {
        Self {
            call,
            known: Default::default(),
        }
    }

    fn answer(&self, expression: &str) -> anyhow::Result<Value> {
        match ask(expression) {
            Some(Ask::Install) => Ok(Value::Bool(true)),
            Some(Ask::Tick { capture }) => {
                let reading = self.call.read(capture)?;
                let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
                Ok(tick(reading, &mut known))
            }
            None => anyhow::bail!(
                "Kumo does not answer this meetings call: {}",
                expression.chars().take(60).collect::<String>()
            ),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl MeetingPage for KumoMeetings {
    fn evaluate<'a>(&'a self, expression: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
        Box::pin(async move { self.answer(expression) })
    }

    fn announce<'a>(&'a self, text: &'a str) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move { self.call.send_nearby(text) })
    }
}

/// Better Kumo's meetings end to end against a fake call (`meetings_e2e.rs`). Unix only: its
/// fake transcriber is a shell script, which Windows cannot start.
#[cfg(all(test, feature = "calls", unix))]
#[path = "meetings_e2e.rs"]
mod e2e;

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::call::CallTile;
    use kumo_meetings::page::{PAGE_JS, parse_tick, read};

    fn tile(key: &str, peer: &str, local: bool, in_call: bool) -> CallTile {
        CallTile {
            key: key.into(),
            participant_id: Some(peer.into()),
            name: key.to_uppercase(),
            avatar: String::new(),
            presence: kumo_core::desktop::Presence::of(None, false),
            is_local: local,
            in_call,
            mic_on: true,
            has_camera: false,
            has_screen: false,
            speaking: false,
        }
    }

    fn reading(view: CallView, zone: &str, capturing: usize, heard: Vec<Heard>) -> Reading {
        Reading {
            view,
            zone: zone.into(),
            capturing,
            heard,
            error: None,
            names: HashMap::new(),
        }
    }

    fn joined() -> CallView {
        CallView {
            phase: CallPhase::Joined,
            mic_on: true,
            tiles: vec![
                tile("me", "p-me", true, true),
                tile("anna", "p-anna", false, true),
                tile("bob", "p-bob", false, false),
            ],
            ..CallView::idle()
        }
    }

    #[test]
    fn you_in_the_official_app_beside_kumo_are_not_someone_you_meet() {
        let view = CallView {
            phase: CallPhase::Joined,
            mic_on: true,
            tiles: vec![
                tile("me", "p-me", true, true),
                tile("me", "p-me-official", false, true),
            ],
            ..CallView::idle()
        };
        let t = parse_tick(tick(
            reading(view, "Office", 0, vec![]),
            &mut HashMap::new(),
        ))
        .unwrap();
        assert!(t.people.is_empty());
        assert!(t.earshot().is_empty());
    }

    #[test]
    fn the_service_reads_kumo_s_call_as_the_page_s() {
        let heard = vec![
            Heard {
                peer_id: Some("p-anna".into()),
                at_ms: 1_000,
                samples: vec![1, -1, i16::MIN],
            },
            Heard {
                peer_id: None,
                at_ms: 1_100,
                samples: vec![5],
            },
            Heard {
                peer_id: Some("p-stranger".into()),
                at_ms: 1_200,
                samples: vec![9],
            },
        ];
        let t = parse_tick(tick(
            reading(joined(), "Kitchen", 2, heard),
            &mut HashMap::new(),
        ))
        .unwrap();
        assert!(t.in_call);
        assert_eq!(t.me.as_ref().unwrap().id, "me");
        assert_eq!(
            t.earshot().into_iter().collect::<Vec<_>>(),
            ["anna"],
            "only the people in the call with you"
        );
        assert_eq!(t.zone, "Kitchen");
        assert_eq!(t.capturing, 2);
        assert_eq!(t.chunks.len(), 2, "nobody outside earshot");
        assert_eq!(t.chunks[0].speaker.id, "anna");
        assert_eq!(t.chunks[0].speaker.name, "ANNA");
        assert_eq!(t.chunks[0].samples, [1, -1, i16::MIN]);
        assert_eq!(t.chunks[0].at_ms, 1_000);
        assert!(t.chunks[1].speaker.me);
    }

    #[test]
    fn a_broadcast_presenter_is_heard_from_the_broadcast_only() {
        let words = |peer: &str, at_ms| Heard {
            peer_id: Some(peer.into()),
            at_ms,
            samples: vec![7; 4],
        };
        let mut r = reading(
            joined(),
            "",
            3,
            vec![
                words("agora:camera:4:anna", 0),
                // Silenced in the call, still tapped there.
                words("p-anna", 0),
                words("agora:screen:5:zoe", 10),
                // A screen presenter is not silenced in the call: their voice is kept.
                words("p-zoe", 20),
            ],
        );
        r.view.tiles.push(tile("zoe", "p-zoe", false, true));
        r.names.insert("zoe".into(), "Zoe".into());
        let t = parse_tick(tick(r, &mut HashMap::new())).unwrap();
        let speakers: Vec<(&str, &str)> = t
            .chunks
            .iter()
            .map(|c| (c.speaker.id.as_str(), c.speaker.name.as_str()))
            .collect();
        assert_eq!(speakers, [("anna", "ANNA"), ("zoe", "Zoe"), ("zoe", "ZOE")]);
        assert_eq!(broadcast_key("agora:camera:"), None);
        assert_eq!(broadcast_key("agora:camera:1:"), None);
        assert_eq!(broadcast_key("agora:camera:1:a:b"), Some("a:b"));
        assert_eq!(broadcast_key("p-anna"), None);
    }

    #[test]
    fn the_last_words_of_someone_who_left_keep_their_name() {
        let mut known = HashMap::new();
        let words = |at_ms| Heard {
            peer_id: Some("p-anna".into()),
            at_ms,
            samples: vec![3; 4],
        };
        parse_tick(tick(reading(joined(), "", 2, vec![words(0)]), &mut known)).unwrap();
        let mut left = joined();
        left.tiles.retain(|t| t.key != "anna");
        let t = parse_tick(tick(
            reading(left.clone(), "", 1, vec![words(100)]),
            &mut known,
        ))
        .unwrap();
        assert!(t.earshot().is_empty(), "no longer in earshot");
        assert_eq!(
            t.chunks.len(),
            1,
            "but what she said before leaving is kept"
        );
        assert_eq!(t.chunks[0].speaker.name, "ANNA");
        // A new call has new participants.
        tick(reading(CallView::idle(), "", 0, Vec::new()), &mut known);
        let t = parse_tick(tick(reading(left, "", 1, vec![words(200)]), &mut known)).unwrap();
        assert!(t.chunks.is_empty());
    }

    #[test]
    fn a_capture_problem_reaches_the_service_in_or_out_of_a_call() {
        for view in [joined(), CallView::idle()] {
            let mut r = reading(view, "", 0, Vec::new());
            r.error = Some("cannot hear your microphone: busy".into());
            let t = parse_tick(tick(r, &mut HashMap::new())).unwrap();
            assert_eq!(
                t.error.as_deref(),
                Some("cannot hear your microphone: busy")
            );
        }
    }

    #[test]
    fn out_of_a_call_nobody_is_heard() {
        let t = parse_tick(tick(
            reading(CallView::idle(), "Kitchen", 2, Vec::new()),
            &mut HashMap::new(),
        ))
        .unwrap();
        assert!(!t.in_call && t.me.is_none() && t.earshot().is_empty());
        let t = parse_tick(tick(
            reading(joined(), "", 0, Vec::new()),
            &mut HashMap::new(),
        ))
        .unwrap();
        assert_eq!(t.capturing, 0);
    }

    #[test]
    fn answers_the_meetings_script_calls() {
        assert_eq!(ask(PAGE_JS), Some(Ask::Install));
        let v = kumo_relay::MEETING_PAGE_VERSION;
        let tick = |c: bool| {
            format!(
                "window.__kumoMeet && window.__kumoMeet.v === {v} ? window.__kumoMeet.tick({c}) : null"
            )
        };
        assert_eq!(ask(&tick(true)), Some(Ask::Tick { capture: true }));
        assert_eq!(ask(&tick(false)), Some(Ask::Tick { capture: false }));
        assert_eq!(ask("window.__kumo.state()"), None);
    }

    /// The service's own reader against these answers: no reinstall loop, one evaluation a tick.
    struct Fake(std::sync::Mutex<usize>);

    impl MeetingPage for Fake {
        fn evaluate<'a>(&'a self, e: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
            *self.0.lock().unwrap() += 1;
            let value = match ask(e) {
                Some(Ask::Install) => Value::Bool(true),
                Some(Ask::Tick { capture }) => tick(
                    reading(joined(), "Kitchen", usize::from(capture), Vec::new()),
                    &mut HashMap::new(),
                ),
                None => Value::Null,
            };
            Box::pin(async move { Ok(value) })
        }

        fn announce<'a>(&'a self, _: &'a str) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn the_meetings_reader_takes_the_answers() {
        let page = Fake(std::sync::Mutex::new(0));
        let t = read(&page, true).await.unwrap();
        assert!(t.in_call);
        assert_eq!(*page.0.lock().unwrap(), 1);
    }
}
