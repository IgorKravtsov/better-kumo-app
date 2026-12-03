//! A whole call against a mock Daily (room lookup over HTTP, signalling + SFU over a local
//! WebSocket) with a scripted media engine: join, publish the microphone, subscribe to a
//! participant in earshot, mute, unsubscribe, leave.

mod common;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{FakePc, data};
use daily_sfu::call::{CallEvent, CameraVideo, DailyCall, JoinOptions};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use webrtc_engine::{Error as TransportError, IceConfig, LocalSource, MediaEngine};

#[derive(Default)]
struct FakeEngine {
    log: Arc<Mutex<Vec<String>>>,
    echo_answers: bool,
}

impl MediaEngine for FakeEngine {
    type Pc = FakePc;

    async fn capability_offers(&self) -> Result<(String, String), TransportError> {
        let native = data("mediasoup-inputs.json")["nativeOffer"]
            .as_str()
            .unwrap()
            .to_string();
        Ok((native.replace("a=sendonly", "a=recvonly"), native))
    }
    fn create_peer_connection(&self, _: &IceConfig) -> Result<FakePc, TransportError> {
        let input = data("mediasoup-inputs.json");
        let pc = FakePc::default();
        {
            let mut s = pc.0.lock().unwrap();
            s.offers
                .push_back(input["sendOfferAudio"].as_str().unwrap().to_string());
            s.answers
                .push_back(input["recvAnswers"][0].as_str().unwrap().to_string());
            s.loss_per_read = Some(0);
            s.log = Some(self.log.clone());
            s.echo_answers = self.echo_answers;
        }
        Ok(pc)
    }
    fn open_source(&self, source: LocalSource) -> Result<(), TransportError> {
        self.log.lock().unwrap().push(format!("open {source:?}"));
        Ok(())
    }
    fn track_id(&self, _: &()) -> String {
        "track-mic".into()
    }
    fn set_source_enabled(&self, track_id: &str, enabled: bool) {
        self.log
            .lock()
            .unwrap()
            .push(format!("enabled {track_id} {enabled}"));
    }
    fn close_source(&self, track_id: &str) {
        self.log.lock().unwrap().push(format!("close {track_id}"));
    }
    fn remote_track_added(&self, peer_id: &str, media_tag: &str, track: String) {
        self.log
            .lock()
            .unwrap()
            .push(format!("added {peer_id} {media_tag} {track}"));
    }
    fn remote_track_removed(&self, peer_id: &str, media_tag: &str) {
        self.log
            .lock()
            .unwrap()
            .push(format!("removed {peer_id} {media_tag}"));
    }
}

async fn serve_lookup(listener: TcpListener, wss: String) {
    let (mut sock, _) = listener.accept().await.unwrap();
    let mut buf = vec![0u8; 8192];
    let _ = sock.read(&mut buf).await.unwrap();
    let body = json!({
        "roomName": "Room1", "needToRequest": false, "accessLevel": "full", "sigAuthz": "authz-1",
        "worker": {"workerId": "w-1", "wssUri": wss},
        "joinProps": {"u": "Ada", "ud": "entity-1"},
        "iceConfig": {"iceServers": []}
    })
    .to_string();
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    sock.write_all(resp.as_bytes()).await.unwrap();
}

async fn send(ws: &mut WebSocketStream<TcpStream>, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

/// How the mock Daily behaves.
#[derive(Default)]
struct Script {
    /// Requests (by `msgStr`) answered with an error this many times first.
    fail: HashMap<&'static str, usize>,
    /// The `sig-ack` presences of each connection (the last one repeats).
    acks: Vec<Value>,
    /// From this connection on, `join-for-sig` gets no answer.
    hang_from: Option<usize>,
    /// The socket is dropped, unanswered, on the n-th (from 1) request of this name.
    drop_at: Option<(&'static str, usize)>,
    /// Requests of these names are never answered.
    hang: Vec<&'static str>,
    /// Both peers publish a camera too.
    cameras: bool,
}

fn two_peers() -> Value {
    json!([{"id": "p1", "name": "Bo", "user_id": "entity-2", "audioState": ""},
           {"id": "p2", "name": "Cy", "user_id": "entity-3"}])
}

/// The mock SFU: answers requests and reports every frame it got on `seen`.
async fn serve_daily(listener: TcpListener, seen: mpsc::UnboundedSender<Value>) {
    let (_drop, drops) = mpsc::unbounded_channel();
    serve_scripted(listener, Script::default(), seen, drops).await;
}

/// [`serve_daily`] following `script`; a message on `drops` drops the socket, and the client's
/// next connection is served the same way.
async fn serve_scripted(
    listener: TcpListener,
    mut script: Script,
    seen: mpsc::UnboundedSender<Value>,
    mut drops: mpsc::UnboundedReceiver<()>,
) {
    let input = data("mediasoup-inputs.json");
    let mut received: HashMap<String, usize> = HashMap::new();
    for connection in 0.. {
        let (sock, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
        loop {
            let msg = tokio::select! {
                msg = ws.next() => msg,
                Some(()) = drops.recv() => break,
            };
            let Some(Ok(msg)) = msg else { break };
            let Message::Text(text) = msg else { continue };
            let v: Value = serde_json::from_str(&text).unwrap();
            let msg_str = v["msgStr"].as_str().unwrap().to_string();
            let ts = v["msgData"]["_sendTs"].clone();
            let answer = |data: Value| {
                let mut data = data;
                data["_kTs"] = ts.clone();
                json!({"tag": "soup", "msgData": data})
            };
            let count = received.entry(msg_str.clone()).or_default();
            *count += 1;
            if script
                .drop_at
                .is_some_and(|(m, n)| m == msg_str && n == *count)
            {
                let _ = seen.send(v);
                break;
            }
            if script.hang.contains(&msg_str.as_str()) {
                let _ = seen.send(v);
                continue;
            }
            let failing = script.fail.get_mut(msg_str.as_str()).filter(|n| **n > 0);
            if let Some(n) = failing {
                *n -= 1;
                send(
                    &mut ws,
                    answer(json!({"error": {"message": "scripted failure"}})),
                )
                .await;
                let _ = seen.send(v);
                continue;
            }
            match msg_str.as_str() {
                // Any frame keeps the socket fresh.
                "sig-ack" => send(&mut ws, json!({"msgStr": "pong"})).await,
                "join-for-sig" if script.hang_from.is_some_and(|h| connection >= h) => {}
                "join-for-sig" => {
                    let presences = script
                        .acks
                        .get(connection)
                        .or(script.acks.last())
                        .cloned()
                        .unwrap_or_else(two_peers);
                    send(
                        &mut ws,
                        json!({"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": "m1"},
                        "presences": presences}),
                    )
                    .await;
                }
                "join-as-new-peer" => {
                    send(
                        &mut ws,
                        answer(json!({"routerRtpCapabilities": input["routerRtpCapabilities"]})),
                    )
                    .await;
                    let tracks = if script.cameras {
                        json!([
                            ["p1", "cam-audio"],
                            ["p1", "cam-video"],
                            ["p2", "cam-audio"],
                            ["p2", "cam-video"]
                        ])
                    } else {
                        json!([["p1", "cam-audio"], ["p2", "cam-audio"]])
                    };
                    send(
                        &mut ws,
                        json!({"tag": "soup", "msgData": {"tracks": tracks}}),
                    )
                    .await;
                }
                "create-transport" => {
                    let mut options = input["transport"].clone();
                    options["id"] =
                        json!(format!("t-{}", v["msgData"]["direction"].as_str().unwrap()));
                    send(&mut ws, answer(json!({"transportOptions": options}))).await;
                }
                "connect-transport" | "resume-consumer" => send(&mut ws, answer(json!({}))).await,
                "send-track" => {
                    send(&mut ws, answer(json!({"producerInfo": {"id": "prod-1"}}))).await
                }
                "start-cloud-recording" => {
                    let d = &v["msgData"];
                    send(&mut ws, answer(json!({}))).await;
                    send(
                        &mut ws,
                        json!({"tag": "soup", "msgData": {"action": "start-cloud-recording",
                        "recordingId": "rec-1", "instanceId": d["instanceId"], "startedBy": v["from"],
                        "layout": d["layout"]}}),
                    )
                    .await;
                }
                "stop-cloud-recording" => {
                    send(&mut ws, answer(json!({}))).await;
                    send(
                        &mut ws,
                        json!({"tag": "soup", "msgData": {"action": "stop-cloud-recording",
                        "instanceId": v["msgData"]["instanceId"]}}),
                    )
                    .await;
                }
                "recv-track" if v["msgData"]["mediaTag"] == "cam-video" => {
                    let mut c = input["consumerVideo"].clone();
                    c["id"] = json!(format!(
                        "cons-{}-video",
                        v["msgData"]["mediaPeerId"].as_str().unwrap()
                    ));
                    send(&mut ws, answer(json!({"consumerParameters": c}))).await;
                }
                "recv-track" => {
                    let mut c = input["consumerAudio"].clone();
                    c["id"] = json!("cons-p1");
                    send(&mut ws, answer(json!({"consumerParameters": c}))).await;
                }
                _ => {}
            }
            let done = v["msgStr"] == "sig-presence" && v["msgData"] == "sig-disconnect";
            let _ = seen.send(v);
            if done {
                return;
            }
        }
    }
}

/// Waits up to 10 s for a frame (keep-alives keep coming, so the whole wait is bounded).
async fn expect_msg(seen: &mut mpsc::UnboundedReceiver<Value>, msg_str: &str) -> Value {
    let wait = async {
        loop {
            let v = seen.recv().await.expect("frame");
            if v["msgStr"] == msg_str {
                return v;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect(msg_str)
}

async fn expect_event(
    events: &mut mpsc::UnboundedReceiver<CallEvent>,
    f: impl Fn(&CallEvent) -> bool,
) -> CallEvent {
    let wait = async {
        loop {
            let e = events.recv().await.expect("event");
            if f(&e) {
                return e;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("event")
}

#[tokio::test]
async fn joins_publishes_subscribes_by_earshot_and_leaves() {
    let lookup = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lookup_base = format!("http://{}", lookup.local_addr().unwrap());
    let daily = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wss = format!("ws://{}/w-1", daily.local_addr().unwrap());
    tokio::spawn(serve_lookup(lookup, wss));
    let (seen_tx, mut seen) = mpsc::unbounded_channel();
    let server = tokio::spawn(serve_daily(daily, seen_tx));

    let engine = Arc::new(FakeEngine::default());
    let options = JoinOptions {
        url: "https://acme.daily.co/Room1".into(),
        token: "token".into(),
        mic: true,
        camera: false,
        lookup_base: Some(lookup_base),
        camera_encodings: None,
        stats_every: Duration::from_secs(2),
    };
    let (call, mut events) = DailyCall::join(options, Some(engine.clone()), reqwest::Client::new())
        .await
        .unwrap();

    let join = expect_msg(&mut seen, "join-for-sig").await;
    assert_eq!(join["mtgStr"], "acme/Room1");
    assert_eq!(join["msgData"]["presence"]["user_id"], "entity-1");
    assert_eq!(join["msgData"]["presence"]["audioState"], "");
    expect_event(&mut events, |e| matches!(e, CallEvent::Joined { .. })).await;
    assert_eq!(
        expect_msg(&mut seen, "join-as-new-peer").await["msgData"]["sigAuthz"],
        "authz-1"
    );

    // The microphone is published on a send transport.
    assert_eq!(
        expect_msg(&mut seen, "create-transport").await["msgData"]["direction"],
        "send"
    );
    let connect = expect_msg(&mut seen, "connect-transport").await;
    assert_eq!(connect["msgData"]["transportId"], "t-send");
    assert_eq!(connect["msgData"]["dtlsParameters"]["role"], "client");
    let produced = expect_msg(&mut seen, "send-track").await;
    assert_eq!(produced["msgData"]["kind"], "audio");
    assert_eq!(produced["msgData"]["appData"]["mediaTag"], "cam-audio");
    assert_eq!(produced["msgData"]["appData"]["user_id"], "entity-1");
    assert_eq!(
        produced["msgData"]["rtpParameters"]["codecs"][0]["mimeType"],
        "audio/opus"
    );
    assert_eq!(
        produced["msgData"]["rtpParameters"]["codecs"][0]["parameters"]["useinbandfec"],
        1
    );
    assert_eq!(
        expect_msg(&mut seen, "create-transport").await["msgData"]["direction"],
        "recv"
    );

    let e = expect_event(
        &mut events,
        |e| matches!(e, CallEvent::Participants(p) if p.len() == 3 && p[1].has_track("cam-audio")),
    )
    .await;
    let CallEvent::Participants(ps) = e else {
        unreachable!()
    };
    assert!(ps[0].is_local && ps[0].audio_on);
    assert_eq!(ps[1].user_id.as_deref(), Some("entity-2"));

    // Only p1 is in earshot: one consumer, for p1.
    call.subscribe(vec!["p1".into()]);
    let recv = expect_msg(&mut seen, "recv-track").await;
    assert_eq!(recv["msgData"]["mediaPeerId"], "p1");
    assert_eq!(recv["msgData"]["mediaTag"], "cam-audio");
    assert_eq!(
        recv["msgData"]["rtpCapabilities"]["codecs"][0]["mimeType"],
        "audio/opus"
    );
    assert_eq!(
        expect_msg(&mut seen, "connect-transport").await["msgData"]["transportId"],
        "t-recv"
    );
    assert_eq!(
        expect_msg(&mut seen, "resume-consumer").await["msgData"]["consumerId"],
        "cons-p1"
    );

    // Two seconds in, the transports' stats are read.
    expect_event(
        &mut events,
        |e| matches!(e, CallEvent::Stats { counts, transports: 0 } if counts.received > 0),
    )
    .await;

    // Mute: the producer is paused, not closed.
    call.set_inputs(false, false);
    assert_eq!(
        expect_msg(&mut seen, "sig-presence").await["msgData"].get("audioState"),
        None
    );
    assert_eq!(
        expect_msg(&mut seen, "pause-producer").await["msgData"]["producerId"],
        "prod-1"
    );

    // A cloud recording of you and the people you hear.
    call.start_recording(
        "inst-1".into(),
        Box::new(|ids: &[String]| {
            json!({"width": 1920, "instanceId": "inst-1",
                "layout": {"participants": {"video": ids}}})
        }),
    );
    let start = expect_msg(&mut seen, "start-cloud-recording").await;
    assert_eq!(start["msgData"]["instanceId"], "inst-1");
    assert_eq!(start["msgData"]["joinToken"], "token");
    assert_eq!(start["msgData"]["width"], 1920);
    assert_eq!(
        start["msgData"]["layout"]["participants"]["video"],
        json!([call.local_id(), "p1"])
    );
    let local = call.local_id().to_string();
    expect_event(&mut events, |e| {
        matches!(e, CallEvent::Recording(daily_sfu::recording::RecordingEvent::Started { recording_id, instance_id, recorded, .. })
            if recording_id == "rec-1" && instance_id == "inst-1" && recorded.len() == 2 && recorded[0] == local)
    })
    .await;
    call.stop_recording("inst-1".into());
    assert_eq!(
        expect_msg(&mut seen, "stop-cloud-recording").await["msgData"]["instanceId"],
        "inst-1"
    );
    expect_event(&mut events, |e| {
        matches!(e, CallEvent::Recording(daily_sfu::recording::RecordingEvent::Stopped { instance_id }) if instance_id == "inst-1")
    })
    .await;

    // p1 leaves earshot.
    call.subscribe(vec![]);
    assert_eq!(
        expect_msg(&mut seen, "close-consumer").await["msgData"]["consumerId"],
        "cons-p1"
    );

    call.leave();
    expect_msg(&mut seen, "close-connection").await;
    expect_event(&mut events, |e| {
        matches!(e, CallEvent::Left { reason: None })
    })
    .await;
    server.await.unwrap();
    let log = engine.log.lock().unwrap().clone();
    assert_eq!(
        log,
        [
            "open Microphone",
            "added p1 cam-audio track-0",
            "enabled track-mic false",
            "removed p1 cam-audio",
            "close track-mic",
        ]
    );
}

struct Harness {
    call: DailyCall,
    events: mpsc::UnboundedReceiver<CallEvent>,
    seen: mpsc::UnboundedReceiver<Value>,
    drops: mpsc::UnboundedSender<()>,
    engine: Arc<FakeEngine>,
}

async fn start(script: Script) -> Harness {
    let lookup = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lookup_base = format!("http://{}", lookup.local_addr().unwrap());
    let daily = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wss = format!("ws://{}/w-1", daily.local_addr().unwrap());
    tokio::spawn(serve_lookup(lookup, wss));
    let (seen_tx, seen) = mpsc::unbounded_channel();
    let (drops, drops_rx) = mpsc::unbounded_channel();
    let echo_answers = script.cameras;
    tokio::spawn(serve_scripted(daily, script, seen_tx, drops_rx));
    let engine = Arc::new(FakeEngine {
        echo_answers,
        ..Default::default()
    });
    let options = JoinOptions {
        url: "https://acme.daily.co/Room1".into(),
        token: "token".into(),
        mic: true,
        camera: false,
        lookup_base: Some(lookup_base),
        camera_encodings: None,
        stats_every: Duration::from_secs(2),
    };
    let (call, events) = DailyCall::join(options, Some(engine.clone()), reqwest::Client::new())
        .await
        .unwrap();
    Harness {
        call,
        events,
        seen,
        drops,
        engine,
    }
}

fn logged(engine: &FakeEngine) -> Vec<String> {
    engine.log.lock().unwrap().clone()
}

#[tokio::test]
async fn a_failed_sfu_join_starts_clean_and_is_retried() {
    let mut h = start(Script {
        fail: HashMap::from([("create-transport", 2)]),
        ..Default::default()
    })
    .await;
    // Neither transport can be made: the SFU state is dropped and the whole join tried
    // again two seconds later.
    expect_msg(&mut h.seen, "join-as-new-peer").await;
    expect_event(
        &mut h.events,
        |e| matches!(e, CallEvent::Error(m) if m.starts_with("joining the SFU")),
    )
    .await;
    let failed = tokio::time::Instant::now();
    expect_msg(&mut h.seen, "join-as-new-peer").await;
    assert!(failed.elapsed() >= Duration::from_millis(1500));
    assert!(
        !h.events
            .try_recv()
            .is_ok_and(|e| matches!(e, CallEvent::Reconnecting))
    );

    expect_msg(&mut h.seen, "send-track").await;
    expect_msg(&mut h.seen, "create-transport").await;
    // Once in, it receives as usual.
    h.call.subscribe(vec!["p1".into()]);
    expect_msg(&mut h.seen, "resume-consumer").await;
    h.call.leave();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
}

#[tokio::test]
async fn an_sfu_that_never_takes_us_ends_the_call() {
    let mut h = start(Script {
        fail: HashMap::from([("join-as-new-peer", 4)]),
        ..Default::default()
    })
    .await;
    let started = tokio::time::Instant::now();
    for _ in 0..4 {
        expect_msg(&mut h.seen, "join-as-new-peer").await;
    }
    let left = tokio::time::timeout(Duration::from_secs(5), async {
        expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await
    })
    .await
    .unwrap();
    assert!(matches!(left, CallEvent::Left { reason: Some(r) } if r.contains("SFU")));
    // 2 + 4 + 8 s apart.
    assert!(started.elapsed() >= Duration::from_secs(13));
    expect_msg(&mut h.seen, "close-connection").await;
}

#[tokio::test]
async fn a_rejoin_drops_who_left_meanwhile() {
    let mut h = start(Script {
        acks: vec![
            two_peers(),
            json!([{"id": "p1", "name": "Bo", "user_id": "entity-2", "audioState": ""}]),
        ],
        ..Default::default()
    })
    .await;
    expect_event(
        &mut h.events,
        |e| matches!(e, CallEvent::Participants(p) if p.len() == 3),
    )
    .await;
    expect_msg(&mut h.seen, "create-transport").await;
    h.drops.send(()).unwrap();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Reconnected)).await;
    let CallEvent::Participants(ps) =
        expect_event(&mut h.events, |e| matches!(e, CallEvent::Participants(_))).await
    else {
        unreachable!()
    };
    let ids: Vec<_> = ps.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids[1..], ["p1"]);
    h.call.leave();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
}

#[tokio::test]
async fn leaving_while_reconnecting_does_not_rejoin_first() {
    let mut h = start(Script {
        hang_from: Some(1),
        ..Default::default()
    })
    .await;
    expect_msg(&mut h.seen, "create-transport").await;
    h.drops.send(()).unwrap();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Reconnecting)).await;
    h.call.leave();
    let left = tokio::time::timeout(Duration::from_secs(2), async {
        expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await
    })
    .await
    .expect("left without waiting for the rejoin");
    assert_eq!(left, CallEvent::Left { reason: None });
}

#[tokio::test]
async fn a_refused_track_is_taken_out_and_a_failed_resume_retried() {
    let mut h = start(Script {
        fail: HashMap::from([("send-track", 1), ("resume-consumer", 1)]),
        ..Default::default()
    })
    .await;
    // send-track refused: the sender comes out again and the track is closed.
    expect_msg(&mut h.seen, "send-track").await;
    expect_event(
        &mut h.events,
        |e| matches!(e, CallEvent::Error(m) if m.starts_with("sending cam-audio")),
    )
    .await;
    let log = logged(&h.engine);
    assert_eq!(
        log,
        ["open Microphone", "remove sender 0", "close track-mic"]
    );

    // resume-consumer fails: the consumer is closed, and tried again after a pause.
    h.call.subscribe(vec!["p1".into()]);
    expect_msg(&mut h.seen, "resume-consumer").await;
    assert_eq!(
        expect_msg(&mut h.seen, "close-consumer").await["msgData"]["consumerId"],
        "cons-p1"
    );
    // Track news in between does not retry it early.
    let retried = tokio::time::Instant::now();
    expect_msg(&mut h.seen, "recv-track").await;
    assert!(retried.elapsed() >= Duration::from_millis(1500));
    expect_msg(&mut h.seen, "resume-consumer").await;
    h.call.leave();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
    assert!(logged(&h.engine).contains(&"added p1 cam-audio track-0".to_string()));
}

#[tokio::test]
async fn a_send_transport_broken_mid_produce_is_replaced() {
    let mut h = start(Script {
        fail: HashMap::from([("connect-transport", 1)]),
        ..Default::default()
    })
    .await;
    // connect-transport fails after the sender was added: that transport is dropped and the
    // microphone sent on a new one.
    let first = expect_msg(&mut h.seen, "create-transport").await;
    assert_eq!(first["msgData"]["direction"], "send");
    expect_msg(&mut h.seen, "connect-transport").await;
    expect_event(
        &mut h.events,
        |e| matches!(e, CallEvent::Error(m) if m.starts_with("sending cam-audio")),
    )
    .await;
    let second = expect_msg(&mut h.seen, "create-transport").await;
    assert_eq!(second["msgData"]["direction"], "send");
    let sent = expect_msg(&mut h.seen, "send-track").await;
    assert_eq!(sent["msgData"]["transportId"], "t-send");
    assert_eq!(
        logged(&h.engine),
        ["open Microphone", "close track-mic", "open Microphone"]
    );
    h.call.leave();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
}

#[tokio::test]
async fn a_socket_lost_during_the_last_sfu_join_reconnects() {
    let mut h = start(Script {
        fail: HashMap::from([("join-as-new-peer", 3)]),
        drop_at: Some(("join-as-new-peer", 4)),
        ..Default::default()
    })
    .await;
    // Three refusals, then the socket goes during the last attempt: that does not end the
    // call; the rejoin joins the SFU.
    for _ in 0..4 {
        expect_msg(&mut h.seen, "join-as-new-peer").await;
    }
    let reconnected = tokio::time::timeout(Duration::from_secs(10), async {
        expect_event(&mut h.events, |e| {
            matches!(e, CallEvent::Reconnected | CallEvent::Left { .. })
        })
        .await
    })
    .await
    .unwrap();
    assert_eq!(reconnected, CallEvent::Reconnected);
    expect_msg(&mut h.seen, "join-as-new-peer").await;
    expect_msg(&mut h.seen, "send-track").await;
    h.call.leave();
    let left = expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
    assert_eq!(left, CallEvent::Left { reason: None });
}

#[tokio::test]
async fn a_leave_does_not_wait_behind_every_pending_consumer() {
    let mut h = start(Script {
        hang: vec!["recv-track"],
        ..Default::default()
    })
    .await;
    expect_msg(&mut h.seen, "send-track").await;
    expect_msg(&mut h.seen, "create-transport").await;
    // Two consumers to make, and the SFU never answers: the leave comes after the first.
    h.call.subscribe(vec!["p1".into(), "p2".into()]);
    expect_msg(&mut h.seen, "recv-track").await;
    h.call.leave();
    let mut recv_tracks = 1;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let v = h.seen.recv().await.expect("frame");
            match v["msgStr"].as_str() {
                Some("recv-track") => recv_tracks += 1,
                Some("close-connection") => break,
                _ => {}
            }
        }
    })
    .await
    .expect("left");
    assert_eq!(recv_tracks, 1);
    expect_event(&mut h.events, |e| {
        matches!(e, CallEvent::Left { reason: None })
    })
    .await;
}

/// The `recv-track` requests seen until `n` have come, then for half a second more.
async fn recv_tracks(seen: &mut mpsc::UnboundedReceiver<Value>, n: usize) -> Vec<Value> {
    let mut out = Vec::new();
    while out.len() < n {
        out.push(expect_msg(seen, "recv-track").await);
    }
    let quiet = tokio::time::Instant::now() + Duration::from_millis(500);
    while let Ok(Some(v)) = tokio::time::timeout_at(quiet, seen.recv()).await {
        if v["msgStr"] == "recv-track" {
            out.push(v);
        }
    }
    out
}

fn asked(frames: &[Value]) -> Vec<(String, String, Value)> {
    let mut out: Vec<_> = frames
        .iter()
        .map(|v| {
            let d = &v["msgData"];
            (
                d["mediaPeerId"].as_str().unwrap().to_string(),
                d["mediaTag"].as_str().unwrap().to_string(),
                d["spatialLayer"].clone(),
            )
        })
        .collect();
    out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    out
}

#[tokio::test]
async fn only_the_wanted_cameras_are_received_at_the_wanted_layer() {
    let mut h = start(Script {
        cameras: true,
        ..Default::default()
    })
    .await;
    expect_msg(&mut h.seen, "send-track").await;
    // p2 is out of earshot: its camera comes all the same, its voice does not.
    h.call.camera_video(CameraVideo {
        from: Some(BTreeSet::from(["p2".to_string()])),
        spatial_layer: Some(0),
        ..Default::default()
    });
    h.call.subscribe(vec!["p1".into()]);
    assert_eq!(
        asked(&recv_tracks(&mut h.seen, 2).await),
        [
            ("p1".into(), "cam-audio".into(), Value::Null),
            ("p2".into(), "cam-video".into(), json!(0)),
        ]
    );
    h.call.subscribe(vec!["p1".into(), "p2".into()]);
    assert_eq!(
        asked(&recv_tracks(&mut h.seen, 1).await),
        [("p2".into(), "cam-audio".into(), Value::Null)]
    );

    // Everyone's camera, sharper: the one received switches layers, the other comes at it.
    h.call.camera_video(CameraVideo {
        from: None,
        spatial_layer: Some(2),
        ..Default::default()
    });
    let layers = expect_msg(&mut h.seen, "set-consumer-layers").await;
    assert_eq!(layers["msgData"]["consumerId"], "cons-p2-video");
    assert_eq!(layers["msgData"]["spatialLayer"], 2);
    assert_eq!(
        asked(&recv_tracks(&mut h.seen, 1).await),
        [("p1".into(), "cam-video".into(), json!(2))]
    );

    // No camera wanted: both close, the microphones stay.
    h.call.camera_video(CameraVideo {
        from: Some(BTreeSet::new()),
        spatial_layer: Some(0),
        ..Default::default()
    });
    let mut closed = vec![
        expect_msg(&mut h.seen, "close-consumer").await["msgData"]["consumerId"].clone(),
        expect_msg(&mut h.seen, "close-consumer").await["msgData"]["consumerId"].clone(),
    ];
    closed.sort_by_key(|v| v.to_string());
    assert_eq!(closed, [json!("cons-p1-video"), json!("cons-p2-video")]);
    h.call.leave();
    expect_event(&mut h.events, |e| matches!(e, CallEvent::Left { .. })).await;
}
