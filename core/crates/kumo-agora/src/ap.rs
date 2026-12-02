//! Agora's access points ("AP"): the number a string uid stands for (`sua-ap-web-*`), and which
//! gateways may take the join (`webrtc2-ap-web-*`, the "choose server" service). Both are plain
//! HTTPS POSTs, as AgoraRTC Web SDK 4.19.2 sends them (`xR`, `PR`/`AR`/`jR`, `cC`, `nC` in its
//! ESM bundle).

use serde_json::{Map, Value, json};

/// The SDK version Kumospace's web client embeds; sent as `sdk_version`.
pub const SDK_VERSION: &str = "4.19.2";
/// `WEBCS_DOMAIN`: the choose-server access points, asked in parallel.
pub const AP_DOMAINS: [&str; 2] = ["webrtc2-ap-web-1.agora.io", "webrtc2-2.ap.sd-rtn.com"];
/// `WEBCS_DOMAIN_BACKUP_LIST`: asked when the first ones have not answered within a second.
pub const AP_BACKUP_DOMAINS: [&str; 2] = ["webrtc2-ap-web-3.agora.io", "webrtc2-4.ap.sd-rtn.com"];
/// `ACCOUNT_REGISTER`, the first `AJAX_REQUEST_CONCURRENT` (3) of them.
pub const ACCOUNT_DOMAINS: [&str; 3] = [
    "sua-ap-web-1.agora.io",
    "sua-web-2.ap.sd-rtn.com",
    "sua-ap-web-3.agora.io",
];
/// `GATEWAY_DOMAINS`: an edge's address is its IPv4 with dashes under one of these.
pub const GATEWAY_DOMAINS: [&str; 2] = ["edge.agora.io", "edge.sd-rtn.com"];
/// `AREAS` defaults to `["CHINA", "GLOBAL"]` and Kumospace never calls `setArea`, so the area
/// code is theirs joined (`uR`).
pub const AREA_CODE: &str = "CN,GLOBAL";
/// `GT.CHOOSE_SERVER` and `GT.CLOUD_PROXY_FALLBACK`: the services a join asks for by default
/// (`JOIN_WITH_FALLBACK_MEDIA_PROXY`).
pub const SERVICE_IDS: [u32; 2] = [11, 26];
/// The `flag` of the choose-server answer among `response_body`.
const FLAG_CHOOSE_SERVER: u64 = 4096;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ApError {
    #[error("access point: {0}")]
    Http(String),
    /// A non-zero `code`: Agora's error table (`hT`); `retry` as it says.
    #[error("access point refused ({code})")]
    Refused { code: i64 },
    #[error("access point answered without gateways")]
    NoGateway,
    #[error("unexpected access point answer: {0}")]
    Malformed(String),
}

/// `xT(len)`: random lowercase hex.
pub fn random_hex(len: usize) -> String {
    let mut out = String::new();
    while out.len() < len {
        out.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    out.truncate(len);
    out
}

/// `VT()`: a session id, 32 uppercase hex digits.
pub fn session_id() -> String {
    random_hex(32).to_uppercase()
}

/// `getUserAccount`'s body: `POST https://<sua>/api/v1?action=stringuid` with the headers
/// `X-Packet-Service-Type: 0` and `X-Packet-URI: 72`.
pub fn string_uid_body(sid: &str, app_id: &str, string_uid: &str) -> Value {
    json!({"sid": sid, "opid": 10, "appid": app_id, "string_uid": string_uid})
}

pub fn string_uid_url(base: &str) -> String {
    format!("{base}/api/v1?action=stringuid")
}

/// The uint uid from `{code: 0, uid}`; it must lie in (0, 2³²).
pub fn parse_string_uid(v: &Value) -> Result<u32, ApError> {
    let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        return Err(ApError::Refused { code });
    }
    v.get("uid")
        .and_then(Value::as_u64)
        .filter(|&u| u > 0 && u < (1 << 32))
        .map(|u| u as u32)
        .ok_or_else(|| ApError::Malformed("uid out of range".into()))
}

/// What the choose-server request needs.
#[derive(Clone)]
pub struct ChooseServerRequest<'a> {
    pub app_id: &'a str,
    pub sid: &'a str,
    pub channel: &'a str,
    pub token: &'a str,
    /// The uint uid (from [`parse_string_uid`] for string uids).
    pub uid: u32,
    pub string_uid: Option<&'a str>,
    pub opid: u64,
    pub client_ts: u64,
}

impl std::fmt::Debug for ChooseServerRequest<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChooseServerRequest")
            .field("channel", &self.channel)
            .field("uid", &self.uid)
            .finish_non_exhaustive()
    }
}

impl ChooseServerRequest<'_> {
    /// `PR`: the JSON put in the multipart field `request`.
    pub fn body(&self) -> Value {
        let mut detail = Map::new();
        if let Some(s) = self.string_uid {
            detail.insert("6".into(), json!(s));
        }
        detail.insert("11".into(), json!(AREA_CODE));
        detail.insert("22".into(), json!(AREA_CODE));
        json!({
            "appid": self.app_id,
            "client_ts": self.client_ts,
            "opid": self.opid,
            "sid": self.sid,
            "request_bodies": [{
                "uri": 22,
                "buffer": {
                    "cname": self.channel,
                    "detail": detail,
                    "key": self.token,
                    "service_ids": SERVICE_IDS,
                    "uid": self.uid,
                }
            }]
        })
    }
}

pub fn choose_server_url(base: &str) -> String {
    format!("{base}/api/v2/transpond/webrtc?v=2")
}

/// A browser's `FormData` with one text field `request`: `(content type, body)`.
pub fn multipart(request: &str) -> (String, Vec<u8>) {
    let boundary = format!("----KumoFormBoundary{}", random_hex(16));
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{request}\r\n--{boundary}--\r\n"
    );
    (
        format!("multipart/form-data; boundary={boundary}"),
        body.into_bytes(),
    )
}

/// One gateway (edge) the access point offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    /// `1-2-3-4.edge.agora.io` (or `<domain_prefix>.<domain>`).
    pub host: String,
    pub port: u16,
    /// The edge's IPv4: media goes to it on the same port over UDP (`QP`).
    pub ip: Option<String>,
    pub ip6: Option<String>,
    /// The access point's `cert`, sent back in the join as `ap_response.ticket`.
    pub ticket: String,
}

impl Gateway {
    /// `BI`: `wss://host:port`.
    pub fn url(&self) -> String {
        format!("wss://{}:{}", self.host, self.port)
    }

    /// The same edge under the other gateway domain (`JOIN_GATEWAY_USE_DUAL_DOMAIN`).
    pub fn other_domain(&self) -> Option<Gateway> {
        let (from, to) = if self.host.ends_with(GATEWAY_DOMAINS[0]) {
            (GATEWAY_DOMAINS[0], GATEWAY_DOMAINS[1])
        } else if self.host.ends_with(GATEWAY_DOMAINS[1]) {
            (GATEWAY_DOMAINS[1], GATEWAY_DOMAINS[0])
        } else {
            return None;
        };
        Some(Gateway {
            host: format!("{}{to}", self.host.strip_suffix(from)?),
            ..self.clone()
        })
    }
}

/// The access point's choice.
#[derive(Debug, Clone, PartialEq)]
pub struct ChooseServer {
    pub gateways: Vec<Gateway>,
    pub uid: u32,
    pub cid: Option<u64>,
    /// `detail[8]`, used by rejoins.
    pub vid: Option<String>,
    /// `cC`'s object without `addresses`; the join sends it with the chosen gateway's ticket.
    ap_response: Value,
}

impl ChooseServer {
    /// `getJoinMessage`'s `ap_response` for the gateway at `index`.
    pub fn ap_response(&self, index: usize) -> Value {
        let mut v = self.ap_response.clone();
        if let (Some(obj), Some(g)) = (v.as_object_mut(), self.gateways.get(index)) {
            obj.insert("ticket".into(), json!(g.ticket));
        }
        v
    }
}

/// `cC(response, CHOOSE_SERVER)` then `nC`: the gateways and the join's `ap_response`.
pub fn parse_choose_server(resp: &Value) -> Result<ChooseServer, ApError> {
    let bodies = resp
        .get("response_body")
        .and_then(Value::as_array)
        .ok_or_else(|| ApError::Malformed("no response_body".into()))?;
    let buffer = bodies
        .iter()
        .filter_map(|b| b.get("buffer"))
        .find(|b| b.get("flag").and_then(Value::as_u64) == Some(FLAG_CHOOSE_SERVER))
        .ok_or_else(|| ApError::Malformed("no choose-server answer".into()))?;
    let code = buffer.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        return Err(ApError::Refused { code });
    }
    let cert = buffer.get("cert").and_then(Value::as_str).unwrap_or("");
    let mut detail = buffer
        .get("detail")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(top) = resp.get("detail").and_then(Value::as_object) {
        detail.extend(top.clone());
    }
    let ip6s: Vec<String> = detail
        .get("18")
        .and_then(Value::as_str)
        .map(|s| s.split(';').map(|x| x.trim().to_string()).collect())
        .unwrap_or_default();
    let mut gateways = Vec::new();
    for (i, e) in buffer
        .get("edges_services")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let port = e.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
        let domain = GATEWAY_DOMAINS[i % GATEWAY_DOMAINS.len()];
        let ip = e.get("ip").and_then(Value::as_str).map(str::to_string);
        let host = if let Some(prefix) = e.get("domain_prefix").and_then(Value::as_str) {
            format!("{prefix}.{domain}")
        } else {
            let Some(ip) = &ip else { continue };
            if ip
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == ':')
            {
                format!(
                    "{}.{domain}",
                    ip.replace(|c: char| !c.is_ascii_digit(), "-")
                )
            } else {
                ip.clone()
            }
        };
        gateways.push(Gateway {
            host,
            port,
            ip,
            ip6: ip6s.get(i).filter(|s| !s.is_empty()).cloned(),
            ticket: cert.to_string(),
        });
    }
    if gateways.is_empty() {
        return Err(ApError::NoGateway);
    }
    let uid = buffer.get("uid").and_then(Value::as_u64).unwrap_or(0) as u32;
    let ap_response = json!({
        "code": code,
        "server_ts": resp.get("enter_ts").cloned().unwrap_or(Value::Null),
        "uid": buffer.get("uid").cloned().unwrap_or(Value::Null),
        "cid": buffer.get("cid").cloned().unwrap_or(Value::Null),
        "cname": buffer.get("cname").cloned().unwrap_or(Value::Null),
        "detail": detail,
        "flag": FLAG_CHOOSE_SERVER,
        "opid": resp.get("opid").cloned().unwrap_or(Value::Null),
        "cert": cert,
    });
    Ok(ChooseServer {
        gateways,
        uid,
        cid: buffer.get("cid").and_then(Value::as_u64),
        vid: detail.get("8").and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }),
        ap_response,
    })
}

/// The access points' HTTP side. The bases (`https://host`) can be replaced for tests.
#[derive(Clone)]
pub struct AccessPoints {
    pub http: reqwest::Client,
    pub choose_server: Vec<String>,
    pub accounts: Vec<String>,
}

impl Default for AccessPoints {
    fn default() -> Self {
        let https = |d: &&str| format!("https://{d}");
        Self {
            http: reqwest::Client::new(),
            choose_server: AP_DOMAINS
                .iter()
                .chain(AP_BACKUP_DOMAINS.iter())
                .map(https)
                .collect(),
            accounts: ACCOUNT_DOMAINS.iter().map(https).collect(),
        }
    }
}

impl AccessPoints {
    /// The uint uid for a string uid, trying each account access point in turn.
    pub async fn string_uid(
        &self,
        sid: &str,
        app_id: &str,
        string_uid: &str,
    ) -> Result<u32, ApError> {
        let mut last = ApError::Http("no account access point".into());
        for base in &self.accounts {
            let res = self
                .http
                .post(string_uid_url(base))
                .header("X-Packet-Service-Type", "0")
                .header("X-Packet-URI", "72")
                .timeout(std::time::Duration::from_secs(5))
                .json(&string_uid_body(sid, app_id, string_uid))
                .send()
                .await;
            match res {
                Ok(r) => match r.json::<Value>().await {
                    Ok(v) => match parse_string_uid(&v) {
                        Ok(uid) => return Ok(uid),
                        Err(e) => last = e,
                    },
                    Err(e) => last = ApError::Http(e.to_string()),
                },
                Err(e) => last = ApError::Http(e.without_url().to_string()),
            }
        }
        Err(last)
    }

    /// Asks the choose-server access points in turn (the SDK races three, then the backups).
    pub async fn choose_server(
        &self,
        req: &ChooseServerRequest<'_>,
    ) -> Result<ChooseServer, ApError> {
        let body = req.body().to_string();
        let mut last = ApError::Http("no access point".into());
        for base in &self.choose_server {
            let (content_type, data) = multipart(&body);
            let res = self
                .http
                .post(choose_server_url(base))
                .header("Content-Type", content_type)
                .timeout(std::time::Duration::from_secs(5))
                .body(data)
                .send()
                .await;
            match res {
                Ok(r) => match r.json::<Value>().await {
                    Ok(v) => match parse_choose_server(&v) {
                        Ok(c) => return Ok(c),
                        Err(e) => last = e,
                    },
                    Err(e) => last = ApError::Http(e.to_string()),
                },
                Err(e) => last = ApError::Http(e.without_url().to_string()),
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_server_request_is_the_sdks_pr() {
        let req = ChooseServerRequest {
            app_id: "APP",
            sid: "SID",
            channel: "chan",
            token: "TOKEN",
            uid: 1234,
            string_uid: Some("census-1"),
            opid: 77,
            client_ts: 1_700_000_000_000,
        };
        assert_eq!(
            req.body(),
            json!({
                "appid": "APP", "client_ts": 1_700_000_000_000u64, "opid": 77, "sid": "SID",
                "request_bodies": [{"uri": 22, "buffer": {
                    "cname": "chan",
                    "detail": {"6": "census-1", "11": "CN,GLOBAL", "22": "CN,GLOBAL"},
                    "key": "TOKEN", "service_ids": [11, 26], "uid": 1234
                }}]
            })
        );
        assert!(!format!("{req:?}").contains("TOKEN"));
    }

    #[test]
    fn multipart_carries_one_request_field() {
        let (ct, body) = multipart("{\"a\":1}");
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let body = String::from_utf8(body).unwrap();
        assert_eq!(
            body,
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n{{\"a\":1}}\r\n--{boundary}--\r\n"
            )
        );
    }

    #[test]
    fn string_uid_answers() {
        assert_eq!(parse_string_uid(&json!({"code": 0, "uid": 99})), Ok(99));
        assert_eq!(
            parse_string_uid(&json!({"code": 5})),
            Err(ApError::Refused { code: 5 })
        );
        assert!(parse_string_uid(&json!({"code": 0, "uid": 0})).is_err());
        assert_eq!(
            string_uid_url("https://sua-ap-web-1.agora.io"),
            "https://sua-ap-web-1.agora.io/api/v1?action=stringuid"
        );
        assert_eq!(
            string_uid_body("S", "A", "u"),
            json!({"sid": "S", "opid": 10, "appid": "A", "string_uid": "u"})
        );
    }

    /// An answer shaped as `cC` reads it (service 11 and the proxy fallback 26).
    pub fn sample_answer() -> Value {
        json!({
            "opid": 77, "enter_ts": 1_700_000_000u64,
            "detail": {"502": "10.0.0.1"},
            "response_body": [
                {"uri": 23, "buffer": {"flag": 4194310, "code": 0, "edges_services": [{"ip": "9.9.9.9", "port": 4000}]}},
                {"uri": 23, "buffer": {
                    "flag": 4096, "code": 0, "uid": 1234, "cid": 5678, "cname": "chan", "cert": "CERT",
                    "detail": {"8": "42", "18": ";2001:db8::1"},
                    "edges_services": [{"ip": "148.153.66.10", "port": 4703}, {"ip": "164.52.1.2", "port": 4704}]
                }}
            ]
        })
    }

    #[test]
    fn choose_server_answer_gives_gateways_and_the_join_ap_response() {
        let c = parse_choose_server(&sample_answer()).unwrap();
        assert_eq!(c.uid, 1234);
        assert_eq!(c.cid, Some(5678));
        assert_eq!(c.vid.as_deref(), Some("42"));
        assert_eq!(
            c.gateways[0].url(),
            "wss://148-153-66-10.edge.agora.io:4703"
        );
        assert_eq!(c.gateways[1].url(), "wss://164-52-1-2.edge.sd-rtn.com:4704");
        assert_eq!(c.gateways[1].ip6.as_deref(), Some("2001:db8::1"));
        assert_eq!(c.gateways[0].ip6, None);
        assert_eq!(
            c.gateways[0].other_domain().unwrap().url(),
            "wss://148-153-66-10.edge.sd-rtn.com:4703"
        );
        let ap = c.ap_response(1);
        assert_eq!(ap["ticket"], "CERT");
        assert_eq!(ap["cid"], 5678);
        assert_eq!(ap["server_ts"], 1_700_000_000u64);
        assert_eq!(ap["detail"]["502"], "10.0.0.1");
        assert!(ap.get("addresses").is_none());
    }

    #[test]
    fn refusals_and_empty_answers_are_errors() {
        let refused = json!({"response_body": [{"buffer": {"flag": 4096, "code": 2}}]});
        assert_eq!(
            parse_choose_server(&refused),
            Err(ApError::Refused { code: 2 })
        );
        let empty =
            json!({"response_body": [{"buffer": {"flag": 4096, "code": 0, "edges_services": []}}]});
        assert_eq!(parse_choose_server(&empty), Err(ApError::NoGateway));
    }

    #[test]
    fn session_ids_are_32_uppercase_hex() {
        let s = session_id();
        assert_eq!(s.len(), 32);
        assert!(
            s.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
        );
    }
}
