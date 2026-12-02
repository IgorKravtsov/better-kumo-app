#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use crate::error::{CoreError, Result};

// TODO(merge): delete with the Giphy branch, whose chat/gifs.rs no longer uses it (ADR 0004:
// libs and Kumo crates take reqwest::Client).
pub(crate) type HttpClient = reqwest::Client;

pub const USER_AGENT: &str = concat!("kumowatch/", env!("CARGO_PKG_VERSION"));

#[cfg(not(target_arch = "wasm32"))]
pub fn build_http_client() -> Result<reqwest::Client> {
    build_http_client_with(|b| b)
}

/// The same client with more settings (a redirect policy, a resolver) on top.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_http_client_with(
    configure: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
) -> Result<reqwest::Client> {
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der.as_ref()).ok());
    configure(reqwest::Client::builder())
        .tls_certs_only(roots)
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| CoreError::Network(e.to_string()))
}

/// In the browser: `fetch`, which picks its own certificates and timeouts, and sends the
/// browser's own User-Agent.
#[cfg(target_arch = "wasm32")]
pub fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .build()
        .map_err(|e| CoreError::Network(e.to_string()))
}

/// Reads a response body of at most `limit` bytes; `Ok(None)` when it is longer. Natively it
/// stops reading at the limit; `fetch` in the browser reads the whole body first.
pub async fn body_up_to(res: reqwest::Response, limit: usize) -> reqwest::Result<Option<Vec<u8>>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut res = res;
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            if body.len() + chunk.len() > limit {
                return Ok(None);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Some(body))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let body = res.bytes().await?;
        Ok((body.len() <= limit).then(|| body.to_vec()))
    }
}
