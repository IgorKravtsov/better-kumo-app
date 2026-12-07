use std::sync::{Arc, Mutex};

use anyhow::{Context, anyhow};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::dev_tools::{DevTools, PageEvent, PageEvents};

const FIND_SOCKET: &str = "function(){const w=this.filter(w=>w&&w.url&&w.url.startsWith('wss://ws.kumospace.com')&&w.readyState===1).pop();if(!w)return false;window.__kumo.ws=w;return true}";

/// The relay's words for what went wrong.
fn desktop_error(e: cdp_client::Error) -> anyhow::Error {
    match e {
        cdp_client::Error::Disconnected => anyhow!("desktop disconnected"),
        cdp_client::Error::Timeout => anyhow!("desktop did not answer"),
        e => e.into(),
    }
}

struct Session(cdp_client::Session);

impl Session {
    async fn call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.0.call(method, params).await.map_err(desktop_error)
    }

    async fn eval(&self, expression: &str) -> anyhow::Result<Value> {
        self.0.evaluate(expression).await.map_err(desktop_error)
    }

    async fn find_socket(&self) -> anyhow::Result<bool> {
        let proto = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": "WebSocket.prototype" }),
            )
            .await?;
        let proto_id = proto["result"]["objectId"]
            .as_str()
            .context("no WebSocket prototype")?;
        let objects = self
            .call(
                "Runtime.queryObjects",
                json!({ "prototypeObjectId": proto_id }),
            )
            .await?;
        let array_id = objects["objects"]["objectId"]
            .as_str()
            .context("no sockets")?;
        let found = self
            .call(
                "Runtime.callFunctionOn",
                json!({ "objectId": array_id, "functionDeclaration": FIND_SOCKET, "returnByValue": true }),
            )
            .await?;
        let _ = self
            .call("Runtime.releaseObjectGroup", json!({ "objectGroup": "" }))
            .await;
        Ok(found["result"]["value"] == Value::Bool(true))
    }
}

pub struct Cdp {
    url: String,
    space: String,
    session: Mutex<Option<Arc<Session>>>,
}

impl Cdp {
    pub fn new(url: String, space: String) -> Self {
        Self {
            url,
            space,
            session: Mutex::new(None),
        }
    }

    fn session(&self) -> anyhow::Result<Arc<Session>> {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.clone())
            .ok_or_else(|| anyhow!("Kumospace desktop is not connected"))
    }

    async fn connect(&self) -> anyhow::Result<PageEvents> {
        self.detach();
        let ws_url = kumo_devtools::find_desktop_app_page_in(&self.url, Some(&self.space)).await?;
        let (session, mut cdp_events) = cdp_client::Session::connect(ws_url.as_str()).await?;
        let (event_tx, event_rx) = mpsc::unbounded_channel::<PageEvent>();
        tokio::spawn(async move {
            let mut cleared = false;
            while let Some(e) = cdp_events.recv().await {
                let event = match e.method.as_str() {
                    "Network.webSocketFrameReceived" => e.params["response"]["payloadData"]
                        .as_str()
                        .map(|p| PageEvent::OfficeFrame(p.to_string())),
                    "Runtime.executionContextsCleared" => {
                        cleared = true;
                        None
                    }
                    "Runtime.executionContextCreated"
                        if cleared && e.params["context"]["auxData"]["isDefault"] == true =>
                    {
                        cleared = false;
                        Some(PageEvent::Reloaded)
                    }
                    _ => None,
                };
                if let Some(event) = event
                    && event_tx.send(event).is_err()
                {
                    break;
                }
            }
        });
        let session = Arc::new(Session(session));
        session.call("Network.enable", json!({})).await?;
        session.call("Runtime.enable", json!({})).await?;
        if let Ok(mut current) = self.session.lock() {
            *current = Some(session);
        }
        Ok(event_rx)
    }
}

impl DevTools for Cdp {
    fn attach(&self) -> BoxFuture<'_, anyhow::Result<PageEvents>> {
        Box::pin(self.connect())
    }

    fn detach(&self) {
        if let Some(session) = self.session.lock().ok().and_then(|mut s| s.take()) {
            session.0.abort();
        }
    }

    fn evaluate<'a>(&'a self, expression: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
        Box::pin(async move { self.session()?.eval(expression).await })
    }

    fn bind_office_socket(&self) -> BoxFuture<'_, anyhow::Result<bool>> {
        Box::pin(async move { self.session()?.find_socket().await })
    }
}

#[cfg(test)]
mod tests {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;

    /// The answer of a fake Kumospace page to one command.
    fn answer(method: &str, params: &Value) -> Value {
        match method {
            "Runtime.evaluate" if params["expression"] == "WebSocket.prototype" => {
                json!({ "result": { "objectId": "proto" } })
            }
            "Runtime.evaluate" if params["expression"] == "boom()" => json!({
                "result": { "type": "object" },
                "exceptionDetails": { "exception": { "description": "ReferenceError: boom" } },
            }),
            "Runtime.evaluate" => json!({ "result": { "value": 42 } }),
            "Runtime.queryObjects" => json!({ "objects": { "objectId": "sockets" } }),
            "Runtime.callFunctionOn" => json!({ "result": { "value": true } }),
            _ => json!({}),
        }
    }

    /// DevTools with one Kumospace page in `acme`; once `Runtime.enable` arrives, the page
    /// shows an Office frame, then reloads.
    async fn fake_desktop() -> String {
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
                    let body = json!([{
                        "type": "page",
                        "url": "https://www.kumospace.com/acme",
                        "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/ACME",
                    }])
                    .to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    continue;
                }
                tokio::spawn(async move {
                    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                    while let Some(Ok(Message::Text(text))) = socket.next().await {
                        let request: Value = serde_json::from_str(text.as_str()).unwrap();
                        let method = request["method"].as_str().unwrap_or_default();
                        let reply = json!({ "id": request["id"], "result": answer(method, &request["params"]) });
                        let _ = socket.send(Message::text(reply.to_string())).await;
                        if method == "Runtime.enable" {
                            for event in [
                                json!({ "method": "Network.webSocketFrameReceived", "params": { "response": { "payloadData": "42[\"census\"]" } } }),
                                json!({ "method": "Runtime.executionContextCreated", "params": { "context": { "auxData": { "isDefault": true } } } }),
                                json!({ "method": "Runtime.executionContextsCleared" }),
                                json!({ "method": "Runtime.executionContextCreated", "params": { "context": { "auxData": { "isDefault": false } } } }),
                                json!({ "method": "Runtime.executionContextCreated", "params": { "context": { "auxData": { "isDefault": true } } } }),
                            ] {
                                let _ = socket.send(Message::text(event.to_string())).await;
                            }
                        }
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn attaches_to_the_space_page_and_reads_its_events() {
        let cdp = Cdp::new(fake_desktop().await, "acme".into());
        assert!(cdp.evaluate("1").await.is_err(), "not attached yet");
        let mut events = cdp.attach().await.unwrap();
        assert_eq!(
            events.recv().await,
            Some(PageEvent::OfficeFrame("42[\"census\"]".into()))
        );
        assert_eq!(events.recv().await, Some(PageEvent::Reloaded));
        assert_eq!(cdp.evaluate("1").await.unwrap(), json!(42));
        let error = cdp.evaluate("boom()").await.unwrap_err();
        assert_eq!(error.to_string(), "page error: ReferenceError: boom");
        assert!(cdp.bind_office_socket().await.unwrap());
        cdp.detach();
        let error = cdp.evaluate("1").await.unwrap_err();
        assert!(error.to_string().contains("not connected"));
    }
}
