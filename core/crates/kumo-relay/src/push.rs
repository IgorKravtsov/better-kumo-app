use anyhow::Context;
use kumo_core::chat::alert::{Alert, AlertKind};
use serde_json::json;

use crate::config::{ApnsConfig, NtfyConfig};

pub use apns_client::Outcome;

const PERSON_CATEGORY: &str = "PERSON";

pub struct Apns(apns_client::Apns);

impl Apns {
    pub fn new(config: ApnsConfig, http: reqwest::Client) -> anyhow::Result<Self> {
        let pem = std::fs::read(&config.key_path)
            .with_context(|| format!("cannot read APNs key {}", config.key_path.display()))?;
        let credentials = apns_client::Credentials {
            team_id: config.team_id,
            key_id: config.key_id,
            topic: config.topic,
            sandbox: config.sandbox,
        };
        let apns = apns_client::Apns::new(http, credentials, &pem)
            .context("APNs key must be the .p8 file from Apple")?;
        Ok(Self(apns))
    }

    pub async fn send(&self, device_token: &str, alert: &Alert) -> anyhow::Result<Outcome> {
        Ok(self.0.send(device_token, &apns_payload(alert)).await?)
    }
}

/// What the phone app reads from a push: the alert, its thread and category, and Kumo's own
/// fields.
fn apns_payload(alert: &Alert) -> serde_json::Value {
    let mut aps = json!({
        "alert": { "title": alert.title, "body": alert.body },
        "sound": "default",
    });
    if let Some(url) = &alert.channel_url {
        aps["thread-id"] = json!(url);
    }
    if person_actions(alert).is_some() {
        aps["category"] = json!(PERSON_CATEGORY);
    }
    json!({
        "aps": aps,
        "channel_url": alert.channel_url,
        "person_id": alert.person_id,
        "kind": kind_name(alert.kind),
    })
}

#[derive(Clone)]
pub struct Ntfy {
    config: NtfyConfig,
    client: ntfy_client::Ntfy,
}

impl Ntfy {
    pub fn new(config: NtfyConfig, http: reqwest::Client) -> Self {
        let client = ntfy_client::Ntfy::new(http, config.server.clone());
        Self { config, client }
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn config(&self) -> &NtfyConfig {
        &self.config
    }

    pub async fn send(&self, alert: &Alert) -> anyhow::Result<()> {
        Ok(self
            .client
            .publish(&ntfy_message(&self.config.topic, alert))
            .await?)
    }
}

fn ntfy_message(topic: &str, alert: &Alert) -> ntfy_client::Message {
    let mut click = alert
        .channel_url
        .as_ref()
        .map(|url| format!("kumowatch://chat?channel={}", encode(url)));
    let mut actions = Vec::new();
    if let Some(person) = person_actions(alert) {
        click = Some(person_link(person, None));
        let view = |label: &str, via| ntfy_client::ViewAction {
            label: label.into(),
            url: person_link(person, Some(via)),
            clear: true,
        };
        actions = vec![
            view("Go to on desktop", "desktop"),
            view("Join on phone", "phone"),
        ];
    }
    ntfy_client::Message {
        topic: topic.to_string(),
        title: alert.title.clone(),
        message: alert.body.clone(),
        priority: priority(alert.kind),
        tags: vec![tag(alert.kind).to_string()],
        click,
        actions,
    }
}

fn person_actions(alert: &Alert) -> Option<&str> {
    alert
        .person_id
        .as_deref()
        .filter(|_| alert.kind == AlertKind::Nudge)
}

fn person_link(person: &str, via: Option<&str>) -> String {
    let link = format!("kumowatch://person?id={}", encode(person));
    match via {
        Some(via) => format!("{link}&via={via}"),
        None => link,
    }
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn kind_name(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Message => "message",
        AlertKind::Mention => "mention",
        AlertKind::Nudge => "nudge",
        AlertKind::Knock => "knock",
        AlertKind::Broadcast => "broadcast",
        AlertKind::PublicChat => "public_chat",
        AlertKind::NearbyChat => "nearby_chat",
        AlertKind::FloorEntry => "floor_entry",
    }
}

pub fn priority(kind: AlertKind) -> u8 {
    match kind {
        AlertKind::Nudge | AlertKind::Knock | AlertKind::Mention | AlertKind::Broadcast => 4,
        AlertKind::Message
        | AlertKind::PublicChat
        | AlertKind::NearbyChat
        | AlertKind::FloorEntry => 3,
    }
}

pub fn tag(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Message => "speech_balloon",
        AlertKind::Mention => "bell",
        AlertKind::Nudge => "wave",
        AlertKind::Knock => "door",
        AlertKind::Broadcast => "movie_camera",
        AlertKind::PublicChat => "loudspeaker",
        AlertKind::NearbyChat => "busts_in_silhouette",
        AlertKind::FloorEntry => "walking",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(kind: AlertKind, person: Option<&str>) -> Alert {
        Alert {
            kind,
            title: "Amy".into(),
            body: "hi".into(),
            channel_url: Some("c 1".into()),
            person_id: person.map(Into::into),
        }
    }

    #[test]
    fn a_nudge_links_to_the_person_with_actions() {
        let body = ntfy_message("t", &alert(AlertKind::Nudge, Some("p1"))).to_json();
        assert_eq!(
            body,
            json!({
                "topic": "t", "title": "Amy", "message": "hi", "priority": 4, "tags": ["wave"],
                "click": "kumowatch://person?id=p1",
                "actions": [
                    { "action": "view", "label": "Go to on desktop", "url": "kumowatch://person?id=p1&via=desktop", "clear": true },
                    { "action": "view", "label": "Join on phone", "url": "kumowatch://person?id=p1&via=phone", "clear": true },
                ],
            })
        );
        let payload = apns_payload(&alert(AlertKind::Nudge, Some("p1")));
        assert_eq!(payload["aps"]["category"], PERSON_CATEGORY);
        assert_eq!(payload["kind"], "nudge");
    }

    #[test]
    fn a_message_links_to_its_chat() {
        let body = ntfy_message("t", &alert(AlertKind::Message, None)).to_json();
        assert_eq!(body["click"], "kumowatch://chat?channel=c%201");
        assert_eq!(body["priority"], 3);
        assert!(body.get("actions").is_none());
        let payload = apns_payload(&alert(AlertKind::Message, None));
        assert_eq!(
            payload,
            json!({
                "aps": { "alert": { "title": "Amy", "body": "hi" }, "sound": "default", "thread-id": "c 1" },
                "channel_url": "c 1",
                "person_id": null,
                "kind": "message",
            })
        );
    }

    #[test]
    fn reads_the_p8_key_from_its_file() {
        let dir = std::env::temp_dir().join(format!("kumo-relay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = |key_path| ApnsConfig {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            key_path,
            topic: "com.kravtsov.kumowatch".into(),
            sandbox: true,
        };
        let missing = Apns::new(config(dir.join("missing.p8")), reqwest::Client::new());
        assert!(
            missing
                .err()
                .unwrap()
                .to_string()
                .contains("cannot read APNs key")
        );
        let path = dir.join("bad.p8");
        std::fs::write(&path, "not a key").unwrap();
        let bad = Apns::new(config(path), reqwest::Client::new());
        assert_eq!(
            bad.err().unwrap().to_string(),
            "APNs key must be the .p8 file from Apple"
        );
    }

    #[test]
    fn encodes_channel_links() {
        assert_eq!(encode("a_b c/d"), "a_b%20c%2Fd");
    }

    #[test]
    fn links_to_a_person() {
        assert_eq!(person_link("c 1", None), "kumowatch://person?id=c%201");
        assert_eq!(
            person_link("c1", Some("desktop")),
            "kumowatch://person?id=c1&via=desktop"
        );
    }
}
