//! Where Kumo's browser build keeps the signed-in session: web storage, per origin.

/// Hosts whose web storage other sites share: every GitHub Pages project site of one owner is
/// the same origin.
pub fn shared_origin(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host.ends_with(".github.io") || host == "github.io"
}

#[cfg(test)]
mod tests {
    #[test]
    fn github_pages_hosts_are_shared() {
        assert!(super::shared_origin("igorkravtsov.github.io"));
        assert!(super::shared_origin("IgorKravtsov.GitHub.io"));
        assert!(!super::shared_origin("kumo.example.com"));
        assert!(!super::shared_origin("github.io.example.com"));
        assert!(!super::shared_origin("localhost"));
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::LocalStorageSessionStore;

#[cfg(target_arch = "wasm32")]
mod web {
    use firebase_auth_client::{AuthSession, Error, Result, SessionStore};

    use super::shared_origin;

    /// The signed-in session in the page's `localStorage`, under one key (per origin). On a shared
    /// origin (`*.github.io`) it goes to `sessionStorage`, so it does not outlive the tab; another
    /// site on that origin can still frame the page and read it, so only a domain of Kumo's own
    /// keeps a sign-in private.
    pub struct LocalStorageSessionStore {
        key: String,
    }

    impl LocalStorageSessionStore {
        pub fn new(key: impl Into<String>) -> Self {
            Self { key: key.into() }
        }

        fn storage() -> Result<web_sys::Storage> {
            let window = web_sys::window().ok_or_else(|| Error::Storage("no window".into()))?;
            let host = window.location().hostname().unwrap_or_default();
            let storage = if shared_origin(&host) {
                window.session_storage()
            } else {
                window.local_storage()
            };
            storage
                .ok()
                .flatten()
                .ok_or_else(|| Error::Storage("web storage is not available".into()))
        }
    }

    fn js_storage_error(e: wasm_bindgen::JsValue) -> Error {
        Error::Storage(format!("{e:?}"))
    }

    impl SessionStore for LocalStorageSessionStore {
        fn load(&self) -> Option<AuthSession> {
            let text = Self::storage().ok()?.get_item(&self.key).ok()??;
            serde_json::from_str(&text).ok()
        }

        fn save(&self, session: &AuthSession) -> Result<()> {
            Self::storage()?
                .set_item(&self.key, &serde_json::to_string(session)?)
                .map_err(js_storage_error)
        }

        fn clear(&self) -> Result<()> {
            Self::storage()?
                .remove_item(&self.key)
                .map_err(js_storage_error)
        }
    }
}
