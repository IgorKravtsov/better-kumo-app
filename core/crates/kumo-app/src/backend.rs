//! Everything that talks to Kumospace, on its own tokio runtime. The UI calls in with plain
//! methods (or `run` for async work) and hears back through `events()`.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use iced::futures::Stream;
use kumo_core::chat::{
    ChatEngine, ChatEngineDeps, ChatEvent, ChatListener, ChatStore, SendbirdTransport,
};
use kumo_core::http::build_http_client;
use kumo_core::platform::MaybeSend;
use kumo_core::space::{SpaceListener, SpaceSession, SpaceSessionParams, SpaceState, SpaceUpdate};
use kumo_core::{Auth, AuthSession, PasswordCredentials};
use kumo_core::{ClientOp, KumoApi, KumoConfig, Platform};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::settings::SpaceRef;

pub const BROWSER_LOGIN_URL: &str = "https://www.kumospace.com/auth/redirect/desktop";
const LOGIN_LINK_PREFIX: &str = "kumospace://login";

#[derive(Debug, Clone)]
pub enum Event {
    Chat(ChatEvent),
    Space(SpaceUpdate),
    /// The office changed; take a fresh `space_snapshot`. Coalesced: at most one is queued.
    SpaceChanged,
    /// The call changed; read `calls.view()`.
    #[cfg_attr(not(feature = "daily"), allow(dead_code))]
    CallChanged,
    /// Something in the call the user should hear about (no camera, no permission).
    #[cfg_attr(not(feature = "calls"), allow(dead_code))]
    CallProblem(String),
    /// A cloud recording in the call started, stopped or failed.
    #[cfg_attr(not(feature = "daily"), allow(dead_code))]
    Recording(crate::present::RecordingNews),
    /// A Broadcast viewer's news (`key` as in `crate::broadcast::Wanted`).
    #[cfg_attr(not(feature = "calls"), allow(dead_code))]
    Broadcast {
        key: String,
        /// The Agora client it comes from (see `crate::broadcast::Overlay::on_event`).
        generation: u64,
        event: crate::broadcast::ViewerEvent,
    },
}

static EVENTS: Mutex<Option<UnboundedReceiver<Event>>> = Mutex::new(None);

/// The single stream of backend events, for `Subscription::run`.
pub fn events() -> impl Stream<Item = Event> {
    let rx = EVENTS.lock().ok().and_then(|mut r| r.take());
    iced::futures::stream::unfold(rx, |rx| async move {
        let mut rx = rx?;
        let event = rx.recv().await?;
        Some((event, Some(rx)))
    })
}

/// Where the session is saved: a file natively, web storage in the browser.
#[cfg(not(target_arch = "wasm32"))]
fn session_store(data_dir: &std::path::Path) -> kumo_core::FileSessionStore {
    kumo_core::FileSessionStore::new(data_dir.join("session.json"))
}
#[cfg(target_arch = "wasm32")]
fn session_store(_: &std::path::Path) -> kumo_core::LocalStorageSessionStore {
    kumo_core::LocalStorageSessionStore::new("kumo.session")
}

/// What `Backend::enter` returns: tokio's guard natively, nothing in the browser.
#[cfg(not(target_arch = "wasm32"))]
type Entered<'a> = tokio::runtime::EnterGuard<'a>;
#[cfg(target_arch = "wasm32")]
type Entered<'a> = std::marker::PhantomData<&'a ()>;

pub struct Backend {
    /// Natively the network runs on its own runtime; the browser has the page's event loop.
    #[cfg(not(target_arch = "wasm32"))]
    rt: tokio::runtime::Runtime,
    pub config: KumoConfig,
    pub http: reqwest::Client,
    pub auth: Arc<Auth>,
    pub api: KumoApi,
    pub data_dir: PathBuf,
    tx: UnboundedSender<Event>,
    space_dirty: Arc<AtomicBool>,
    chat: Mutex<Option<(String, ChatEngine)>>,
    space: Mutex<Option<SpaceSession>>,
    demo: Mutex<Option<SpaceState>>,
    /// Better Kumo's Relay, running in this process.
    pub bundled: Arc<crate::bundled::Bundled>,
    /// Nearby Chat as the phone's Desktop screen shows it.
    pub nearby: Arc<crate::bridge::NearbyLog>,
    /// The Floor's call (see `calls`).
    pub calls: Arc<crate::calls::Calls>,
    /// GIF search for the composer, with the official app's Giphy key.
    pub giphy: Arc<kumo_core::chat::gifs::Giphy>,
    /// Moves the phone's Desktop screen sent through the bridge: yours, though no UI handler
    /// saw them.
    pub remote_moves: std::sync::atomic::AtomicU64,
}

impl Backend {
    pub fn new(data_dir: PathBuf) -> Result<Arc<Self>, String> {
        #[cfg(not(target_arch = "wasm32"))]
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("kumo-net")
            .build()
            .map_err(|e| e.to_string())?;
        let config = KumoConfig::from_env();
        let http = build_http_client().map_err(|e| e.to_string())?;
        let store = session_store(&data_dir);
        let auth = Arc::new(Auth::new(
            config.firebase_auth(http.clone()),
            Arc::new(store),
        ));
        let api = KumoApi::new(http.clone(), config.api_base_url.clone(), auth.clone());
        let (tx, rx) = unbounded_channel();
        if let Ok(mut slot) = EVENTS.lock() {
            *slot = Some(rx);
        }
        let giphy = Arc::new(kumo_core::chat::gifs::giphy(http.clone()));
        Ok(Arc::new(Self {
            #[cfg(not(target_arch = "wasm32"))]
            rt,
            config,
            http,
            auth,
            api,
            data_dir,
            tx,
            space_dirty: Arc::new(AtomicBool::new(false)),
            chat: Mutex::new(None),
            space: Mutex::new(None),
            demo: Mutex::new(None),
            bundled: Arc::new(crate::bundled::Bundled::default()),
            nearby: Arc::new(crate::bridge::NearbyLog::default()),
            calls: Arc::default(),
            giphy,
            remote_moves: Default::default(),
        }))
    }

    /// Runs `fut` on the backend runtime; the returned future can be awaited anywhere.
    pub fn run<F, T>(
        &self,
        fut: F,
    ) -> impl Future<Output = Result<T, String>> + MaybeSend + 'static + use<F, T>
    where
        F: Future<Output = Result<T, String>> + MaybeSend + 'static,
        T: MaybeSend + 'static,
    {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let handle = self.rt.spawn(fut);
            async move { handle.await.map_err(|e| e.to_string())? }
        }
        // The browser: the UI's executor is the page's event loop already.
        #[cfg(target_arch = "wasm32")]
        {
            fut
        }
    }

    /// Enters the backend runtime, for code that spawns tasks (a no-op in the browser).
    pub(crate) fn enter(&self) -> Entered<'_> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.rt.enter()
        }
        #[cfg(target_arch = "wasm32")]
        {
            std::marker::PhantomData
        }
    }

    #[cfg_attr(not(feature = "daily"), allow(dead_code))]
    pub fn runtime(&self) -> kumo_core::platform::Runtime {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.handle()
        }
        #[cfg(target_arch = "wasm32")]
        {
            kumo_core::platform::Runtime::current()
        }
    }

    #[cfg_attr(not(feature = "calls"), allow(dead_code))]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt.handle().clone()
    }

    pub fn notify(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    pub fn session(&self) -> Option<AuthSession> {
        self.auth.session_snapshot()
    }

    /// A session saved by `kumo-cli` / Better Kumo on this computer, offered as a one-click
    /// sign-in.
    pub fn importable_session() -> Option<AuthSession> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use kumo_core::FileSessionStore;
            use kumo_core::SessionStore;
            FileSessionStore::new(FileSessionStore::default_path()).load()
        }
        // A page cannot read another program's files.
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    pub fn sign_in_with_password(
        self: &Arc<Self>,
        email: String,
        password: String,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let auth = self.auth.clone();
        let key = self.config.firebase_api_key.clone();
        self.run(async move {
            auth.sign_in_with_password(PasswordCredentials {
                api_key: &key,
                email: email.trim(),
                password: &password,
            })
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
        })
    }

    pub fn sign_in_with_link(
        self: &Arc<Self>,
        link: String,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let auth = self.auth.clone();
        let key = self.config.firebase_api_key.clone();
        self.run(async move {
            let token = login_token(&link).ok_or("That is not a Kumospace sign-in link")?;
            auth.sign_in_with_custom_token(&key, &token)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    pub fn import_session(
        self: &Arc<Self>,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let auth = self.auth.clone();
        self.run(async move {
            let session = Self::importable_session().ok_or("No saved session found")?;
            auth.set_session(session).await.map_err(|e| e.to_string())?;
            // Proves the session still works (and refreshes it) before we show the office.
            auth.refreshed_id_token().await.map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn spaces(
        self: &Arc<Self>,
    ) -> impl Future<Output = Result<(Vec<SpaceRef>, Option<String>), String>>
    + MaybeSend
    + 'static
    + use<> {
        let api = self.api.clone();
        self.run(async move {
            let list = api.self_spaces().await.map_err(|e| e.to_string())?;
            let default = api.default_space().await.ok().flatten();
            Ok((
                list.iter().filter_map(SpaceRef::from_json).collect(),
                default,
            ))
        })
    }

    /// Starts chat and the office connection for `space`, replacing any running ones.
    pub fn start(&self, space: &SpaceRef) -> Result<(), String> {
        self.stop();
        let session = self.session().ok_or("Not signed in")?;
        let _rt = self.enter();
        let engine = self.engine_for(&session.uid)?;
        engine.start(&space.name, &space.uid);
        let session = SpaceSession::start(SpaceSessionParams {
            auth: self.auth.clone(),
            config: self.config.clone(),
            space_name: space.name.clone(),
            platform: Platform::Web,
            time_zone: iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into()),
            listener: Arc::new(SpaceBridge {
                tx: self.tx.clone(),
                dirty: self.space_dirty.clone(),
                nearby: self.nearby.clone(),
                calls: Arc::downgrade(&self.calls),
            }),
            invite_token: space.guest.as_ref().and_then(|g| g.invite_token.clone()),
            guest_name: space.guest.as_ref().and_then(|g| g.name.clone()),
        });
        if let Ok(mut slot) = self.space.lock() {
            *slot = Some(session);
        }
        Ok(())
    }

    fn engine_for(&self, uid: &str) -> Result<ChatEngine, String> {
        let mut slot = self.chat.lock().map_err(|_| "poisoned")?;
        if let Some((owner, engine)) = slot.as_ref()
            && owner == uid
        {
            return Ok(engine.clone());
        }
        // The browser keeps the cache in memory (SQLite compiled to wasm); a reload syncs again.
        #[cfg(not(target_arch = "wasm32"))]
        let store = {
            std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
            ChatStore::open(&self.data_dir.join(format!("chat-{uid}.db")))
        };
        #[cfg(target_arch = "wasm32")]
        let store = ChatStore::in_memory();
        let store = store.map_err(|e| e.to_string())?;
        let engine = ChatEngine::new(ChatEngineDeps {
            transport: Arc::new(SendbirdTransport::new(
                self.api.clone(),
                &self.config,
                self.http.clone(),
            )),
            store: Arc::new(store),
            listener: Arc::new(ChatBridge(self.tx.clone())),
        });
        *slot = Some((uid.to_string(), engine.clone()));
        Ok(engine)
    }

    pub fn stop(&self) {
        let _rt = self.enter();
        // Its phones must not reach whoever signs in or whichever space opens next.
        self.bundled.stop();
        self.calls.leave();
        self.calls.stop_broadcasts();
        if let Some(space) = self.space.lock().ok().and_then(|mut s| s.take()) {
            space.stop();
        }
        if let Ok(chat) = self.chat.lock()
            && let Some((_, engine)) = chat.as_ref()
        {
            engine.stop();
        }
    }

    /// Stops the bundled Relay only (Better Kumo takes the phones and agents over).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn stop_relay(&self) {
        let _rt = self.enter();
        self.bundled.stop();
    }

    pub fn sign_out(
        self: &Arc<Self>,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        self.stop();
        if let Some((_, engine)) = self.chat.lock().ok().and_then(|mut c| c.take()) {
            let _ = engine.store().clear();
        }
        let auth = self.auth.clone();
        self.run(async move { auth.sign_out().await.map_err(|e| e.to_string()) })
    }

    /// Starts Better Kumo's Relay in this process (phones, AI agents, webhooks), set up from
    /// this session on first use. Errors are kept for Settings to show.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_relay(self: &Arc<Self>, space: &SpaceRef) {
        let Some(session) = self.session() else {
            return;
        };
        if self.bundled.runs_for(&space.name, &session.uid) {
            return;
        }
        self.bundled.stop();
        if self.config.is_test_backend() {
            // A test server's office: phones and AI agents would reach it, and the Relay's
            // port and relay.toml belong to the user's own Better Kumo.
            return;
        }
        if session.is_anonymous() {
            // It would sign the Relay in as the guest and keep that for later launches.
            self.bundled
                .set_error("Phones and AI agents are not available to guests.".into());
            return;
        }
        let path = crate::bundled::relay_config_path();
        let bundled = self.bundled.clone();
        let space = space.name.clone();
        let owner = crate::bridge::RelayOwner {
            space: space.clone(),
            uid: session.uid.clone(),
        };
        let page: Arc<dyn kumo_relay::desktop::DevTools> = Arc::new(crate::bridge::KumoPage::new(
            Arc::downgrade(self),
            owner.clone(),
        ));
        // Meetings record Kumo's own call; without calls there is none to record.
        let meetings: Option<Arc<dyn kumo_relay::MeetingPage>> =
            crate::calls::AVAILABLE.then(|| {
                Arc::new(crate::meetings::KumoMeetings::new(
                    Arc::downgrade(self),
                    owner,
                )) as Arc<dyn kumo_relay::MeetingPage>
            });
        let previous = self.bundled.take_stopping();
        let generation = self.bundled.next_generation();
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let (owner_space, uid) = (space.clone(), session.uid.clone());
        let task = self.rt.spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            if let Err(e) = kumo_relay::setup_from_session(&path, session, &space).await {
                bundled.run_failed(generation, format!("{e:#}"));
                return;
            }
            // Stopped during setup (network, seconds): do not start for the old account at all.
            if !matches!(
                stopped.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ) {
                return;
            }
            let ready = bundled.clone();
            let done = bundled.clone();
            if let Err(e) = kumo_relay::run_with_page(
                &path,
                async move {
                    let _ = stopped.await;
                },
                move |r| ready.set_relay(generation, r),
                page,
                meetings,
            )
            .await
            {
                bundled.run_failed(generation, format!("{e:#}"));
            }
            done.clear_relay(generation);
        });
        self.bundled.started(crate::bundled::Run {
            space: owner_space,
            uid,
            stop,
            task,
        });
    }

    /// Better Kumo's Relay is a local server: not in the browser.
    #[cfg(target_arch = "wasm32")]
    pub fn start_relay(self: &Arc<Self>, _: &SpaceRef) {}

    pub fn chat(&self) -> Option<ChatEngine> {
        self.chat.lock().ok()?.as_ref().map(|(_, e)| e.clone())
    }

    /// Calls `f` with the chat engine inside the runtime (engine calls may spawn tasks).
    pub fn with_chat<T>(&self, f: impl FnOnce(&ChatEngine) -> T) -> Option<T> {
        let engine = self.chat()?;
        let _rt = self.enter();
        Some(f(&engine))
    }

    pub fn space_snapshot(&self) -> Option<SpaceState> {
        self.space_dirty.store(false, Ordering::SeqCst);
        if let Some(demo) = self.demo.lock().ok()?.clone() {
            return Some(demo);
        }
        self.space.lock().ok()?.as_ref().map(SpaceSession::snapshot)
    }

    /// Shows an offline Floor (see `demo`) instead of connecting.
    pub fn start_demo(&self, state: SpaceState) {
        if let Ok(mut d) = self.demo.lock() {
            *d = Some(state);
        }
        let _ = self.tx.send(Event::SpaceChanged);
    }

    /// The office as it is, without taking the UI's "changed" notice.
    pub fn space_snapshot_quiet(&self) -> Option<SpaceState> {
        if let Some(demo) = self.demo.lock().ok()?.clone() {
            return Some(demo);
        }
        self.space.lock().ok()?.as_ref().map(SpaceSession::snapshot)
    }

    /// The offline demo Floor is showing: account actions answer without the network.
    pub fn is_demo(&self) -> bool {
        self.demo.lock().is_ok_and(|d| d.is_some())
    }

    /// Changes the demo Floor as the server would after an account action.
    pub fn demo_edit(&self, f: impl FnOnce(&mut SpaceState)) {
        if let Ok(mut demo) = self.demo.lock()
            && let Some(state) = demo.as_mut()
        {
            f(state);
            let _ = self.tx.send(Event::SpaceChanged);
        }
    }

    /// Saves the name (when it changed) and this space's profile fields.
    pub fn save_profile(
        &self,
        space: String,
        name: Option<String>,
        profile: kumo_core::profile::UserProfile,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok(());
            }
            if let Some(name) = &name {
                api.update_display_name(name)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            api.update_profile(&space, &profile)
                .await
                .map_err(|e| e.to_string())
        })
    }

    /// Uploads a cropped photo and makes it the account's picture; answers its URL.
    pub fn upload_avatar(
        &self,
        jpeg: Vec<u8>,
    ) -> impl Future<Output = Result<String, String>> + MaybeSend + 'static + use<> {
        let auth = self.auth.clone();
        let http = self.http.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok(String::new());
            }
            let token = auth.id_token().await.map_err(|e| e.to_string())?;
            let uid = auth.uid().await.map_err(|e| e.to_string())?;
            let url = kumo_core::profile::upload_avatar(&http, &token, &uid, jpeg)
                .await
                .map_err(|e| e.to_string())?;
            auth.update_photo_url(&url)
                .await
                .map_err(|e| e.to_string())?;
            Ok(url)
        })
    }

    /// Today's events of the calendar connected on kumospace.com; `None` when none is.
    pub fn calendar_today(
        &self,
    ) -> impl Future<Output = Result<Option<Vec<serde_json::Value>>, String>> + MaybeSend + 'static + use<>
    {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok(Some(crate::demo::calendar_events()));
            }
            let now = jiff::Zoned::now();
            let (start, end) = kumo_core::calendar::day_bounds(now.date(), now.time_zone())
                .ok_or("Could not work out today's dates")?;
            api.calendar_events(&start, &end)
                .await
                .map_err(|e| e.to_string())
        })
    }

    /// `userRoles`' `spaceMetadata.timeZone`, by uid. Paged apart from the chat directory, which
    /// keeps its own store and refreshes on every channel sync.
    pub fn member_time_zones(
        &self,
        space: String,
    ) -> impl Future<Output = Result<std::collections::HashMap<String, jiff::tz::TimeZone>, String>>
    + MaybeSend
    + 'static
    + use<> {
        let api = self.api.clone();
        let demo = self
            .is_demo()
            .then(|| self.space_snapshot_quiet())
            .flatten();
        self.run(async move {
            if let Some(state) = demo {
                return Ok(crate::demo::time_zones(&state));
            }
            let roles = api.user_roles(&space).await.map_err(|e| e.to_string())?;
            Ok(kumo_core::profile::member_time_zones(&roles))
        })
    }

    pub fn invite(
        &self,
        space: String,
        emails: Vec<String>,
        used_csv: bool,
    ) -> impl Future<Output = Result<usize, String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if !demo {
                api.invite_by_email(&space, &emails, used_csv)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok(emails.len())
        })
    }

    /// The space's finished recordings (`GET /v1/recordings/spaces/{space}`).
    pub fn recordings(
        &self,
        space: String,
    ) -> impl Future<Output = Result<Vec<kumo_core::recording::Recording>, String>>
    + MaybeSend
    + 'static
    + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok(crate::demo::recordings());
            }
            api.recordings(&space).await.map_err(|e| e.to_string())
        })
    }

    /// A download link for a recording, good for a few seconds.
    pub fn recording_link(
        &self,
        id: String,
    ) -> impl Future<Output = Result<String, String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Err("The demo has no recordings to download".into());
            }
            api.recording_link(&id).await.map_err(|e| e.to_string())
        })
    }

    /// `POST /v1/recordings`: the recording you started, once Daily gave it an id.
    pub fn register_recording(
        &self,
        body: serde_json::Value,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        self.run(async move {
            api.register_recording(&body)
                .await
                .map_err(|e| e.to_string())
        })
    }

    /// `POST /v1/recordings/{id}/stop`.
    pub fn stop_recording(
        &self,
        id: String,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        self.run(async move { api.stop_recording(&id).await.map_err(|e| e.to_string()) })
    }

    /// Where an invite link leads, signing in as a guest first when nobody is signed in:
    /// the space, with the invitation and the guest's name for the socket.
    pub fn resolve_invite(
        self: &Arc<Self>,
        link: String,
        name: String,
    ) -> impl Future<Output = Result<SpaceRef, String>> + MaybeSend + 'static + use<> {
        use kumo_core::invite::{self, InviteLink};
        let auth = self.auth.clone();
        let api = self.api.clone();
        let key = self.config.firebase_api_key.clone();
        self.run(async move {
            let parsed = invite::parse_link(&link).ok_or("That is not a Kumospace invite link")?;
            if auth.session().await.is_none() {
                auth.sign_in_anonymously(&key)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            let (first, last) = name.trim().split_once(' ').unwrap_or((name.trim(), ""));
            let mut guest = crate::settings::GuestJoin {
                name: invite::guest_name(first, last),
                ..Default::default()
            };
            let space_name = match parsed {
                InviteLink::Invitation { id } => {
                    let inv = api.invitation(&id).await.map_err(|e| e.to_string())?;
                    let now = web_time::SystemTime::now()
                        .duration_since(web_time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as f64)
                        .unwrap_or_default();
                    if inv.expired(now) {
                        return Err(
                            "This link is no longer active. Please ask a Member of this \
                                    Space for a new invite to join the Space."
                                .into(),
                        );
                    }
                    guest.invite_token = Some(if inv.id.is_empty() { id } else { inv.id });
                    guest.floor_id = inv.room_id;
                    guest.zone_id = inv.zone_id;
                    inv.space_name
                }
                InviteLink::Space {
                    space_name,
                    floor_id,
                    zone_id,
                    first_name,
                    last_name,
                } => {
                    guest.floor_id = floor_id;
                    guest.zone_id = zone_id;
                    if guest.name.is_none() {
                        guest.name = invite::guest_name(
                            first_name.as_deref().unwrap_or_default(),
                            last_name.as_deref().unwrap_or_default(),
                        );
                    }
                    space_name
                }
            };
            // Guests read the space with the invitation (`inviteToken` header on the web).
            let space = api.space(&space_name).await.ok();
            let mut space = space
                .as_ref()
                .and_then(SpaceRef::from_json)
                .unwrap_or(SpaceRef {
                    display_name: space_name.clone(),
                    uid: String::new(),
                    name: space_name,
                    guest: None,
                });
            space.guest = Some(guest);
            Ok(space)
        })
    }

    pub fn invite_link(
        &self,
        body: serde_json::Value,
    ) -> impl Future<Output = Result<String, String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok("https://www.kumospace.com/invite/demo-link".into());
            }
            api.create_invitation(&body)
                .await
                .map_err(|e| e.to_string())
        })
    }

    pub fn save_space(
        &self,
        space: String,
        body: serde_json::Value,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = self.is_demo();
        self.run(async move {
            if demo {
                return Ok(());
            }
            api.update_space(&space, &body)
                .await
                .map_err(|e| e.to_string())
        })
    }

    /// Build mode's catalogs. The demo offers what is already on its Floor, and two plain
    /// rooms.
    pub fn build_catalogs(
        &self,
    ) -> impl Future<Output = Result<crate::build::Catalogs, String>> + MaybeSend + 'static + use<>
    {
        use kumo_core::Catalog;
        use kumo_core::space::build::{
            StockBackground, StockFurniture, StockWall, StockZone, VariantGroup,
        };
        let api = self.api.clone();
        let demo = self.space_snapshot_quiet().filter(|_| self.is_demo());
        self.run(async move {
            if let Some(state) = demo {
                return Ok(crate::demo::catalogs(&state));
            }
            // Drafts are Kumospace staff's unfinished items (`includeDraft` is never sent).
            let live = |v: &&serde_json::Value| v["isDraft"].as_bool() != Some(true);
            let furniture = api
                .stock_catalog(Catalog::Furniture)
                .await
                .map_err(|e| e.to_string())?;
            // Rooms and walls are for Floor managers: furniture still works without them.
            let optional = async |c: Catalog| {
                api.stock_catalog(c).await.unwrap_or_else(|e| {
                    eprintln!("build: the {c:?} catalog did not load: {e}");
                    Vec::new()
                })
            };
            let groups = optional(Catalog::VariantGroups).await;
            let zones = optional(Catalog::Zones).await;
            let walls = optional(Catalog::Walls).await;
            let floorings = optional(Catalog::Backgrounds).await;
            let mut floorings: Vec<StockBackground> = floorings
                .iter()
                .filter(live)
                .filter_map(StockBackground::parse)
                .collect();
            kumo_core::space::build::sort_floorings(&mut floorings);
            Ok(crate::build::Catalogs {
                furniture: furniture
                    .iter()
                    .filter(live)
                    .filter_map(StockFurniture::parse)
                    .collect(),
                groups: groups
                    .iter()
                    .filter(live)
                    .filter_map(VariantGroup::parse)
                    .collect(),
                floorings,
                zones: zones
                    .iter()
                    .filter(live)
                    .filter_map(StockZone::parse)
                    .collect(),
                walls: walls
                    .iter()
                    .filter(live)
                    .filter_map(StockWall::parse)
                    .collect(),
            })
        })
    }

    /// A furniture edit; answers the new item's id for a creation. The demo applies it to
    /// its own Floor.
    pub fn edit_furniture(
        &self,
        space: String,
        floor: String,
        req: kumo_core::space::build::FurnitureRequest,
        catalog: Arc<Vec<kumo_core::space::build::StockFurniture>>,
    ) -> impl Future<Output = Result<Option<String>, String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = if self.is_demo() {
            let id = crate::demo::new_id();
            let mut answer = None;
            self.demo_edit(|s| {
                answer = kumo_core::space::build::apply_local(&mut s.map, &catalog, &req, &id);
            });
            Some(answer.ok_or_else(|| "That item is gone".to_string()))
        } else {
            None
        };
        self.run(async move {
            if let Some(answer) = demo {
                return answer.map(Some);
            }
            api.furniture(&space, &floor, &req)
                .await
                .map_err(|e| e.to_string())
        })
    }

    pub fn edit_zone(
        &self,
        space: String,
        floor: String,
        req: kumo_core::space::build::ZoneRequest,
        templates: Arc<Vec<kumo_core::space::build::StockZone>>,
    ) -> impl Future<Output = Result<(), String>> + MaybeSend + 'static + use<> {
        let api = self.api.clone();
        let demo = if self.is_demo() {
            let id = crate::demo::new_id();
            let mut done = false;
            self.demo_edit(|s| {
                done = kumo_core::space::build::apply_zone_local(&mut s.map, &templates, &req, &id);
                if done {
                    s.apply(kumo_core::ServerOp::Zones(serde_json::json!({})));
                }
            });
            Some(if done {
                Ok(())
            } else {
                Err("The demo cannot do that".to_string())
            })
        } else {
            None
        };
        self.run(async move {
            if let Some(answer) = demo {
                return answer;
            }
            api.zone(&space, &floor, &req)
                .await
                .map_err(|e| e.to_string())
        })
    }

    pub fn space_connected(&self) -> bool {
        self.space_snapshot_quiet().is_some_and(|s| s.connected)
    }

    pub fn space_name(&self) -> Option<String> {
        Some(self.space.lock().ok()?.as_ref()?.space_name().to_string())
    }

    /// The raw Office frames from now on, for the Relay's Desktop bridge.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn tap_office(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<String>> {
        Some(self.space.lock().ok()?.as_ref()?.tap_frames())
    }

    pub fn send(&self, op: ClientOp) {
        if let Ok(mut demo) = self.demo.lock()
            && let Some(state) = demo.as_mut()
        {
            if crate::demo::echo(state, &op) {
                let _ = self.tx.send(Event::SpaceChanged);
            }
            for update in crate::demo::reply(state, &op) {
                let _ = self.tx.send(Event::Space(update));
            }
            return;
        }
        if let Ok(space) = self.space.lock()
            && let Some(s) = space.as_ref()
        {
            s.send(op);
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.stop();
    }
}

struct ChatBridge(UnboundedSender<Event>);

impl ChatListener for ChatBridge {
    fn on_event(&self, event: ChatEvent) {
        let _ = self.0.send(Event::Chat(event));
    }
}

struct SpaceBridge {
    tx: UnboundedSender<Event>,
    dirty: Arc<AtomicBool>,
    nearby: Arc<crate::bridge::NearbyLog>,
    calls: std::sync::Weak<crate::calls::Calls>,
}

impl SpaceListener for SpaceBridge {
    fn on_space(&self, update: SpaceUpdate) {
        if matches!(update, SpaceUpdate::Changed | SpaceUpdate::Call(_))
            && let Some(calls) = self.calls.upgrade()
        {
            calls.office_changed();
        }
        match update {
            SpaceUpdate::Changed => {
                if !self.dirty.swap(true, Ordering::SeqCst) {
                    let _ = self.tx.send(Event::SpaceChanged);
                }
            }
            other => {
                if let SpaceUpdate::SessionMessage {
                    chat,
                    sender_id,
                    sender_name,
                    text,
                } = &other
                {
                    self.nearby
                        .record(*chat, sender_id, sender_name.as_deref(), text, None);
                }
                let _ = self.tx.send(Event::Space(other));
            }
        }
    }
}

/// `kumospace://login?token=…`, or a bare token.
pub fn login_token(link: &str) -> Option<String> {
    let trimmed = link.trim();
    if !trimmed.starts_with(LOGIN_LINK_PREFIX) {
        return (!trimmed.is_empty() && !trimmed.contains("://") && !trimmed.contains(' '))
            .then(|| trimmed.to_string());
    }
    url::Url::parse(trimmed)
        .ok()?
        .query_pairs()
        .find(|(k, _)| k == "token")
        .map(|(_, v)| v.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sign_in_links() {
        assert_eq!(
            login_token("kumospace://login?token=abc.def&linkedPath=/x").as_deref(),
            Some("abc.def")
        );
        assert_eq!(login_token("  raw.token ").as_deref(), Some("raw.token"));
        assert_eq!(login_token("https://evil.example/x"), None);
        assert_eq!(login_token("two words"), None);
        assert_eq!(login_token(""), None);
    }
}
