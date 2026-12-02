//! A whole audience session against a fake Agora: the access points over local HTTP and a
//! gateway over a local WebSocket, with a scripted media engine. Join, a presenter publishes
//! (subscribe), mutes, unpublishes (unsubscribe), the gateway drops the socket (join again),
//! leave. Nothing here reaches Agora.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use kumo_agora::client::{AudienceEvent, AudienceOptions, Gateways};
use kumo_agora::{Audience, Kind};
use kumo_daily::call::{LocalSource, MediaEngine};
use kumo_daily::room::IceConfig;
use kumo_daily::rtp::{Direction, MediaKind, RtpEncodingParameters};
use kumo_daily::transport::{PeerConnection, Result as TResult, SdpType, TransportError};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const OFFER: &str = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0 1\r\n\
m=video 9 UDP/TLS/RTP/SAVPF 96\r\nc=IN IP4 0.0.0.0\r\na=ice-ufrag:localufrag\r\na=ice-pwd:localpwd\r\n\
a=fingerprint:sha-256 01:02:03\r\na=setup:actpass\r\na=mid:0\r\na=recvonly\r\na=rtpmap:96 VP8/90000\r\n\
m=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=ice-ufrag:localufrag\r\na=ice-pwd:localpwd\r\n\
a=fingerprint:sha-256 01:02:03\r\na=setup:actpass\r\na=mid:1\r\na=recvonly\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=1\r\n";

#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn push(&self, s: String) {
        self.0.lock().unwrap().push(s);
    }
    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

struct FakePc {
    log: Arc<Log>,
    remote: Arc<Mutex<Vec<(SdpType, String)>>>,
    refuse_offers: bool,
    failed: Arc<AtomicBool>,
}

impl PeerConnection for FakePc {
    type Track = ();
    type RemoteTrack = String;
    fn add_send_transceiver(
        &self,
        _: &(),
        _: &str,
        _: Option<&[RtpEncodingParameters]>,
    ) -> TResult<usize> {
        Err(TransportError::Unsupported)
    }
    fn add_recv_transceiver(&self, kind: MediaKind) -> TResult<()> {
        self.log.push(format!("recv transceiver {kind:?}"));
        Ok(())
    }
    async fn create_offer(&self) -> TResult<String> {
        Ok(OFFER.into())
    }
    async fn create_answer(&self) -> TResult<String> {
        // Our answer mirrors the gateway's offer's mids.
        let remote = self.remote.lock().unwrap().last().cloned().unwrap().1;
        Ok(remote.replace("a=sendonly", "a=recvonly"))
    }
    async fn set_local_description(&self, kind: SdpType, sdp: String) -> TResult<()> {
        self.log.push(format!("local {kind:?}"));
        if kind == SdpType::Offer {
            assert!(sdp.contains("a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1"));
        }
        Ok(())
    }
    async fn set_remote_description(&self, kind: SdpType, sdp: String) -> TResult<()> {
        self.log.push(format!("remote {kind:?}"));
        if self.refuse_offers && kind == SdpType::Offer {
            return Err(TransportError::Engine("refused".into()));
        }
        self.remote.lock().unwrap().push((kind, sdp));
        Ok(())
    }
    fn local_description(&self) -> Option<String> {
        None
    }
    fn transceiver_mid(&self, _: usize) -> Option<String> {
        None
    }
    fn remote_track(&self, mid: &str) -> Option<String> {
        Some(format!("track-{mid}"))
    }
    fn set_direction(&self, _: &str, _: Direction) -> TResult<()> {
        Ok(())
    }
    fn remove_sender(&self, _: &str) -> TResult<()> {
        Ok(())
    }
    fn stop_transceiver(&self, _: &str) -> TResult<()> {
        Ok(())
    }
    fn close(&self) {
        self.log.push("close".into());
    }
    fn failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct FakeEngine {
    log: Arc<Log>,
    remote: Arc<Mutex<Vec<(SdpType, String)>>>,
    refuse_offers: bool,
    /// What every PeerConnection's `failed()` says.
    failed: Arc<AtomicBool>,
}

impl MediaEngine for FakeEngine {
    type Pc = FakePc;
    async fn capability_offers(&self) -> Result<(String, String), TransportError> {
        Ok((OFFER.into(), OFFER.replace("a=recvonly", "a=sendonly")))
    }
    fn create_peer_connection(&self, ice: &IceConfig) -> Result<FakePc, TransportError> {
        assert!(ice.ice_servers.is_empty());
        self.log.push("pc".into());
        Ok(FakePc {
            log: self.log.clone(),
            remote: self.remote.clone(),
            refuse_offers: self.refuse_offers,
            failed: self.failed.clone(),
        })
    }
    fn open_source(&self, _: LocalSource) -> Result<(), TransportError> {
        Err(TransportError::Unsupported)
    }
    fn track_id(&self, _: &()) -> String {
        String::new()
    }
    fn set_source_enabled(&self, _: &str, _: bool) {}
    fn close_source(&self, _: &str) {}
    fn remote_track_added(&self, peer_id: &str, media_tag: &str, track: String) {
        self.log
            .push(format!("added {peer_id} {media_tag} {track}"));
    }
    fn remote_track_removed(&self, peer_id: &str, media_tag: &str) {
        self.log.push(format!("removed {peer_id} {media_tag}"));
    }
}

/// The access points: one HTTP request per connection, answered by path.
async fn access_points(gateway_port: u16, requests: Arc<Log>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let requests = requests.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = sock.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(head_end) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let len = text[..head_end]
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() < head_end + 4 + len {
                        continue;
                    }
                    let head = &text[..head_end];
                    let body = &text[head_end + 4..];
                    let path = head.split_whitespace().nth(1).unwrap().to_string();
                    let answer = if path.contains("action=stringuid") {
                        assert!(head.to_lowercase().contains("x-packet-uri: 72"));
                        let v: Value = serde_json::from_str(body).unwrap();
                        requests.push(format!("stringuid {}", v["string_uid"]));
                        json!({"code": 0, "uid": 4242})
                    } else {
                        assert!(path.starts_with("/api/v2/transpond/webrtc?v=2"));
                        assert!(head.to_lowercase().contains("multipart/form-data; boundary="));
                        let start = body.find("\r\n\r\n").unwrap() + 4;
                        let end = body.rfind("\r\n--").unwrap();
                        let v: Value = serde_json::from_str(&body[start..end]).unwrap();
                        let buffer = &v["request_bodies"][0]["buffer"];
                        assert_eq!(buffer["uid"], 4242);
                        assert_eq!(buffer["key"], "TOKEN");
                        requests.push(format!("choose {}", buffer["cname"]));
                        json!({"opid": v["opid"], "enter_ts": 1, "response_body": [{"uri": 23, "buffer": {
                            "flag": 4096, "code": 0, "uid": 4242, "cid": 7, "cname": "chan", "cert": "CERT",
                            "edges_services": [{"ip": "127.0.0.1", "port": gateway_port}]
                        }}]})
                    }
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                        answer.len()
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                    return;
                }
            });
        }
    });
    port
}

enum Script {
    Event(&'static str, Value),
    Drop,
}

/// How the fake gateway misbehaves.
#[derive(Clone, Default)]
struct Behaviour {
    /// Closes the socket right after answering each join.
    drop_after_join: bool,
    /// Events pushed after each join.
    after_join: Vec<(&'static str, Value)>,
    /// Request kinds refused, and kinds never answered.
    refuse: Vec<&'static str>,
    ignore: Vec<&'static str>,
    /// Requests of a kind whose text contains this, never answered.
    ignore_if: Vec<(&'static str, &'static str)>,
}

/// The gateway: answers every request (and records it), pushes scripted events.
async fn gateway(log: Arc<Log>) -> (u16, mpsc::UnboundedSender<Script>) {
    gateway_with(log, Behaviour::default()).await
}

async fn gateway_with(log: Arc<Log>, how: Behaviour) -> (u16, mpsc::UnboundedSender<Script>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::unbounded_channel::<Script>();
    let rx = Arc::new(tokio::sync::Mutex::new(rx));
    tokio::spawn(async move {
        loop {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let rx = rx.clone();
            let log = log.clone();
            let how = how.clone();
            let mut rx = rx.lock().await;
            loop {
                tokio::select! {
                    frame = ws.next() => {
                        let Some(Ok(Message::Text(t))) = frame else { break };
                        let v: Value = serde_json::from_str(&t).unwrap();
                        let kind = v["_type"].as_str().unwrap().to_string();
                        if kind == "ping_back" {
                            continue;
                        }
                        let answer = match kind.as_str() {
                            "join_v3" => {
                                let m = &v["_message"];
                                assert_eq!(m["role"], "audience");
                                assert_eq!(m["channel_key"], "TOKEN");
                                assert_eq!(m["string_uid"], "census-me");
                                assert_eq!(m["ap_response"]["ticket"], "CERT");
                                assert_eq!(m["ortc"]["version"], "2");
                                assert_eq!(m["ortc"]["iceParameters"]["iceUfrag"], "localufrag");
                                assert!(m["ortc"]["rtpCapabilities"]["sendrecv"]["videoCodecs"].is_array());
                                log.push("join".into());
                                json!({"uid": 4242, "rejoin_token": "R", "ortc": {
                                    "iceParameters": {"iceUfrag": "gw", "icePwd": "gwpwd", "candidates": []},
                                    "dtlsParameters": {"fingerprints": [{"algorithm": "sha-256", "fingerprint": "AA"}], "role": "server"},
                                    "rtpCapabilities": {"sendrecv": {
                                        "videoCodecs": [{"payloadType": 96, "rtpMap": {"encodingName": "VP8", "clockRate": 90000}, "rtcpFeedbacks": []}],
                                        "videoExtensions": [],
                                        "audioCodecs": [{"payloadType": 111, "rtpMap": {"encodingName": "opus", "clockRate": 48000, "encodingParameters": 2}, "rtcpFeedbacks": []}],
                                        "audioExtensions": []
                                    }},
                                    "cname": "gwc"
                                }})
                            }
                            "ping" => json!({}),
                            other => {
                                let m = v.get("_message").cloned().unwrap_or(Value::Null);
                                log.push(format!("{other} {m}"));
                                json!({})
                            }
                        };
                        if how.ignore.contains(&kind.as_str())
                            || how.ignore_if.iter().any(|(k, text)| *k == kind && t.contains(text))
                        {
                            continue;
                        }
                        let result = if how.refuse.contains(&kind.as_str()) { "failed" } else { "success" };
                        let reply = json!({"_id": v["_id"], "_result": result, "_message": answer});
                        if ws.send(Message::Text(reply.to_string().into())).await.is_err() {
                            break;
                        }
                        if kind == "join_v3" {
                            if how.drop_after_join {
                                break;
                            }
                            for (k, m) in &how.after_join {
                                let frame = json!({"_type": k, "_message": m});
                                ws.send(Message::Text(frame.to_string().into())).await.unwrap();
                            }
                        }
                        if kind == "leave" {
                            let _ = ws.close(None).await;
                            break;
                        }
                    }
                    s = rx.recv() => match s {
                        Some(Script::Event(kind, msg)) => {
                            let frame = json!({"_type": kind, "_message": msg});
                            ws.send(Message::Text(frame.to_string().into())).await.unwrap();
                        }
                        Some(Script::Drop) | None => {
                            drop(ws);
                            break;
                        }
                    }
                }
            }
        }
    });
    (port, tx)
}

async fn until(
    events: &mut mpsc::UnboundedReceiver<AudienceEvent>,
    mut pred: impl FnMut(&AudienceEvent) -> bool,
) -> AudienceEvent {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let e = events.recv().await.expect("events");
            if pred(&e) {
                return e;
            }
        }
    })
    .await
    .expect("event in time")
}

async fn until_log(log: &Log, line: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !log.lines().iter().any(|l| l.starts_with(line)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {line:?} in {:?}", log.lines()));
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_a_broadcast_against_a_fake_gateway() {
    let gw_log = Arc::new(Log::default());
    let ap_log = Arc::new(Log::default());
    let (gw_port, script) = gateway(gw_log.clone()).await;
    let ap_port = access_points(gw_port, ap_log.clone()).await;
    let engine = Arc::new(FakeEngine::default());

    let mut options = AudienceOptions::new("APPID", "chan", "TOKEN", "census-me", "agora:camera:");
    options.access_points.choose_server = vec![format!("http://127.0.0.1:{ap_port}")];
    options.access_points.accounts = vec![format!("http://127.0.0.1:{ap_port}")];
    options.gateways = Gateways::PlainLocal;
    let (audience, mut events) = Audience::join(engine.clone(), options);

    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    assert_eq!(
        ap_log.lines(),
        ["stringuid \"census-me\"", "choose \"chan\""]
    );
    let elog = engine.log.lines();
    assert_eq!(
        &elog[..5],
        [
            "pc",
            "recv transceiver Video",
            "recv transceiver Audio",
            "local Offer",
            "remote Answer"
        ]
    );
    let answer = engine.remote.lock().unwrap()[0].1.clone();
    assert!(answer.contains("a=ice-lite"));
    assert!(answer.contains(&format!(
        "a=candidate:udpcandidate 1 udp 2103266323 127.0.0.1 {gw_port} typ host"
    )));

    // Our own uid is never subscribed to; the presenter is.
    script
        .send(Script::Event(
            "on_add_video_stream",
            json!({"uid": "census-me", "ssrcId": 5}),
        ))
        .unwrap();
    script
        .send(Script::Event(
            "on_user_online",
            json!({"uid": "presenter", "uint_id": 99}),
        ))
        .unwrap();
    script
        .send(Script::Event(
            "on_add_video_stream",
            json!({"uid": "presenter", "uint_id": 99, "ssrcId": 1001}),
        ))
        .unwrap();
    script
        .send(Script::Event(
            "on_add_audio_stream",
            json!({"uid": "presenter", "uint_id": 99, "ssrcId": 2001}),
        ))
        .unwrap();
    let tracks = until(
        &mut events,
        |e| matches!(e, AudienceEvent::Tracks(t) if t.len() == 2),
    )
    .await;
    let AudienceEvent::Tracks(tracks) = tracks else {
        unreachable!()
    };
    assert!(
        tracks
            .iter()
            .all(|t| t.user == "presenter" && t.peer_id == "agora:camera:presenter" && !t.muted)
    );
    until_log(
        &engine.log,
        "added agora:camera:presenter cam-audio track-1",
    )
    .await;
    assert!(
        engine
            .log
            .lines()
            .contains(&"added agora:camera:presenter cam-video track-0".to_string())
    );
    let subs: Vec<String> = gw_log
        .lines()
        .into_iter()
        .filter(|l| l.starts_with("subscribe"))
        .collect();
    assert_eq!(subs.len(), 2);
    assert!(subs[0].contains("\"stream_type\":\"video\"") && subs[0].contains("\"ssrcId\":1001"));
    assert!(subs[0].contains("\"stream_id\":\"presenter\""));
    assert!(subs[1].contains("\"stream_type\":\"audio\"") && subs[1].contains("\"ssrcId\":2001"));
    let offer = engine.remote.lock().unwrap().last().cloned().unwrap();
    assert_eq!(offer.0, SdpType::Offer);
    assert!(offer.1.contains("a=ssrc:1001 mslabel:99") && offer.1.contains("a=ssrc:2001 msid:99 "));

    // Muting keeps the subscription (the SDK does) and says so.
    script
        .send(Script::Event("mute_video", json!({"uid": "presenter"})))
        .unwrap();
    until(&mut events, |e| {
        matches!(e, AudienceEvent::Tracks(t) if t.iter().any(|t| t.kind == Kind::Video && t.muted))
    })
    .await;

    // Unpublishing unsubscribes both.
    script
        .send(Script::Event(
            "on_remove_stream",
            json!({"uid": "presenter", "uint_id": 99}),
        ))
        .unwrap();
    until(
        &mut events,
        |e| matches!(e, AudienceEvent::Tracks(t) if t.is_empty()),
    )
    .await;
    until_log(&gw_log, "unsubscribe").await;
    let unsub = gw_log
        .lines()
        .into_iter()
        .find(|l| l.starts_with("unsubscribe"))
        .unwrap();
    assert!(unsub.contains("{\"ssrcId\":2001,\"stream_type\":\"audio\"}"));
    assert!(unsub.contains("{\"ssrcId\":1001,\"stream_type\":\"video\"}"));
    let elog = engine.log.lines();
    assert!(elog.contains(&"removed agora:camera:presenter cam-video".to_string()));
    let last = engine.remote.lock().unwrap().last().cloned().unwrap().1;
    assert!(last.contains("a=group:BUNDLE 0\r\n") && !last.contains("a=ssrc:"));

    // The gateway drops the socket: a new join, from the access points on.
    script.send(Script::Drop).unwrap();
    until(&mut events, |e| {
        matches!(e, AudienceEvent::Reconnecting { attempt: 1, .. })
    })
    .await;
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    assert_eq!(gw_log.lines().iter().filter(|l| *l == "join").count(), 2);
    assert_eq!(ap_log.lines().len(), 4);

    audience.leave();
    until(
        &mut events,
        |e| matches!(e, AudienceEvent::Ended { reason } if reason == "left"),
    )
    .await;
    until_log(&gw_log, "leave").await;
    assert_eq!(
        engine.log.lines().iter().filter(|l| *l == "close").count(),
        2
    );
}

fn local_options(ap_port: u16) -> AudienceOptions {
    let mut options = AudienceOptions::new("APPID", "chan", "TOKEN", "census-me", "agora:camera:");
    options.access_points.choose_server = vec![format!("http://127.0.0.1:{ap_port}")];
    options.access_points.accounts = vec![format!("http://127.0.0.1:{ap_port}")];
    options.gateways = Gateways::PlainLocal;
    options
}

/// A gateway that drops us right after every join is not joined again every second: the
/// pauses grow and the client gives up.
#[tokio::test(flavor = "multi_thread")]
async fn joins_lost_at_once_back_off_and_give_up() {
    let gw_log = Arc::new(Log::default());
    let how = Behaviour {
        drop_after_join: true,
        ..Behaviour::default()
    };
    let (gw_port, _script) = gateway_with(gw_log.clone(), how).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine::default());
    let mut options = local_options(ap_port);
    options.max_attempts = 3;
    let started = std::time::Instant::now();
    let (_audience, mut events) = Audience::join(engine.clone(), options);
    let mut attempts = Vec::new();
    let end = loop {
        match until(&mut events, |_| true).await {
            AudienceEvent::Reconnecting { attempt, .. } => attempts.push(attempt),
            AudienceEvent::Ended { reason } => break reason,
            _ => {}
        }
    };
    assert_eq!(attempts, [1, 2]);
    assert!(end.starts_with("gave up"), "{end}");
    // Pauses of 1 s and 2 s between the three joins.
    assert!(started.elapsed() >= Duration::from_secs(3));
    assert_eq!(gw_log.lines().iter().filter(|l| *l == "join").count(), 3);
    assert_eq!(
        engine.log.lines().iter().filter(|l| *l == "close").count(),
        3
    );
}

/// libwebrtc refusing the gateway's description twice in a row ends it, rather than joining
/// again for as long as the Broadcast lasts.
#[tokio::test(flavor = "multi_thread")]
async fn refused_descriptions_end_it_after_the_second_session() {
    let gw_log = Arc::new(Log::default());
    let how = Behaviour {
        after_join: vec![(
            "on_add_video_stream",
            json!({"uid": "presenter", "uint_id": 99, "ssrcId": 1001}),
        )],
        ..Behaviour::default()
    };
    let (gw_port, _script) = gateway_with(gw_log.clone(), how).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine {
        refuse_offers: true,
        ..FakeEngine::default()
    });
    let (_audience, mut events) = Audience::join(engine.clone(), local_options(ap_port));
    until(&mut events, |e| {
        matches!(e, AudienceEvent::Reconnecting { attempt: 1, .. })
    })
    .await;
    let end = until(&mut events, |e| matches!(e, AudienceEvent::Ended { .. })).await;
    let AudienceEvent::Ended { reason } = end else {
        unreachable!()
    };
    assert!(reason.starts_with("gave up: webrtc"), "{reason}");
    assert_eq!(gw_log.lines().iter().filter(|l| *l == "join").count(), 2);
}

/// A refused subscription is asked again a few times with pauses, not on every event; a
/// publisher whose uid cannot go into the SDP is skipped and the others are watched.
#[tokio::test(flavor = "multi_thread")]
async fn refused_subscriptions_are_bounded_and_bad_uids_skipped() {
    let gw_log = Arc::new(Log::default());
    let how = Behaviour {
        refuse: vec!["subscribe"],
        ..Behaviour::default()
    };
    let (gw_port, script) = gateway_with(gw_log.clone(), how).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine::default());
    let (_audience, mut events) = Audience::join(engine.clone(), local_options(ap_port));
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    script
        .send(Script::Event(
            "on_add_video_stream",
            json!({"uid": "bad uid\r\n", "ssrcId": 7}),
        ))
        .unwrap();
    script
        .send(Script::Event(
            "on_add_video_stream",
            json!({"uid": "presenter", "uint_id": 99, "ssrcId": 1001}),
        ))
        .unwrap();
    until_log(&gw_log, "subscribe").await;
    // Events of any kind do not ask again before the pause.
    for _ in 0..5 {
        script
            .send(Script::Event("mute_audio", json!({"uid": "someone"})))
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let subs = || {
        gw_log
            .lines()
            .into_iter()
            .filter(|l| l.starts_with("subscribe"))
            .collect::<Vec<_>>()
    };
    assert_eq!(subs().len(), 1, "{:?}", subs());
    assert!(subs()[0].contains("presenter"));
    // Asked again after 5 s.
    tokio::time::timeout(Duration::from_secs(8), async {
        while subs().len() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a second try");
    // `tryUnsubBeforeResub`: the refused SSRC is unsubscribed before it is asked again.
    let lines = gw_log.lines();
    let second = lines
        .iter()
        .rposition(|l| l.starts_with("subscribe"))
        .unwrap();
    assert!(
        lines[..second]
            .iter()
            .any(|l| l.starts_with("unsubscribe") && l.contains("\"ssrcId\":1001")),
        "{lines:?}"
    );
    assert!(
        engine
            .remote
            .lock()
            .unwrap()
            .iter()
            .all(|(_, d)| !d.contains("bad uid"))
    );
}

/// Leaving while a subscription waits for an answer that never comes is immediate: the
/// tracks go and the PeerConnection closes before the gateway's `leave`.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_does_not_wait_behind_a_subscription() {
    let gw_log = Arc::new(Log::default());
    let how = Behaviour {
        ignore: vec!["subscribe"],
        ..Behaviour::default()
    };
    let (gw_port, script) = gateway_with(gw_log.clone(), how).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine::default());
    let (audience, mut events) = Audience::join(engine.clone(), local_options(ap_port));
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    script
        .send(Script::Event(
            "on_add_audio_stream",
            json!({"uid": "presenter", "uint_id": 99, "ssrcId": 2001}),
        ))
        .unwrap();
    until_log(&gw_log, "subscribe").await;
    let asked = std::time::Instant::now();
    audience.leave();
    until(
        &mut events,
        |e| matches!(e, AudienceEvent::Ended { reason } if reason == "left"),
    )
    .await;
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    let elog = engine.log.lines();
    assert_eq!(elog.last().map(String::as_str), Some("close"));
    until_log(&gw_log, "leave").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_token_ends_the_session() {
    let gw_log = Arc::new(Log::default());
    let ap_log = Arc::new(Log::default());
    let (gw_port, script) = gateway(gw_log.clone()).await;
    let ap_port = access_points(gw_port, ap_log).await;
    let engine = Arc::new(FakeEngine::default());
    let mut options = AudienceOptions::new("APPID", "chan", "TOKEN", "census-me", "agora:screen:");
    options.access_points.choose_server = vec![format!("http://127.0.0.1:{ap_port}")];
    options.access_points.accounts = vec![format!("http://127.0.0.1:{ap_port}")];
    options.gateways = Gateways::PlainLocal;
    let (_audience, mut events) = Audience::join(engine, options);
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    script
        .send(Script::Event("on_token_privilege_will_expire", json!({})))
        .unwrap();
    until(&mut events, |e| *e == AudienceEvent::TokenWillExpire).await;
    script
        .send(Script::Event("on_token_privilege_did_expire", json!({})))
        .unwrap();
    let end = until(&mut events, |e| matches!(e, AudienceEvent::Ended { .. })).await;
    assert_eq!(
        end,
        AudienceEvent::Ended {
            reason: "the token expired".into()
        }
    );
}

/// Leaving while one track of a publisher is subscribed and the other's subscription waits:
/// the subscribed one is still handed back to the engine.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_mid_subscription_removes_what_the_engine_was_given() {
    let gw_log = Arc::new(Log::default());
    let how = Behaviour {
        ignore_if: vec![("subscribe", "\"stream_type\":\"video\"")],
        ..Behaviour::default()
    };
    let (gw_port, script) = gateway_with(gw_log.clone(), how).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine::default());
    let (audience, mut events) = Audience::join(engine.clone(), local_options(ap_port));
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    for (kind, ssrc) in [("on_add_audio_stream", 2001), ("on_add_video_stream", 1001)] {
        script
            .send(Script::Event(
                kind,
                json!({"uid": "presenter", "uint_id": 99, "ssrcId": ssrc}),
            ))
            .unwrap();
    }
    until_log(&engine.log, "added agora:camera:presenter cam-audio").await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !gw_log
            .lines()
            .iter()
            .any(|l| l.starts_with("subscribe") && l.contains("\"stream_type\":\"video\""))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the video subscription is asked");
    // The gateway's log line is written before it decides not to answer.
    tokio::time::sleep(Duration::from_millis(50)).await;
    audience.leave();
    until(
        &mut events,
        |e| matches!(e, AudienceEvent::Ended { reason } if reason == "left"),
    )
    .await;
    let elog = engine.log.lines();
    assert!(
        elog.contains(&"removed agora:camera:presenter cam-audio".to_string()),
        "{elog:?}"
    );
    assert!(
        !elog
            .iter()
            .any(|l| l.starts_with("added agora:camera:presenter cam-video"))
    );
    assert_eq!(elog.last().map(String::as_str), Some("close"));
}

/// The gateway's `on_p2p_lost` for our PeerConnection, or the PeerConnection failing, is a
/// lost session: joined again, not shown as live over a dead picture.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_media_path_joins_again() {
    let gw_log = Arc::new(Log::default());
    let (gw_port, script) = gateway(gw_log.clone()).await;
    let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
    let engine = Arc::new(FakeEngine::default());
    let (_audience, mut events) = Audience::join(engine.clone(), local_options(ap_port));
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    // Another PeerConnection's: nothing happens.
    script
        .send(Script::Event("on_p2p_lost", json!({"p2pid": 7})))
        .unwrap();
    script
        .send(Script::Event("on_p2p_lost", json!({"p2pid": 1})))
        .unwrap();
    let lost = until(&mut events, |e| {
        matches!(e, AudienceEvent::Reconnecting { .. })
    })
    .await;
    assert!(
        matches!(&lost, AudienceEvent::Reconnecting { attempt: 1, reason } if reason.contains("media path")),
        "{lost:?}"
    );
    until(&mut events, |e| *e == AudienceEvent::Connected).await;
    engine.failed.store(true, Ordering::SeqCst);
    let lost = until(&mut events, |e| {
        matches!(e, AudienceEvent::Reconnecting { .. })
    })
    .await;
    assert!(
        matches!(&lost, AudienceEvent::Reconnecting { attempt: 2, reason } if reason.contains("media connection failed")),
        "{lost:?}"
    );
}

/// A viewer replaced by a new one (the app's next generation, its own peer prefix) on the same
/// engine: the old client's teardown, after the new one's tracks arrived, leaves them alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_retiring_clients_teardown_spares_its_replacement() {
    let engine = Arc::new(FakeEngine::default());
    let mut clients = Vec::new();
    for prefix in ["agora:camera:1:", "agora:camera:2:"] {
        let gw_log = Arc::new(Log::default());
        let (gw_port, script) = gateway(gw_log.clone()).await;
        let ap_port = access_points(gw_port, Arc::new(Log::default())).await;
        let mut options = local_options(ap_port);
        options.peer_prefix = prefix.into();
        let (audience, mut events) = Audience::join(engine.clone(), options);
        until(&mut events, |e| *e == AudienceEvent::Connected).await;
        script
            .send(Script::Event(
                "on_add_audio_stream",
                json!({"uid": "presenter", "uint_id": 99, "ssrcId": 2001}),
            ))
            .unwrap();
        until_log(&engine.log, &format!("added {prefix}presenter cam-audio")).await;
        clients.push((audience, events, script));
    }
    let (old, mut old_events, _old_script) = clients.remove(0);
    old.leave();
    until(
        &mut old_events,
        |e| matches!(e, AudienceEvent::Ended { reason } if reason == "left"),
    )
    .await;
    // What the engine holds: added minus removed.
    let mut live = std::collections::BTreeSet::new();
    for l in engine.log.lines() {
        if let Some(rest) = l.strip_prefix("added ") {
            let mut it = rest.split(' ');
            live.insert(format!("{} {}", it.next().unwrap(), it.next().unwrap()));
        } else if let Some(rest) = l.strip_prefix("removed ") {
            assert!(live.remove(rest), "{rest} was not there");
        }
    }
    assert_eq!(
        live.into_iter().collect::<Vec<_>>(),
        ["agora:camera:2:presenter cam-audio"]
    );
}
