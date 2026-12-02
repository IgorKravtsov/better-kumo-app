/// What a Sendbird call can fail with.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Sendbird refused: its error code (see [`crate::code`]) and message. Over REST, an HTTP
    /// status stands in for the code when the body has none.
    #[error("sendbird {code}: {message}")]
    Api { code: i64, message: String },
    #[error("network: {0}")]
    Network(String),
    #[error("decode: {0}")]
    Decode(String),
    #[error("socket: {0}")]
    Socket(String),
    #[error("timeout")]
    Timeout,
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            Error::Decode(e.to_string())
        } else {
            Error::Network(e.to_string())
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Decode(e.to_string())
    }
}

impl From<native_web_rt::WsError> for Error {
    fn from(e: native_web_rt::WsError) -> Self {
        match e {
            native_web_rt::WsError::Socket(m) => Error::Socket(m),
            native_web_rt::WsError::Timeout => Error::Timeout,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
