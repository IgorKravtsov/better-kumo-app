//! kumo-core's own clients (Firebase sign-in, the REST API, the office WebSocket, Sendbird)
//! against the fake, the way every app uses them. When the real protocol changes in kumo-core,
//! this is where the fake falls behind first.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kumo_core::chat::{ChatTransport, SendbirdTransport};
use kumo_core::sendbird::{MessageQuery, SbEvent};
use kumo_core::space::{SpaceListener, SpaceSession, SpaceSessionParams, SpaceUpdate};
use kumo_core::ws::{ClientOp, Command, JoinData, Position};
use kumo_core::{Auth, KumoApi, KumoConfig, MemorySessionStore, Platform};
use kumo_fake::{Fake, LOGIN_TOKEN, World};

const WAIT: Duration = Duration::from_secs(5);

struct Clients {
    config: KumoConfig,
    http: reqwest::Client,
    auth: Arc<Auth>,
    api: KumoApi,
}

async fn signed_in(fake: &Fake) -> Clients {
    let config = KumoConfig::backend(&fake.url()).expect("http url");
    let http = reqwest::Client::new();
    let auth = Arc::new(Auth::new(
        config.firebase_auth(http.clone()),
        Arc::new(MemorySessionStore::default()),
    ));
    let session = auth
        .sign_in_with_custom_token(&config.firebase_api_key, LOGIN_TOKEN)
        .await
        .expect("custom token sign-in");
    assert_eq!(session.uid, "u-me");
    let api = KumoApi::new(http.clone(), config.api_base_url.clone(), auth.clone());
    Clients {
        config,
        http,
        auth,
        api,
    }
}

#[tokio::test]
async fn signs_in_and_lists_the_space() {
    let fake = Fake::start(World::default()).await.unwrap();
    let c = signed_in(&fake).await;
    let spaces = c.api.self_spaces().await.unwrap();
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0]["name"], "e2e-office");
    assert_eq!(
        c.api.default_space().await.unwrap().as_deref(),
        Some("e2e-office")
    );
    assert_eq!(c.api.user_roles("e2e-office").await.unwrap().len(), 5);
    c.auth.refreshed_id_token().await.unwrap();
    c.api.self_spaces().await.unwrap();
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[tokio::test]
async fn a_wrong_token_or_password_is_refused() {
    let fake = Fake::start(World::default()).await.unwrap();
    let config = KumoConfig::backend(&fake.url()).unwrap();
    let auth = Auth::new(
        config.firebase_auth(reqwest::Client::new()),
        Arc::new(MemorySessionStore::default()),
    );
    assert!(
        auth.sign_in_with_custom_token(&config.firebase_api_key, "nope")
            .await
            .is_err()
    );
    let wrong = kumo_core::PasswordCredentials {
        api_key: &config.firebase_api_key,
        email: "test@e2e.invalid",
        password: "wrong",
    };
    assert!(auth.sign_in_with_password(wrong).await.is_err());
    let right = kumo_core::PasswordCredentials {
        api_key: &config.firebase_api_key,
        email: "test@e2e.invalid",
        password: "e2e-password",
    };
    assert_eq!(auth.sign_in_with_password(right).await.unwrap().uid, "u-me");
}

#[derive(Default)]
struct Heard(Mutex<Vec<SpaceUpdate>>);

impl SpaceListener for Heard {
    fn on_space(&self, update: SpaceUpdate) {
        self.0.lock().unwrap().push(update);
    }
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_office_shows_floors_people_and_moves() {
    let fake = Fake::start(World::default()).await.unwrap();
    let c = signed_in(&fake).await;
    let session = SpaceSession::start(SpaceSessionParams {
        auth: c.auth.clone(),
        config: c.config.clone(),
        space_name: "e2e-office".into(),
        platform: Platform::Web,
        time_zone: "UTC".into(),
        listener: Arc::new(Heard::default()),
        invite_token: None,
        guest_name: None,
    });
    until("the census", || session.snapshot().people.len() == 5).await;
    assert_eq!(session.snapshot().map.floors.len(), 2);

    session.send(ClientOp::Join(JoinData {
        room_name: Some("main".into()),
        destination: Some(Position::new(1200.0, 800.0).unwrap()),
        ..JoinData::default()
    }));
    until("on the Main Floor", || {
        session.snapshot().self_floor_id.as_deref() == Some("main")
    })
    .await;
    assert_eq!(fake.world(|w| w.me.floor.clone()).as_deref(), Some("main"));

    session.send(ClientOp::Command(Command::NavigateToZone {
        zone_id: "oak".into(),
    }));
    until("in Oak Room", || {
        session.snapshot().self_zone_id.as_deref() == Some("oak")
    })
    .await;

    fake.move_person("amy", None, 1100.0, 1200.0);
    until("Amy in the Lounge", || {
        session.snapshot().people["amy"].zone_id.as_deref() == Some("lounge")
    })
    .await;
    fake.set_status("bob", "away", "lunch");
    until("Bob away", || {
        let s = session.snapshot();
        s.people["bob"].availability == "away" && s.people["bob"].status_message == "lunch"
    })
    .await;
    fake.leave("cleo");
    until("Cleo gone", || {
        !session.snapshot().people.contains_key("cleo")
    })
    .await;

    session.send(ClientOp::SetUserStatus(kumo_core::ws::UserStatusChange {
        availability: kumo_core::ws::Availability::Focusing,
        message: "deep work".into(),
        set_by: None,
    }));
    assert!(
        fake.wait_for(WAIT, |f| f.world(|w| w.me.availability == "focusing"))
            .await
    );
    until("focusing", || {
        session.snapshot().me().map(|p| p.availability.as_str()) == Some("focusing")
    })
    .await;
    session.stop();
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}

#[tokio::test]
async fn chat_lists_reads_sends_and_hears() {
    let fake = Fake::start(World::default()).await.unwrap();
    let c = signed_in(&fake).await;
    let transport = SendbirdTransport::new(c.api.clone(), &c.config, c.http.clone());
    let mut conn = transport
        .connect("e2e-office")
        .await
        .expect("chat connects");
    assert_eq!(conn.login.self_id, "u-me");
    assert_eq!(conn.login.unread.len(), 1, "Amy's last message is unread");

    let channels = conn.link.channels().await.unwrap();
    assert_eq!(channels.len(), 2);
    let dm = fake.world(|w| w.dm_url("u-amy"));
    let history = conn
        .link
        .messages(&dm, &MessageQuery::latest(20))
        .await
        .unwrap();
    let texts: Vec<_> = history.iter().map(|m| m.message.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Morning! Did you see the release notes?",
            "Not yet, reading now",
            "Ping me when you're done"
        ]
    );

    let sent = conn
        .link
        .send_message(&dm, "Done, looks good", "rq-test-1", None, None)
        .await
        .unwrap();
    assert!(sent.id() > 0);
    assert_eq!(
        fake.world(|w| w
            .channel(&dm)
            .unwrap()
            .messages
            .last()
            .unwrap()
            .text
            .clone()),
        "Done, looks good"
    );

    conn.link
        .send_message(&dm, "one more thing", "rq-test-2", Some(sent.id()), None)
        .await
        .unwrap();
    conn.link.react(&dm, sent.id(), "👍", true).await.unwrap();
    let parent = fake.world(|w| {
        w.channel(&dm)
            .unwrap()
            .messages
            .iter()
            .find(|m| m.id == sent.id())
            .cloned()
            .unwrap()
    });
    assert_eq!(parent.reactions["👍"], ["u-me"]);
    let replies = conn
        .link
        .thread_replies(&dm, sent.id(), &MessageQuery::after(0, 20))
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);

    conn.link.mark_read(&dm, true).await.unwrap();
    assert!(fake.world(|w| w.unread(w.channel(&dm).unwrap())) == 0);

    fake.send_message(&dm, "amy", "Great, shipping it");
    let heard = tokio::time::timeout(WAIT, async {
        while let Some(event) = conn.events.recv().await {
            if let SbEvent::Message(m) = event {
                return m;
            }
        }
        panic!("chat socket closed");
    })
    .await
    .expect("a live message");
    assert_eq!(heard.message, "Great, shipping it");
    assert_eq!(heard.sender_id(), Some("u-amy"));
    assert!(fake.unhandled().is_empty(), "{:?}", fake.unhandled());
}
