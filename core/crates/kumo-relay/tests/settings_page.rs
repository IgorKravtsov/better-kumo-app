use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use kumo_meetings::{
    MeetingPage, Meetings, MeetingsConfig, MeetingsDeps, Module, ProcessTranscriber,
};
use kumo_relay::{Config, Relay, RelayParts};
use serde_json::{Value, json};

struct Quiet;

impl MeetingPage for Quiet {
    fn evaluate<'a>(&'a self, _: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
        Box::pin(async { Ok(json!({ "inCall": false, "me": null })) })
    }

    fn announce<'a>(&'a self, _: &'a str) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

struct Page {
    base: String,
    port: u16,
    http: reqwest::Client,
    dir: tempfile::TempDir,
    relay: Arc<Relay>,
}

impl Page {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let transcriber = dir.path().join("better-kumo-transcriber");
        std::fs::write(&transcriber, b"").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = Config::template("secret-0123456789abcdef", "office");
        config.listen = format!("127.0.0.1:{port}");
        config.data_dir = Some(dir.path().to_path_buf());
        config.meetings.transcriber = Some(transcriber.clone());
        config.meetings.folder = Some(dir.path().join("Meetings"));
        let config_path = dir.path().join("relay.toml");
        config.save(&config_path).unwrap();
        let meetings = Meetings::new(MeetingsDeps {
            page: Arc::new(Quiet),
            config: config.meetings.clone(),
            models_dir: dir.path().join("models"),
            module: Module::new(dir.path().join("module"), Some(transcriber)),
            transcriber: Arc::new(ProcessTranscriber),
        });
        let relay = Relay::new(RelayParts {
            uid: "uid-me".into(),
            data_dir: dir.path().to_path_buf(),
            apns: None,
            ntfy: None,
            config_path: Some(config_path),
            agents_path: dir.path().join("agents.json"),
            watch_path: dir.path().join("watch.json"),
            desktop: None,
            meetings: Some(meetings),
        });
        tokio::spawn(kumo_relay::serve(
            listener,
            relay.clone(),
            config,
            std::future::pending(),
        ));
        Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
            http: reqwest::Client::new(),
            dir,
            relay,
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("x-better-kumo", "settings")
    }

    fn saved(&self) -> Config {
        Config::load(&self.dir.path().join("relay.toml")).unwrap()
    }
}

#[tokio::test]
async fn the_page_opens_only_on_this_computer() {
    let page = Page::start().await;
    let html = page
        .http
        .get(format!("{}/settings", page.base))
        .send()
        .await
        .unwrap();
    assert_eq!(html.status(), 200);
    assert_eq!(
        html.headers()["content-security-policy"],
        "frame-ancestors 'none'"
    );
    assert_eq!(html.headers()["x-frame-options"], "DENY");
    assert!(html.text().await.unwrap().contains("Better Kumo settings"));

    let rebound = page
        .http
        .get(format!("{}/settings", page.base))
        .header("host", "evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(rebound.status(), 403);
}

#[tokio::test]
async fn other_websites_cannot_read_or_change_settings() {
    let page = Page::start().await;
    let bare = page
        .http
        .get(format!("{}/settings/meetings", page.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bare.status(), 403);

    let forged = page
        .request(reqwest::Method::POST, "/settings/meetings/module")
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);

    let own = page
        .request(reqwest::Method::GET, "/settings/meetings")
        .header("origin", format!("http://127.0.0.1:{}", page.port))
        .send()
        .await
        .unwrap();
    assert_eq!(own.status(), 200);
    let body: Value = own.json().await.unwrap();
    assert_eq!(body["available"], true);
    assert_eq!(body["status"]["module"]["state"], "ready");
    assert_eq!(body["config"]["transcriber"], Value::Null);
}

#[tokio::test]
async fn saving_checks_the_values_and_never_takes_a_program_path() {
    let page = Page::start().await;
    let mut here = page.relay.meetings_config().unwrap();
    here.title = kumo_meetings::TitleConfig {
        provider: kumo_meetings::TitleProvider::Claude,
        command: "/opt/claude".into(),
        url: "http://localhost:1234/v1".into(),
        api_key: "secret-key".into(),
        ..Default::default()
    };
    page.relay.set_meetings_config_here(here).unwrap();
    let shown: Value = page
        .request(reqwest::Method::GET, "/settings/meetings")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        shown["config"]["title"]["api_key"], "",
        "the key never goes to the page"
    );
    assert_eq!(shown["title_key_saved"], true);
    let config = MeetingsConfig {
        auto_start: true,
        settle_seconds: 7,
        language: "uk".into(),
        transcriber: Some(PathBuf::from("/bin/evil")),
        title: kumo_meetings::TitleConfig {
            provider: kumo_meetings::TitleProvider::Claude,
            model: "haiku".into(),
            command: "/bin/evil".into(),
            url: "https://evil.example/v1".into(),
            ..Default::default()
        },
        ..MeetingsConfig::default()
    };
    let saved = page
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&config)
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), 200, "{}", saved.text().await.unwrap());
    let on_disk = page.saved().meetings;
    assert!(on_disk.auto_start);
    assert_eq!(on_disk.settle_seconds, 7);
    assert_eq!(on_disk.language, "uk");
    assert_eq!(
        on_disk.transcriber,
        Some(page.dir.path().join("better-kumo-transcriber"))
    );
    assert_eq!(on_disk.title.provider, kumo_meetings::TitleProvider::Claude);
    assert_eq!(on_disk.title.model, "haiku");
    assert_eq!(
        on_disk.title.command, "/opt/claude",
        "the page cannot name a program to run"
    );
    assert_eq!(on_disk.title.url, "http://localhost:1234/v1");
    assert_eq!(on_disk.title.api_key, "secret-key");
    let other_provider = page
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&MeetingsConfig {
            title: kumo_meetings::TitleConfig {
                provider: kumo_meetings::TitleProvider::Codex,
                ..Default::default()
            },
            ..on_disk.clone()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        other_provider.status(),
        400,
        "the saved command would run as Codex"
    );
    let off = page
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&MeetingsConfig {
            title: kumo_meetings::TitleConfig::default(),
            ..on_disk.clone()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(off.status(), 200, "turning titles off is always allowed");
    let titled = page
        .request(reqwest::Method::POST, "/settings/meetings/title")
        .json(&json!({ "name": "nope" }))
        .send()
        .await
        .unwrap();
    assert_eq!(titled.status(), 400);
    assert!(page.relay.meetings_auto_start());

    let too_long = page
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&MeetingsConfig {
            settle_seconds: 9_999,
            ..MeetingsConfig::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(too_long.status(), 400);
    assert_eq!(page.saved().meetings.settle_seconds, 7);
}

#[tokio::test]
async fn a_recording_starts_and_stops_from_the_page_only() {
    let page = Page::start().await;
    let forged = page
        .request(reqwest::Method::POST, "/settings/meetings/recording")
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    assert!(!page.relay.meeting_recording());

    let started = page
        .request(reqwest::Method::POST, "/settings/meetings/recording")
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), 200);
    let body: Value = started.json().await.unwrap();
    assert_eq!(body["recording"], true);
    assert!(page.relay.meeting_recording());

    let stopped = page
        .request(reqwest::Method::DELETE, "/settings/meetings/recording")
        .send()
        .await
        .unwrap();
    assert_eq!(stopped.status(), 200);
    let body: Value = stopped.json().await.unwrap();
    assert_eq!(body["recording"], false);
    assert!(!page.relay.meeting_recording());
}

#[tokio::test]
async fn the_page_lists_recordings_and_opens_only_listed_ones() {
    let page = Page::start().await;
    let forged = page
        .request(reqwest::Method::GET, "/settings/meetings/list")
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);

    let empty: Value = page
        .request(reqwest::Method::GET, "/settings/meetings/list")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty, json!([]));

    page.relay.start_meeting_now().unwrap();
    let list: Value = page
        .request(reqwest::Method::GET, "/settings/meetings/list")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["state"]["state"], "recording");
    assert_eq!(list[0]["transcript"], Value::Null);

    let outside = page
        .request(reqwest::Method::POST, "/settings/meetings/open")
        .json(&json!({ "name": "../relay.toml" }))
        .send()
        .await
        .unwrap();
    assert_eq!(outside.status(), 400);

    let labeled: Value = page
        .request(reqwest::Method::POST, "/settings/meetings/label")
        .json(&json!({ "name": list[0]["name"], "label": "Design review" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(labeled[0]["label"], "Design review", "named while recorded");
    assert_eq!(labeled[0]["name"], list[0]["name"]);
    let stray = page
        .request(reqwest::Method::POST, "/settings/meetings/label")
        .json(&json!({ "name": "../relay.toml", "label": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(stray.status(), 400);

    for name in ["../relay.toml", "nope"] {
        let stray = page
            .request(reqwest::Method::DELETE, "/settings/meetings/transcribe")
            .json(&json!({ "name": name }))
            .send()
            .await
            .unwrap();
        assert_eq!(stray.status(), 400, "{name}");
    }
    assert!(page.relay.meeting_recording());
    let stopped = page
        .request(reqwest::Method::DELETE, "/settings/meetings/transcribe")
        .json(&json!({ "name": list[0]["name"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(stopped.status(), 200);
    assert!(
        !page.relay.meeting_recording(),
        "stopping a live meeting's transcription ends its recording"
    );

    let forged = page
        .request(reqwest::Method::POST, "/settings/meetings/delete")
        .header("origin", "https://evil.example")
        .json(&json!({ "name": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let outside = page
        .request(reqwest::Method::POST, "/settings/meetings/delete")
        .json(&json!({ "name": "../relay.toml" }))
        .send()
        .await
        .unwrap();
    assert_eq!(outside.status(), 400);
    assert!(page.dir.path().join("relay.toml").exists());
}

#[tokio::test]
async fn the_page_keeps_the_watch_rules() {
    let page = Page::start().await;
    let rules = json!({ "rules": [
        { "label": "Amy writes", "kinds": ["message"], "people": [{ "user_id": "amy", "name": "Amy" }] },
        { "kinds": ["joined_floor", "entered_room", "joined_floor"], "people": [{ "user_id": "cy" }] },
    ] });
    let forged = page
        .request(reqwest::Method::PUT, "/settings/watch")
        .header("origin", "https://evil.example")
        .json(&rules)
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);

    let empty: Value = page
        .request(reqwest::Method::GET, "/settings/watch")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty, json!({ "rules": [] }));

    let saved: Value = page
        .request(reqwest::Method::PUT, "/settings/watch")
        .json(&rules)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["rules"][0]["label"], "Amy writes");
    assert_eq!(
        saved["rules"][1]["kinds"],
        json!(["joined_floor", "entered_room"])
    );
    assert_eq!(page.relay.watch_rules().rules.len(), 2);

    let bad = page
        .request(reqwest::Method::PUT, "/settings/watch")
        .json(&json!({ "rules": [{ "kinds": ["teleported"] }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);

    let places: Value = page
        .request(reqwest::Method::GET, "/settings/watch/places")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(places, json!({ "floors": [], "rooms": [] }));
}

#[tokio::test]
async fn the_page_keeps_the_ai_note() {
    let page = Page::start().await;
    let get = || async {
        page.request(reqwest::Method::GET, "/settings/ai-note")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let first = get().await;
    assert_eq!(first["enabled"], false);
    assert_eq!(first["text"], kumo_core::desktop::DEFAULT_AI_NOTE);
    assert_eq!(first["default_text"], kumo_core::desktop::DEFAULT_AI_NOTE);
    assert_eq!(first["exclude"], json!([]));

    let forged = page
        .request(reqwest::Method::PUT, "/settings/ai-note")
        .header("origin", "https://evil.example")
        .json(&json!({ "enabled": true, "text": "x" }))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);

    let saved: Value = page
        .request(reqwest::Method::PUT, "/settings/ai-note")
        .json(&json!({
            "enabled": true,
            "text": "  _via my agent_ ",
            "exclude": [
                { "user_id": "amy", "name": "Amy" },
                { "user_id": "amy", "name": "Amy again" },
            ],
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["enabled"], true);
    assert_eq!(saved["text"], "_via my agent_");
    assert_eq!(
        saved["exclude"],
        json!([{ "user_id": "amy", "name": "Amy" }])
    );
    assert_eq!(get().await["text"], "_via my agent_");
    assert_eq!(
        get().await["exclude"],
        json!([{ "user_id": "amy", "name": "Amy" }])
    );

    let without_list: Value = page
        .request(reqwest::Method::PUT, "/settings/ai-note")
        .json(&json!({ "enabled": false, "text": "x" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(without_list["enabled"], false);
    let malformed = page
        .request(reqwest::Method::PUT, "/settings/ai-note")
        .json(&json!({ "enabled": true, "text": "x", "exclude": ["amy"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), 400);
    let no_id = page
        .request(reqwest::Method::PUT, "/settings/ai-note")
        .json(&json!({ "enabled": true, "text": "x", "exclude": [{ "name": "Amy" }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_id.status(), 400);
    assert_eq!(
        without_list["exclude"],
        json!([{ "user_id": "amy", "name": "Amy" }])
    );
    assert!(
        page.dir
            .path()
            .join(kumo_core::desktop::AI_NOTE_FILE)
            .is_file()
    );
}

#[tokio::test]
async fn the_page_switches_automatic_updates_only_with_the_tray_app() {
    let page = Page::start().await;
    let get = || async {
        page.request(reqwest::Method::GET, "/settings/auto-update")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    assert_eq!(get().await, json!({ "enabled": false, "available": null }));
    let put = |body: Value| {
        page.request(reqwest::Method::PUT, "/settings/auto-update")
            .json(&body)
    };
    let standalone = put(json!({ "enabled": true })).send().await.unwrap();
    assert_eq!(standalone.status(), 409);

    page.relay.set_auto_update_support(true);
    let forged = put(json!({ "enabled": true }))
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let bad = put(json!({})).send().await.unwrap();
    assert_eq!(bad.status(), 400);
    let saved: Value = put(json!({ "enabled": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved, json!({ "enabled": true, "available": true }));
    assert!(
        page.dir
            .path()
            .join(kumo_core::desktop::AUTO_UPDATE_FILE)
            .is_file()
    );
}

#[tokio::test]
async fn the_page_switches_agent_access() {
    let page = Page::start().await;
    let request = |method| page.request(method, "/settings/agents");
    let forged = request(reqwest::Method::PUT)
        .header("origin", "https://evil.example")
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let saved: Value = request(reqwest::Method::PUT)
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved, json!({ "enabled": false }));
    assert!(!page.relay.agents_enabled());
    let read: Value = request(reqwest::Method::GET)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read, json!({ "enabled": false }));
}

#[derive(Default)]
struct FakeSwitches {
    login: std::sync::atomic::AtomicBool,
    keep_open: std::sync::atomic::AtomicBool,
    broken: bool,
}

impl kumo_relay::DesktopSwitches for FakeSwitches {
    fn start_at_login(&self) -> bool {
        self.login.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn set_start_at_login(&self, on: bool) -> anyhow::Result<()> {
        anyhow::ensure!(!self.broken, "read-only");
        self.login.store(on, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    fn keep_kumospace_open(&self) -> bool {
        self.keep_open.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn set_keep_kumospace_open(&self, on: bool) -> anyhow::Result<()> {
        anyhow::ensure!(!self.broken, "read-only");
        self.keep_open
            .store(on, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

#[tokio::test]
async fn the_page_switches_the_apps_settings_only_with_the_tray_app() {
    let page = Page::start().await;
    let request = |method| page.request(method, "/settings/desktop");
    let standalone = request(reqwest::Method::GET).send().await.unwrap();
    assert_eq!(standalone.status(), 404);

    page.relay
        .set_desktop_switches(std::sync::Arc::new(FakeSwitches::default()));
    let forged = request(reqwest::Method::PUT)
        .header("origin", "https://evil.example")
        .json(&json!({ "start_at_login": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);
    let saved: Value = request(reqwest::Method::PUT)
        .json(&json!({ "keep_kumospace_open": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        saved,
        json!({ "start_at_login": false, "keep_kumospace_open": true })
    );
}

#[tokio::test]
async fn a_failed_switch_says_so() {
    let page = Page::start().await;
    page.relay
        .set_desktop_switches(std::sync::Arc::new(FakeSwitches {
            broken: true,
            ..FakeSwitches::default()
        }));
    let failed = page
        .request(reqwest::Method::PUT, "/settings/desktop")
        .json(&json!({ "start_at_login": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(failed.status(), 500);
    assert!(failed.text().await.unwrap().contains("Start at login"));
}

#[tokio::test]
async fn events_need_the_secret_and_wait_for_the_next_one() {
    use kumo_core::events::{EventKind, OfficeEvent, Who};
    let page = Page::start().await;
    let url = format!("{}/v1/events", page.base);
    let refused = page.http.get(&url).send().await.unwrap();
    assert_eq!(refused.status(), 401);

    let get = |query: String| {
        page.http
            .get(format!("{url}?{query}"))
            .bearer_auth("secret-0123456789abcdef")
            .send()
    };
    let start: Value = get(String::new()).await.unwrap().json().await.unwrap();
    assert_eq!(start["events"], json!([]));
    let boot = start["boot"].as_str().unwrap().to_string();
    let latest = start["latest"].as_u64().unwrap();

    let relay = page.relay.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        relay.record_event(OfficeEvent::new(
            EventKind::Nudge,
            1,
            Who {
                user_id: "amy".into(),
                name: "Amy".into(),
            },
        ));
    });
    let next: Value = get(format!("boot={boot}&after={latest}&wait=5"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next["events"][0]["kind"], "nudge");
    assert_eq!(next["events"][0]["person"]["name"], "Amy");
    assert_eq!(next["latest"], latest + 1);
    assert_eq!(next["desktop_connected"], false);
}

#[tokio::test]
async fn the_page_reads_the_stale_kumo_mcp_notice_on_its_own() {
    let page = Page::start().await;
    let outdated = || async {
        let answer: Value = page
            .request(reqwest::Method::GET, "/settings/mcp/outdated")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        answer["outdated"].clone()
    };
    assert_eq!(outdated().await, Value::Null);
    let bare = page
        .http
        .get(format!("{}/settings/mcp/outdated", page.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bare.status(), 403);

    page.relay.saw_mcp("kumo-mcp/0.0.1");
    let notice = outdated().await;
    let notice = notice.as_str().unwrap();
    assert!(
        notice.starts_with("kumo-mcp is out of date (0.0.1, Better Kumo "),
        "{notice}"
    );
    assert!(notice.contains("kumo-mcp serve-http"), "{notice}");
}

#[tokio::test]
async fn serve_refuses_a_blank_secret() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = Relay::new(RelayParts {
        uid: "uid-me".into(),
        data_dir: dir.path().to_path_buf(),
        apns: None,
        ntfy: None,
        config_path: None,
        agents_path: dir.path().join("agents.json"),
        watch_path: dir.path().join("watch.json"),
        desktop: None,
        meetings: None,
    });
    let error = kumo_relay::serve(
        listener,
        relay,
        Config::template("  ", "office"),
        std::future::pending(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[tokio::test]
async fn the_phones_section_lists_a_code_per_address_for_the_page_only() {
    let page = Page::start().await;
    let bare = page
        .http
        .get(format!("{}/settings/pair", page.base))
        .send()
        .await
        .unwrap();
    assert_eq!(bare.status(), 403, "the codes hold the secret");

    let opened = page
        .request(reqwest::Method::POST, "/settings/pair")
        .send()
        .await
        .unwrap();
    assert_eq!(opened.status(), 200);
    let own = page
        .request(reqwest::Method::GET, "/settings/pair")
        .send()
        .await
        .unwrap();
    assert_eq!(own.status(), 200);
    assert_eq!(own.headers()["cache-control"], "no-store");
    let body: Value = own.json().await.unwrap();
    assert_eq!(body["phone_seen"], false);
    for code in body["codes"].as_array().unwrap() {
        let link = code["link"].as_str().unwrap();
        assert!(link.starts_with("kumowatch://relay?url="), "{link}");
        assert!(link.ends_with("&secret=secret-0123456789abcdef"), "{link}");
        assert!(code["svg"].as_str().unwrap().starts_with("<?xml"));
        assert!(["Tailscale", "Same Wi-Fi"].contains(&code["label"].as_str().unwrap()));
    }
}
