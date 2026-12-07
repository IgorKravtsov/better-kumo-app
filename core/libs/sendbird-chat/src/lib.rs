//! An unofficial client for Sendbird Chat, speaking the protocol of Sendbird's JavaScript SDK
//! (version [`SDK_VERSION`]): the REST API ([`SendbirdRest`]) and the real-time WebSocket
//! ([`SendbirdSocket`]). Natively and in the browser (wasm32), through `native-web-rt`.
//!
//! The application passes in its Sendbird application id, the user's access token and the
//! `reqwest::Client` to use.

mod error;
pub mod frame;
pub mod model;
pub mod rest;
pub mod socket;

pub use error::{Error, Result};
pub use frame::Frame;
pub use model::*;
pub use rest::{ChannelListQuery, FileUpload, MessageQuery, SendbirdRest, UploadedFile};
pub use socket::{Connected, FileSend, SbEvent, SendbirdSocket, SocketParams};

pub const SDK_VERSION: &str = "4.22.14";

/// Sendbird's error codes that callers act on.
pub mod code {
    /// "The message has a reply": a message with thread replies cannot be deleted.
    pub const MESSAGE_HAS_REPLY: i64 = 400920;
}

/// The REST API's base URL for an application: `https://api-<app id, lowercase>.sendbird.com`.
pub fn api_base_url(app_id: &str) -> String {
    format!("https://api-{}.sendbird.com", app_id.to_lowercase())
}

/// The WebSocket's base URL for an application: `wss://ws-<app id, lowercase>.sendbird.com`.
pub fn ws_base_url(app_id: &str) -> String {
    format!("wss://ws-{}.sendbird.com", app_id.to_lowercase())
}

pub fn user_agent() -> String {
    format!("JS/c{SDK_VERSION}///o{}", std::env::consts::OS)
}

pub fn sdk_user_agent() -> String {
    format!(
        "main_sdk_info=chat/js/{SDK_VERSION}&device_os_platform={}&os_version=",
        std::env::consts::OS
    )
}

pub fn encode_component(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    #[test]
    fn hosts_use_the_lowercase_app_id() {
        assert_eq!(
            super::ws_base_url("CA71E01B-3C4B-4311-A953-B3904C6D7AD9"),
            "wss://ws-ca71e01b-3c4b-4311-a953-b3904c6d7ad9.sendbird.com"
        );
        assert_eq!(
            super::api_base_url("ABC-1"),
            "https://api-abc-1.sendbird.com"
        );
    }
}
