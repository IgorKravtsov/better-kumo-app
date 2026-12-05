//! Against a fake DevTools endpoint on a loopback port.

use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// What the fake target does with one command: answers it (with the whole reply object,
/// minus the id), sends events first, or stays silent.
type Handler = Arc<dyn Fn(&Value) -> (Vec<Value>, Option<Value>) + Send + Sync>;

/// A DevTools endpoint: `/json/list` returns `targets` (with `{host}` replaced by its own
/// address) and every WebSocket is a target run by `handler`.
async fn fake_devtools(targets: Value, handler: Handler) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut peeked = [0u8; 32];
            let n = stream.peek(&mut peeked).await.unwrap_or(0);
            if peeked[..n].starts_with(b"GET /json/list") {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request).await;
                let body = targets.to_string().replace("{host}", &addr.to_string());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
                continue;
            }
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                while let Some(Ok(message)) = socket.next().await {
                    let Message::Text(text) = message else {
                        continue;
                    };
                    let request: Value = serde_json::from_str(text.as_str()).unwrap();
                    let (events, reply) = handler(&request);
                    for event in events {
                        let _ = socket.send(Message::text(event.to_string())).await;
                    }
                    if let Some(mut reply) = reply {
                        reply["id"] = request["id"].clone();
                        let _ = socket.send(Message::text(reply.to_string())).await;
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

fn page_targets() -> Value {
    json!([
        {
            "id": "SW",
            "type": "service_worker",
            "url": "https://example.org/sw.js",
            "webSocketDebuggerUrl": "ws://{host}/devtools/page/SW",
        },
        {
            "id": "PAGE",
            "type": "page",
            "title": "Example",
            "url": "https://example.org/",
            "webSocketDebuggerUrl": "ws://{host}/devtools/page/PAGE",
        },
        { "id": "BUSY", "type": "page" },
    ])
}

/// Answers `Runtime.evaluate` with the expression's text as its value; everything else with
/// an empty result.
fn echo() -> Handler {
    Arc::new(|request| {
        let result = match request["method"].as_str() {
            Some("Runtime.evaluate") => {
                json!({ "result": { "value": request["params"]["expression"] } })
            }
            _ => json!({}),
        };
        (Vec::new(), Some(json!({ "result": result })))
    })
}

async fn page_ws_url(devtools: &str) -> String {
    let targets = targets(&reqwest::Client::new(), devtools).await.unwrap();
    targets
        .into_iter()
        .find(|t| t.kind == "page" && t.web_socket_debugger_url.is_some())
        .and_then(|t| t.web_socket_debugger_url)
        .unwrap()
}

#[tokio::test]
async fn lists_targets() {
    let devtools = fake_devtools(page_targets(), echo()).await;
    let targets = targets(&reqwest::Client::new(), &format!("{devtools}/"))
        .await
        .unwrap();
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[1].kind, "page");
    assert_eq!(targets[1].title, "Example");
    assert_eq!(targets[1].url, "https://example.org/");
    assert_eq!(targets[2].web_socket_debugger_url, None);
    assert_eq!(targets[2].url, "");
}

#[tokio::test]
async fn unreachable_endpoint_is_an_http_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let devtools = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let error = targets(&reqwest::Client::new(), &devtools)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Http(_)));
}

#[tokio::test]
async fn evaluates_over_a_fresh_connection() {
    let devtools = fake_devtools(page_targets(), echo()).await;
    let ws_url = page_ws_url(&devtools).await;
    assert_eq!(evaluate(&ws_url, "1 + 1").await.unwrap(), json!("1 + 1"));
}

#[tokio::test]
async fn one_off_evaluate_reads_a_refusal_as_null() {
    let refuse: Handler = Arc::new(|_| (Vec::new(), Some(json!({ "error": { "code": -32000 } }))));
    let devtools = fake_devtools(page_targets(), refuse).await;
    let ws_url = page_ws_url(&devtools).await;
    assert_eq!(evaluate(&ws_url, "x").await.unwrap(), Value::Null);
}

#[tokio::test]
async fn calls_are_matched_to_their_answers() {
    let devtools = fake_devtools(page_targets(), echo()).await;
    let (session, _events) = Session::connect(&page_ws_url(&devtools).await)
        .await
        .unwrap();
    let (a, b) = tokio::join!(session.evaluate("'a'"), session.evaluate("'b'"));
    assert_eq!(a.unwrap(), json!("'a'"));
    assert_eq!(b.unwrap(), json!("'b'"));
    assert_eq!(
        session.call("Network.enable", json!({})).await.unwrap(),
        json!({})
    );
}

#[tokio::test]
async fn errors_and_exceptions() {
    let handler: Handler = Arc::new(|request| {
        let reply = match request["params"]["expression"].as_str() {
            Some("throw") => json!({ "result": {
                "result": { "type": "object" },
                "exceptionDetails": { "exception": { "description": "Error: boom" } },
            }}),
            _ => json!({ "error": { "code": -32601, "message": "not found" } }),
        };
        (Vec::new(), Some(reply))
    });
    let devtools = fake_devtools(page_targets(), handler).await;
    let (session, _events) = Session::connect(&page_ws_url(&devtools).await)
        .await
        .unwrap();
    let thrown = session.evaluate("throw").await.unwrap_err();
    assert!(matches!(&thrown, Error::Exception(d) if d == "Error: boom"));
    assert_eq!(thrown.to_string(), "page error: Error: boom");
    let refused = session.call("Nope.nothing", json!({})).await.unwrap_err();
    assert!(matches!(&refused, Error::Protocol(e) if e["code"] == -32601));
}

#[tokio::test]
async fn events_reach_the_receiver_before_the_answer() {
    let handler: Handler = Arc::new(|request| {
        let events = match request["method"].as_str() {
            Some("Network.enable") => vec![
                json!({ "method": "Network.webSocketFrameReceived", "params": { "response": { "payloadData": "hi" } } }),
                json!({ "method": "Runtime.executionContextsCleared" }),
            ],
            _ => Vec::new(),
        };
        (events, Some(json!({ "result": {} })))
    });
    let devtools = fake_devtools(page_targets(), handler).await;
    let (session, mut events) = Session::connect(&page_ws_url(&devtools).await)
        .await
        .unwrap();
    session.call("Network.enable", json!({})).await.unwrap();
    let first = events.recv().await.unwrap();
    assert_eq!(first.method, "Network.webSocketFrameReceived");
    assert_eq!(first.params["response"]["payloadData"], "hi");
    let second = events.recv().await.unwrap();
    assert_eq!(second.method, "Runtime.executionContextsCleared");
    assert_eq!(second.params, Value::Null);
}

#[tokio::test]
async fn a_silent_target_times_out() {
    let silent: Handler = Arc::new(|_| (Vec::new(), None));
    let devtools = fake_devtools(page_targets(), silent).await;
    let (mut session, _events) = Session::connect(&page_ws_url(&devtools).await)
        .await
        .unwrap();
    session.set_call_timeout(Some(Duration::from_millis(50)));
    let error = session.call("Runtime.enable", json!({})).await.unwrap_err();
    assert!(matches!(error, Error::Timeout));
}

#[tokio::test]
async fn abort_fails_waiting_calls() {
    let silent: Handler = Arc::new(|_| (Vec::new(), None));
    let devtools = fake_devtools(page_targets(), silent).await;
    let (session, _events) = Session::connect(&page_ws_url(&devtools).await)
        .await
        .unwrap();
    let session = Arc::new(session);
    let waiting = tokio::spawn({
        let session = session.clone();
        async move { session.call("Runtime.enable", json!({})).await }
    });
    tokio::task::yield_now().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    session.abort();
    assert!(matches!(waiting.await.unwrap(), Err(Error::Disconnected)));
    assert!(matches!(
        session.call("Runtime.enable", json!({})).await,
        Err(Error::Disconnected)
    ));
}

#[test]
fn ws_url_follows_devtools_host() {
    assert_eq!(
        local_ws_url(
            "http://192.168.65.254:9333",
            "ws://127.0.0.1:9222/devtools/page/AB"
        ),
        "ws://192.168.65.254:9333/devtools/page/AB"
    );
    assert_eq!(
        local_ws_url(
            "http://127.0.0.1:9222/",
            "ws://127.0.0.1:9222/devtools/page/AB"
        ),
        "ws://127.0.0.1:9222/devtools/page/AB"
    );
}
