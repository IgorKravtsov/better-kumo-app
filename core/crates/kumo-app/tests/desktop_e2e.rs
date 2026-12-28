//! Better Kumo Desktop end to end: the real `kumo` binary, signed in to a stand-in Kumospace
//! (`kumo-fake`) and driven through its control interface (`kumo-cli desktop`'s protocol), the
//! way a person uses it: sign in, the office, walking, status, colleagues, chat, a restart.
//!
//! They open the app's window, so they are ignored by `cargo test`; run them with
//! `scripts/kumo-desktop-e2e.sh`. Each test has its own fake server and data folder, so your own
//! install, session and settings are not touched. Every test fails when the app asked for
//! something the fake does not play; a failing test prints the app's log.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use kumo_core::desktop::control::{self, Action, Request};
use kumo_fake::{Fake, Person, World};
use serde_json::{Value, json};

const OPEN: Duration = Duration::from_secs(60);
const WAIT: Duration = Duration::from_secs(15);

/// One running app with its own fake Kumospace and data folder.
struct Desktop {
    fake: Fake,
    data: tempfile::TempDir,
    app: Option<Child>,
    // Last: the fake's server runs on it.
    rt: tokio::runtime::Runtime,
}

impl Desktop {
    fn launch(world: World) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let fake = rt.block_on(Fake::start(world)).expect("fake starts");
        let data = tempfile::tempdir().expect("data folder");
        // Quiet, and no automatic Away: an untouched runner reads as idle.
        std::fs::write(
            data.path().join("settings.json"),
            json!({
                "sounds": false,
                "ambient_sounds": false,
                "system_notifications": false,
                "away_when_idle_minutes": 0,
            })
            .to_string(),
        )
        .expect("settings");
        let mut desktop = Self {
            fake,
            data,
            app: None,
            rt,
        };
        let link = desktop.fake.login_link();
        desktop.start(Some(&link));
        desktop
    }

    fn dir(&self) -> &Path {
        self.data.path()
    }

    fn start(&mut self, link: Option<&str>) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir().join("app.log"))
            .expect("log");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kumo"));
        // The developer's own KUMO_* (a start Floor, a test mic, local MCP …) stay out.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("KUMO_") {
                cmd.env_remove(key);
            }
        }
        cmd.env("KUMO_BACKEND_URL", self.fake.url())
            .env("KUMO_DATA_DIR", self.dir())
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("log"))
            .stderr(log);
        if let Some(link) = link {
            cmd.arg(link);
        }
        self.app = Some(cmd.spawn().expect("the app starts"));
        // Ready once on a Floor with its avatar placed: `connected` alone comes before the
        // Floors, the join and the entities.
        let deadline = Instant::now() + OPEN;
        loop {
            let me = &self.peek(Action::Whoami)["me"];
            let ready = me["connected"] == true
                && me["name"].is_string()
                && me["floor"].is_string()
                && me["x"].is_number();
            if ready {
                return;
            }
            if let Some(status) = self.app.as_mut().and_then(|a| a.try_wait().ok().flatten()) {
                panic!("the app quit while opening the office: {status}");
            }
            assert!(Instant::now() < deadline, "timed out: the office opens");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn stop(&mut self) {
        if let Some(mut app) = self.app.take() {
            let _ = app.kill();
            let _ = app.wait();
        }
    }

    fn restart(&mut self) {
        self.stop();
        self.start(None);
    }

    /// The app's answer's `result`; panics on an error answer.
    fn ask(&self, action: Action) -> Value {
        self.try_ask(action, false)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// The answer's `result`, or `Null` on any error: for polling.
    fn peek(&self, action: Action) -> Value {
        self.try_ask(action, false).unwrap_or(Value::Null)
    }

    /// For actions that reach other people (`--yes`).
    fn confirm(&self, action: Action) -> Value {
        self.try_ask(action, true).unwrap_or_else(|e| panic!("{e}"))
    }

    fn try_ask(&self, action: Action, confirm: bool) -> Result<Value, String> {
        let what = action.id();
        let reply = control::request(self.dir(), &Request { action, confirm })
            .map_err(|e| format!("{what}: {e}"))?;
        match reply.error {
            Some(e) => Err(format!("{what}: {:?} {}", e.code, e.message)),
            None => Ok(reply.result),
        }
    }

    /// Polls until `done`; panics with `what` after `limit`.
    fn wait(&self, what: &str, limit: Duration, mut done: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + limit;
        loop {
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn person(&self, name: &str) -> Value {
        self.peek(Action::Person {
            target: name.into(),
        })
    }

    /// True when the app answers that it knows no person `name` (not merely any error).
    fn gone(&self, name: &str) -> bool {
        let reply = control::request(
            self.dir(),
            &Request {
                action: Action::Person {
                    target: name.into(),
                },
                confirm: false,
            },
        );
        reply.is_ok_and(|r| {
            r.error
                .is_some_and(|e| e.code == control::ErrorCode::NotFound)
        })
    }

    fn history(&self, channel: &str) -> Vec<Value> {
        self.thread(channel, None)
    }

    fn thread(&self, channel: &str, parent: Option<i64>) -> Vec<Value> {
        self.peek(Action::ChatHistory {
            channel: channel.into(),
            limit: Some(50),
            thread: parent,
        })["messages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn texts(&self, channel: &str) -> Vec<String> {
        self.history(channel)
            .iter()
            .filter_map(|m| m["text"].as_str().map(String::from))
            .collect()
    }

    fn channel(&self, url: &str) -> Value {
        self.peek(Action::ChatChannels {
            unread: false,
            query: None,
        })["channels"]
            .as_array()
            .and_then(|list| list.iter().find(|c| c["url"] == url).cloned())
            .unwrap_or(Value::Null)
    }

    fn fake_wait(&self, what: &str, done: impl FnMut(&Fake) -> bool) {
        let met = self.rt.block_on(self.fake.wait_for(WAIT, done));
        assert!(met, "timed out on the server's side: {what}");
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop();
        let unhandled = self.fake.unhandled();
        let panicking = std::thread::panicking();
        if panicking || !unhandled.is_empty() {
            let log = std::fs::read_to_string(self.dir().join("app.log")).unwrap_or_default();
            eprintln!("---- app.log ----\n{log}");
        }
        if panicking {
            eprintln!(
                "---- not played by kumo-fake ----\n{}",
                unhandled.join("\n")
            );
        } else {
            assert!(
                unhandled.is_empty(),
                "the app asked for what kumo-fake does not play; add it to the fake:\n{}",
                unhandled.join("\n")
            );
        }
    }
}

fn dm_with_amy(d: &Desktop) -> String {
    d.fake.world(|w| w.dm_url("u-amy"))
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn signs_in_with_a_link_and_enters_the_office() {
    let d = Desktop::launch(World::default());
    let who = d.ask(Action::Whoami);
    assert_eq!(who["signed_in"], true);
    assert_eq!(who["space"]["name"], "e2e-office");
    assert_eq!(who["me"]["name"], "Test User");
    assert_eq!(who["me"]["role"], "owner");

    let floor = who["me"]["floor_id"].as_str().map(String::from);
    assert!(floor.is_some(), "on a Floor: {who}");
    d.fake_wait("the app joined a Floor", |f| {
        f.world(|w| w.me.floor.is_some())
    });
    assert_eq!(d.fake.world(|w| w.me.floor.clone()), floor);

    let floors = d.ask(Action::Floors);
    let names: Vec<_> = floors["floors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(names, ["Main", "Second"], "{floors}");

    d.wait("Amy in Rose Office", WAIT, |d| {
        let amy = d.person("Amy Lee");
        amy["room"] == "Rose Office" && amy["availability"] == "available"
    });
    assert_eq!(d.person("Cleo Park")["availability"], "focusing");
    assert_eq!(d.person("Dan Ruiz")["floor"], "Second");
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn walks_to_rooms_people_and_other_floors() {
    let d = Desktop::launch(World::default());
    d.ask(Action::GoFloor {
        floor: "Main".into(),
    });
    d.fake_wait("on Main", |f| {
        f.world(|w| w.me.floor.as_deref() == Some("main"))
    });
    d.wait("the app shows Main", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["floor"] == "Main"
    });

    d.ask(Action::GoRoom {
        room: "Oak Room".into(),
    });
    d.fake_wait("in Oak Room", |f| {
        f.world(|w| w.room_of(&w.me).map(|r| r.id.clone()).as_deref() == Some("oak"))
    });
    d.wait("the app shows you in Oak Room", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["room"] == "Oak Room"
    });

    d.ask(Action::GoPerson {
        target: "Amy Lee".into(),
    });
    d.fake_wait("next to Amy", |f| {
        f.world(|w| w.room_of(&w.me).map(|r| r.id.clone()).as_deref() == Some("rose"))
    });
    d.wait("the app shows you in Rose Office", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["room"] == "Rose Office"
    });

    d.ask(Action::Move {
        x: 1200.0,
        y: 1200.0,
    });
    d.fake_wait("in the Lounge", |f| {
        f.world(|w| w.room_of(&w.me).map(|r| r.id.clone()).as_deref() == Some("lounge"))
    });
    d.wait("the app shows you in the Lounge", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["room"] == "Lounge"
    });

    d.ask(Action::GoFloor {
        floor: "Second".into(),
    });
    d.fake_wait("on Second", |f| {
        f.world(|w| w.me.floor.as_deref() == Some("second"))
    });
    d.wait("the app shows Second", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["floor"] == "Second"
    });
    assert_eq!(d.person("Dan Ruiz")["floor"], "Second");
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn status_reaches_the_office_and_colleagues_status_shows() {
    let d = Desktop::launch(World::default());
    d.ask(Action::StatusSet {
        availability: Some("focusing".into()),
        note: Some("deep work".into()),
    });
    d.fake_wait("focusing on the server", |f| {
        f.world(|w| w.me.availability == "focusing" && w.me.message == "deep work")
    });
    d.wait("the app shows focusing", WAIT, |d| {
        let s = d.peek(Action::StatusGet);
        s["availability"] == "focusing" && s["status_message"] == "deep work"
    });

    d.fake.set_status("bob", "away", "lunch");
    d.wait("Bob away", WAIT, |d| {
        let bob = d.person("Bob Stone");
        bob["availability"] == "away" && bob["status_message"] == "lunch"
    });

    d.ask(Action::Hand { up: true });
    d.fake_wait("hand up", |f| f.world(|w| w.me.hand_raised));
    d.wait("the app shows your hand up", WAIT, |d| {
        d.peek(Action::Whoami)["me"]["hand_raised"] == true
    });
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn colleagues_walk_arrive_and_leave() {
    let d = Desktop::launch(World::default());
    d.ask(Action::GoFloor {
        floor: "Main".into(),
    });
    d.fake_wait("on Main", |f| {
        f.world(|w| w.me.floor.as_deref() == Some("main"))
    });
    d.fake.move_person("amy", None, 1100.0, 300.0);
    d.wait("Amy in Oak Room", WAIT, |d| {
        d.person("Amy Lee")["room"] == "Oak Room"
    });

    d.fake
        .arrive(Person::new("eve", "u-eve", "Eve Moss").on("main", 1100.0, 1200.0));
    d.wait("Eve arrived in the Lounge", WAIT, |d| {
        d.person("Eve Moss")["room"] == "Lounge"
    });

    d.fake.leave("eve");
    d.wait("Eve left", WAIT, |d| d.gone("Eve Moss"));

    d.fake.move_person("bob", Some("second"), 300.0, 300.0);
    d.wait("Bob went to Second", WAIT, |d| {
        let bob = d.person("Bob Stone");
        bob["floor"] == "Second" && bob["x"].is_null()
    });
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn chat_reads_sends_receives_replies_and_reacts() {
    let d = Desktop::launch(World::default());
    let dm = dm_with_amy(&d);
    d.wait("the conversations load", WAIT, |d| {
        d.channel(&dm)["unread"] == 1
    });
    let general = d.fake.world(|w| format!("{}_custom_general", w.space.uid));
    assert!(
        !d.channel(&general).is_null(),
        "the general channel is listed"
    );

    d.wait("Amy's history", WAIT, |d| {
        d.texts(&dm).last().map(String::as_str) == Some("Ping me when you're done")
    });

    d.confirm(Action::ChatSend {
        channel: None,
        user: Some("Amy Lee".into()),
        text: "Done, looks good".into(),
        parent: None,
    });
    d.fake_wait("the message reached the server", |f| {
        f.world(|w| {
            w.channel(&dm)
                .and_then(|c| c.messages.last())
                .is_some_and(|m| m.text == "Done, looks good" && m.sender == "u-me")
        })
    });

    let answer = d
        .fake
        .send_message(&dm, "amy", "Great, shipping it")
        .expect("Amy writes");
    d.wait("Amy's answer shows", WAIT, |d| {
        d.texts(&dm).iter().any(|t| t == "Great, shipping it")
    });

    d.confirm(Action::ChatSend {
        channel: Some(dm.clone()),
        user: None,
        text: "🚀 go".into(),
        parent: Some(answer),
    });
    d.fake_wait("the thread reply reached the server", |f| {
        f.world(|w| {
            w.channel(&dm)
                .is_some_and(|c| c.messages.iter().any(|m| m.parent_id == Some(answer)))
        })
    });
    d.wait("the app shows the reply in the thread", WAIT, |d| {
        d.thread(&dm, Some(answer))
            .iter()
            .any(|m| m["text"] == "🚀 go")
    });
    d.wait("the app counts the reply", WAIT, |d| {
        d.history(&dm)
            .iter()
            .any(|m| m["id"] == answer && m["replies"] == 1)
    });
    d.confirm(Action::ChatReact {
        channel: dm.clone(),
        message: answer,
        emoji: "👍".into(),
        on: true,
    });
    d.fake_wait("the reaction reached the server", |f| {
        f.world(|w| {
            w.channel(&dm)
                .and_then(|c| c.messages.iter().find(|m| m.id == answer))
                .is_some_and(|m| {
                    m.reactions
                        .get("👍")
                        .is_some_and(|u| u.contains(&"u-me".into()))
                })
        })
    });

    d.wait("the app shows the reaction", WAIT, |d| {
        d.history(&dm)
            .iter()
            .find(|m| m["id"] == answer)
            .is_some_and(|m| m["reactions"].to_string().contains("👍"))
    });

    // Sending opened Amy's conversation, and an open one reads what arrives; `general` is not
    // open, so a message there stays unread until it is marked read.
    d.fake.send_message(&general, "bob", "Standup moved to 11");
    let unread = |f: &Fake| f.world(|w| w.channel(&general).map(|c| w.unread(c)));
    d.fake_wait("unread on the server", |f| unread(f) == Some(1));
    d.wait("unread in the app", WAIT, |d| {
        d.channel(&general)["unread"] == 1
    });
    d.ask(Action::ChatMarkRead {
        channel: general.clone(),
    });
    d.fake_wait("read on the server", |f| unread(f) == Some(0));
    d.wait("read in the app", WAIT, |d| {
        d.channel(&general)["unread"] == 0
    });
}

#[test]
#[ignore = "opens the app's window: scripts/kumo-desktop-e2e.sh"]
fn a_restart_keeps_the_session_and_settings_and_shows_missed_messages() {
    let mut d = Desktop::launch(World::default());
    d.ask(Action::SettingsSet {
        values: vec![kumo_core::desktop::control::KeyValue {
            key: "own_camera".into(),
            value: "high".into(),
        }],
    });
    let dm = dm_with_amy(&d);
    d.wait("chat loaded", WAIT, |d| !d.texts(&dm).is_empty());

    // No link this time: the saved session signs it in and opens the same space.
    d.restart();
    let who = d.ask(Action::Whoami);
    assert_eq!(who["space"]["name"], "e2e-office");
    let camera = d.ask(Action::SettingsGet {
        keys: vec!["own_camera".into()],
    });
    assert_eq!(camera["settings"][0]["value"], "high", "{camera}");

    d.stop();
    d.fake.send_message(&dm, "amy", "Sent while you were away");
    d.start(None);
    d.wait("the missed message shows", WAIT, |d| {
        d.texts(&dm).iter().any(|t| t == "Sent while you were away")
    });
}
