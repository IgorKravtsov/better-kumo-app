//! Small things the desktop asks of the system, with the browser's version beside each.

/// Opens a link in the default browser (a new tab in the browser build).
pub fn open_url(url: impl AsRef<str>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = open::that_detached(url.as_ref());
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::open_url(url.as_ref());
    }
}

/// Runs blocking work (decoding, file dialogs) off the UI thread. The browser has one thread:
/// there it runs right away.
pub async fn blocking<T, F>(f: F) -> Result<T, String>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        tokio::task::spawn_blocking(f)
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        Ok(f())
    }
}

pub use kumo_core::platform::time::sleep;

/// A setting from the environment (`KUMO_DEMO_SHOW=…`); in the browser, from the page's
/// query string under the same name (`?demo&KUMO_DEMO_SHOW=settings`).
pub fn env(name: &str) -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::var(name).ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::query(name)
    }
}
