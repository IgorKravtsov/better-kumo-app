//! Room lookup and the signalling client against local mock servers (no network).

use std::time::Duration;

use daily_sfu::room::{RoomClient, RoomUrl};
use daily_sfu::signal::client::Lookup;
use daily_sfu::signal::proto::{self, TrackUpdate};
use daily_sfu::signal::{SignalClient, SignalConfig, SignalError, SignalEvent};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// One HTTP exchange: returns (request line, headers+body) and answers `body`.
async fn http_once(listener: &TcpListener, body: &str) -> String {
    let (mut sock, _) = listener.accept().await.unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = sock.read(&mut chunk).await.unwrap();
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len = text
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                break;
            }
        }
        if n == 0 {
            break;
        }
    }
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    sock.write_all(resp.as_bytes()).await.unwrap();
    String::from_utf8_lossy(&buf).to_string()
}

#[tokio::test]
async fn room_check_posts_the_form_daily_js_posts() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let answer = json!({
        "roomName": "Room1", "roomId": "rid", "needToRequest": false, "accessLevel": "full",
        "sigAuthz": "authz-1",
        "worker": {"workerId": "w-1", "wssUri": "wss://eu.wss.daily.co/w-1"},
        "joinProps": {"u": "Ada", "ud": "entity-1"},
        "iceConfig": {"iceServers": [{"urls": ["turn:t.daily.co:3478"], "username": "u", "credential": "c"}], "exp": 1.7e9}
    });
    let server = tokio::spawn(async move { http_once(&listener, &answer.to_string()).await });
    let client = RoomClient::with_base(reqwest::Client::new(), base);
    let url = RoomUrl::parse("https://acme.daily.co/Room1").unwrap();
    let info = client.check(&url, "session-1", "tok.en").await.unwrap();
    let request = server.await.unwrap();
    assert!(
        request.starts_with("POST /rooms/check/acme/Room1 HTTP/1.1"),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains("content-type: application/x-www-form-urlencoded")
    );
    let body = request.split("\r\n\r\n").nth(1).unwrap();
    let form: Vec<(String, String)> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(
        form[0],
        (
            "aboutClient".into(),
            r#"{"library":"daily-js","version":"0.92.2"}"#.into()
        )
    );
    assert_eq!(form[1], ("sessionId".into(), "session-1".into()));
    assert_eq!(form[2], ("joinToken".into(), "tok.en".into()));
    assert_eq!(info.mtg_str(&url), "acme/Room1");
    assert_eq!(info.worker.unwrap().wss_uri, "wss://eu.wss.daily.co/w-1");
    assert_eq!(
        info.ice_config.unwrap().ice_servers[0].urls.to_vec(),
        vec!["turn:t.daily.co:3478"]
    );
}

#[tokio::test]
async fn room_check_reports_refusals() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { http_once(&listener, r#"{"error":"exp-room"}"#).await });
    let client = RoomClient::with_base(reqwest::Client::new(), base);
    let url = RoomUrl::parse("https://acme.daily.co/Room1").unwrap();
    let err = client.check(&url, "s", "t").await.unwrap_err();
    server.await.unwrap();
    assert_eq!(err.to_string(), "room lookup refused: exp-room");
}

async fn accept(listener: &TcpListener) -> WebSocketStream<TcpStream> {
    let (sock, _) = listener.accept().await.unwrap();
    tokio_tungstenite::accept_async(sock).await.unwrap()
}

async fn recv_json(ws: &mut WebSocketStream<TcpStream>) -> Value {
    loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Text(t) => return serde_json::from_str(&t).unwrap(),
            _ => continue,
        }
    }
}

/// Reads frames until one with `msgStr`, skipping keep-alives.
async fn recv_msg(ws: &mut WebSocketStream<TcpStream>, msg_str: &str) -> Value {
    loop {
        let v = recv_json(ws).await;
        if v["msgStr"] == msg_str {
            return v;
        }
    }
}

async fn send(ws: &mut WebSocketStream<TcpStream>, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}

async fn next_event(events: &mut tokio::sync::mpsc::UnboundedReceiver<SignalEvent>) -> SignalEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("event in time")
        .expect("event")
}

#[tokio::test]
async fn signalling_joins_requests_keeps_alive_reconnects_and_leaves() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        // 1. Join.
        let mut ws = accept(&listener).await;
        let join = recv_json(&mut ws).await;
        assert_eq!(join["msgStr"], "join-for-sig");
        assert_eq!(join["mtgStr"], "acme/Room1");
        assert_eq!(join["from"], "me");
        assert_eq!(join["msgData"]["sigAuthz"], "authz-1");
        assert_eq!(join["msgData"]["sfuRequired"], true);
        assert_eq!(join["msgData"]["presence"]["name"], "Ada");
        assert_eq!(join["msgData"]["aboutClient"]["library"], "daily-js");
        assert!(join["msgData"].get("topology").is_none());
        let session = join["msgData"]["mtgSession"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": session},
            "presences": [{"id": "p1", "name": "Bo", "user_id": "entity-2", "audioState": ""}]}),
        )
        .await;

        // 2. A request and its answer, plus an unsolicited track list.
        let req = recv_msg(&mut ws, "join-as-new-peer").await;
        let ts = req["msgData"]["_sendTs"].as_str().unwrap().to_string();
        assert!(
            ts.split_once('.')
                .is_some_and(|(ms, seq)| ms.parse::<u64>().is_ok() && seq.parse::<u64>().is_ok())
        );
        send(
            &mut ws,
            json!({"tag": "soup", "msgData": {"tracks": [["p1", "cam-audio"]]}}),
        )
        .await;
        send(&mut ws, json!({"tag": "soup", "msgData": {"_kTs": ts, "routerRtpCapabilities": {"codecs": []}}})).await;

        // 3. An error answer.
        let req = recv_msg(&mut ws, "recv-track").await;
        let ts = req["msgData"]["_sendTs"].clone();
        send(&mut ws, json!({"tag": "soup", "msgData": {"_kTs": ts, "error": {"name": "LimitsError", "message": "too many"}}})).await;

        // 4. Presence of someone new, and someone leaving, in a batch.
        send(&mut ws, json!({"msgStr": "sig-batch", "msgs": [
            {"msgStr": "sig-presence", "from": "p2", "msgData": {"id": "p2", "name": "Cy", "videoState": ""}},
            {"msgStr": "sig-presence", "from": "p1", "msgData": "sig-disconnect", "leftReason": "left"}]})).await;

        // 5. Keep-alive: the client acks once the socket has been quiet for ~2 s.
        let ack = recv_msg(&mut ws, "sig-ack").await;
        assert!(ack["msgData"]["lTs"].as_u64().is_some());

        // 6. Drop the socket; the client rejoins the same meeting session.
        drop(ws);
        let mut ws = accept(&listener).await;
        let join = recv_json(&mut ws).await;
        assert_eq!(join["msgStr"], "join-for-sig");
        assert_eq!(join["msgData"]["mtgSession"]["id"], session.as_str());
        assert_eq!(join["msgData"]["topology"], "sfu");
        assert_eq!(join["msgData"]["presence"]["audioState"], "");
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": session}}),
        )
        .await;

        // 7. Leave.
        let close = recv_msg(&mut ws, "close-connection").await;
        assert!(close["msgData"]["_sendTs"].is_string());
        let bye = recv_msg(&mut ws, "sig-presence").await;
        assert_eq!(bye["msgData"], "sig-disconnect");
    });

    let config = SignalConfig {
        wss_uri: uri,
        mtg_str: "acme/Room1".into(),
        session_id: "me".into(),
        sig_authz: "authz-1".into(),
        presence: proto::local_presence("me", Some("Ada"), Some("entity-1"), false, false),
        lookup: None,
    };
    let (client, mut events) = SignalClient::connect(config).await.unwrap();
    let SignalEvent::Joined(ack) = next_event(&mut events).await else {
        panic!("joined")
    };
    assert_eq!(ack.topology.as_deref(), Some("sfu"));
    let SignalEvent::Presence {
        peer_id,
        presence: Some(p),
        ..
    } = next_event(&mut events).await
    else {
        panic!()
    };
    assert_eq!(
        (peer_id.as_str(), p.user_id.as_deref(), p.audio_on()),
        ("p1", Some("entity-2"), true)
    );

    let answer = client
        .request(
            proto::soup::JOIN_AS_NEW_PEER,
            json!({"sigAuthz": "authz-1"}),
        )
        .await
        .unwrap();
    assert_eq!(answer["routerRtpCapabilities"], json!({"codecs": []}));
    let SignalEvent::Soup(soup) = next_event(&mut events).await else {
        panic!("tracks")
    };
    assert!(matches!(soup.tracks, Some(TrackUpdate::All(ref t)) if t["p1"] == ["cam-audio"]));

    let err = client
        .request(proto::soup::RECV_TRACK, json!({"mediaTag": "cam-audio"}))
        .await
        .unwrap_err();
    assert_eq!(err, SignalError::Server("too many".into()));

    let SignalEvent::Presence {
        peer_id,
        presence: Some(_),
        ..
    } = next_event(&mut events).await
    else {
        panic!()
    };
    assert_eq!(peer_id, "p2");
    let SignalEvent::Presence {
        peer_id,
        presence: None,
        left_reason,
    } = next_event(&mut events).await
    else {
        panic!()
    };
    assert_eq!(
        (peer_id.as_str(), left_reason.as_deref()),
        ("p1", Some("left"))
    );

    client.set_presence(proto::local_presence(
        "me",
        Some("Ada"),
        Some("entity-1"),
        true,
        false,
    ));
    assert_eq!(next_event(&mut events).await, SignalEvent::Reconnecting);
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Reconnected(_)
    ));
    client.leave().await;
    server.await.unwrap();
}

#[tokio::test]
async fn move_meeting_rejoins_the_new_worker_at_once() {
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", first.local_addr().unwrap());
    let moved = format!("ws://{}/w-2", second.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept(&first).await;
        recv_msg(&mut ws, "join-for-sig").await;
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": "m1"}}),
        )
        .await;
        send(
            &mut ws,
            json!({"msgStr": "move-meeting", "moveMeeting": {"wssUri": moved, "workerId": "w-2"}}),
        )
        .await;
        let mut ws2 = accept(&second).await;
        let join = recv_msg(&mut ws2, "join-for-sig").await;
        assert_eq!(join["msgData"]["mtgSession"]["id"], "m1");
        send(
            &mut ws2,
            json!({"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": "m1"}}),
        )
        .await;
        recv_msg(&mut ws2, "close-connection").await;
        drop(ws);
    });
    let config = SignalConfig {
        wss_uri: uri,
        mtg_str: "acme/Room1".into(),
        session_id: "me".into(),
        sig_authz: "authz-1".into(),
        presence: proto::local_presence("me", Some("Ada"), None, false, false),
        lookup: None,
    };
    let (client, mut events) = SignalClient::connect(config).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    assert_eq!(next_event(&mut events).await, SignalEvent::Reconnecting);
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Reconnected(_)
    ));
    client.leave().await;
    server.await.unwrap();
}

#[tokio::test]
async fn what_follows_the_ack_in_a_batch_is_not_lost() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener).await;
        recv_msg(&mut ws, "join-for-sig").await;
        send(
            &mut ws,
            json!({"msgStr": "sig-batch", "msgs": [
            {"msgStr": "sig-ack", "topology": "sfu", "mtgSession": {"id": "m1"}},
            {"msgStr": "sig-presence", "from": "p2", "msgData": {"id": "p2", "name": "Cy"}}]}),
        )
        .await;
        recv_msg(&mut ws, "close-connection").await;
    });
    let config = SignalConfig {
        wss_uri: uri,
        mtg_str: "acme/Room1".into(),
        session_id: "me".into(),
        sig_authz: "authz-1".into(),
        presence: proto::local_presence("me", Some("Ada"), None, false, false),
        lookup: None,
    };
    let (client, mut events) = SignalClient::connect(config).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    let SignalEvent::Presence {
        peer_id, presence, ..
    } = next_event(&mut events).await
    else {
        panic!("presence expected");
    };
    assert_eq!(peer_id, "p2");
    assert!(presence.is_some());
    client.leave().await;
    server.await.unwrap();
}

fn config(uri: String, lookup: Option<Lookup>) -> SignalConfig {
    SignalConfig {
        wss_uri: uri,
        mtg_str: "acme/Room1".into(),
        session_id: "me".into(),
        sig_authz: "authz-1".into(),
        presence: proto::local_presence("me", Some("Ada"), None, false, false),
        lookup,
    }
}

/// daily-js's heartbeat: the presence, with `joinedAt` (the first ack's `serverTS`), right
/// after the join and every 5 s after. Without it the server drops the session ~35 s in.
#[tokio::test]
async fn presence_heartbeat_carries_joined_at() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", listener.local_addr().unwrap());
    let (beat_tx, beat_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener).await;
        let join = recv_msg(&mut ws, "join-for-sig").await;
        assert!(join["msgData"]["presence"].get("joinedAt").is_none());
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "topology": "sfu", "serverTS": 1234,
            "mtgSession": {"id": "m1"}}),
        )
        .await;
        let first = recv_msg(&mut ws, "sig-presence").await;
        let at = std::time::Instant::now();
        assert_eq!(first["msgData"]["joinedAt"], 1234);
        assert_eq!(first["msgData"]["name"], "Ada");
        let second = recv_msg(&mut ws, "sig-presence").await;
        assert_eq!(second["msgData"]["joinedAt"], 1234);
        let gap = at.elapsed();
        assert!(
            gap >= Duration::from_secs(4) && gap <= Duration::from_secs(7),
            "{gap:?}"
        );
        beat_tx.send(()).unwrap();
        recv_msg(&mut ws, "close-connection").await;
    });
    let (client, mut events) = SignalClient::connect(config(uri, None)).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    tokio::time::timeout(Duration::from_secs(10), beat_rx)
        .await
        .expect("a second heartbeat")
        .unwrap();
    client.leave().await;
    server.await.unwrap();
}

/// The server renews `sigAuthz` in a later `sig-ack`; `join-as-new-peer` and rejoins use the
/// latest.
#[tokio::test]
async fn renewed_sig_authz_is_used_for_rejoins() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", listener.local_addr().unwrap());
    let (renewed_tx, renewed_rx) = tokio::sync::oneshot::channel();
    let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener).await;
        recv_msg(&mut ws, "join-for-sig").await;
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}, "sigAuthz": "authz-1"}),
        )
        .await;
        send(&mut ws, json!({"msgStr": "sig-ack", "lTs": 1, "mtgSession": {"id": "m1"}, "sigAuthz": "authz-2"})).await;
        renewed_tx.send(()).unwrap();
        drop_rx.await.unwrap();
        drop(ws);
        let mut ws = accept(&listener).await;
        let join = recv_msg(&mut ws, "join-for-sig").await;
        assert_eq!(join["msgData"]["sigAuthz"], "authz-2");
        assert!(join["msgData"]["presence"]["joinedAt"].is_u64());
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}}),
        )
        .await;
        recv_msg(&mut ws, "close-connection").await;
    });
    let (client, mut events) = SignalClient::connect(config(uri, None)).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    renewed_rx.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while client.sig_authz() != "authz-2" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("renewed sigAuthz");
    drop_tx.send(()).unwrap();
    assert_eq!(next_event(&mut events).await, SignalEvent::Reconnecting);
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Reconnected(_)
    ));
    client.leave().await;
    server.await.unwrap();
}

/// Before a reconnect the room is looked up again (as daily-js's `retryFailedConnection`
/// does): its worker and `sigAuthz` are used for the rejoin.
#[tokio::test]
async fn reconnects_look_the_room_up_again() {
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", first.local_addr().unwrap());
    let moved = format!("ws://{}/w-2", second.local_addr().unwrap());
    let base = format!("http://{}", http.local_addr().unwrap());
    let answer = json!({"roomName": "Room1", "needToRequest": false, "sigAuthz": "authz-3",
        "worker": {"workerId": "w-2", "wssUri": moved}});
    let lookup = tokio::spawn(async move { http_once(&http, &answer.to_string()).await });
    let server = tokio::spawn(async move {
        let mut ws = accept(&first).await;
        recv_msg(&mut ws, "join-for-sig").await;
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}}),
        )
        .await;
        drop(ws);
        let mut ws = accept(&second).await;
        let join = recv_msg(&mut ws, "join-for-sig").await;
        assert_eq!(join["msgData"]["sigAuthz"], "authz-3");
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}}),
        )
        .await;
        recv_msg(&mut ws, "close-connection").await;
    });
    let lookup_config = Lookup {
        rooms: RoomClient::with_base(reqwest::Client::new(), base),
        url: RoomUrl::parse("https://acme.daily.co/Room1").unwrap(),
        token: "tok.en".into(),
    };
    let (client, mut events) = SignalClient::connect(config(uri, Some(lookup_config)))
        .await
        .unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    assert_eq!(next_event(&mut events).await, SignalEvent::Reconnecting);
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Reconnected(_)
    ));
    let request = lookup.await.unwrap();
    assert!(request.contains("sessionId=me"), "{request}");
    client.leave().await;
    server.await.unwrap();
}

/// A server that acks every rejoin and closes it at once no longer accepts the session id:
/// after a few such rejoins the client gives up (`Ended`) instead of looping forever.
#[tokio::test]
async fn a_refused_session_ends_instead_of_rejoining_forever() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("ws://{}/w-1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut ws = accept(&listener).await;
        recv_msg(&mut ws, "join-for-sig").await;
        send(
            &mut ws,
            json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}}),
        )
        .await;
        drop(ws);
        let mut rejoins = 0;
        while let Ok(Ok((sock, _))) =
            tokio::time::timeout(Duration::from_secs(5), listener.accept()).await
        {
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            recv_msg(&mut ws, "join-for-sig").await;
            send(
                &mut ws,
                json!({"msgStr": "sig-ack", "mtgSession": {"id": "m1"}}),
            )
            .await;
            let _ = ws.close(None).await;
            rejoins += 1;
        }
        rejoins
    });
    let (_client, mut events) = SignalClient::connect(config(uri, None)).await.unwrap();
    assert!(matches!(
        next_event(&mut events).await,
        SignalEvent::Joined(_)
    ));
    let ended = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(SignalEvent::Ended(reason)) = events.recv().await {
                return reason;
            }
        }
    })
    .await
    .expect("ended");
    assert_eq!(ended, "the server refused the session");
    assert_eq!(server.await.unwrap(), 3);
}
