// The browser runs one thread: Arcs of non-Send values are fine there.
#![cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]

pub mod admin;
pub mod api;
pub mod app_session;
pub mod calendar;
pub mod call;
pub mod channel;
pub mod chat;
pub mod client;
pub mod config;
pub mod desktop;
pub mod error;
pub mod events;
pub mod http;
pub mod invite;
pub mod profile;
pub mod recording;
#[cfg(not(target_arch = "wasm32"))]
pub mod session_file;
pub mod space;
pub mod web_app;
pub mod web_session;
pub mod ws;

pub use api::{
    ApiError, ApiErrorReason, Catalog, Endpoint, HttpMethod, Paginated, PaginationMetadata,
};
pub use channel::{ChannelKind, ChannelUrl};
pub use client::{ChatConfig, ChatConfigChannel, KumoApi};
pub use config::KumoConfig;
pub use error::{CoreError, Result};
pub use firebase_auth_client::{
    Auth, AuthSession, FirebaseAuth, MemorySessionStore, PasswordCredentials, SessionStore,
};
/// The platform shim (native-web-rt): tasks, timers, the clock and WebSockets.
pub use native_web_rt as platform;
/// The Sendbird client Kumo's chat is built on; its types are in the chat engine's API.
pub use sendbird_chat as sendbird;
#[cfg(not(target_arch = "wasm32"))]
pub use session_file::FileSessionStore;
pub use space::{SpaceConnection, SpaceEvent};
#[cfg(target_arch = "wasm32")]
pub use web_session::LocalStorageSessionStore;
pub use ws::{ClientOp, ConnectParams, Platform, ServerOp, TeleportTarget};

pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
