//! System notifications. Shown from a short-lived thread: on some systems showing one blocks.

#[cfg(not(target_arch = "wasm32"))]
pub fn show(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        as_this_app();
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname("Kumo");
        let _ = n.show();
    });
}

/// macOS shows a notification as coming from an app's bundle id, Finder's unless one is set. Kumo.app
/// sends them as itself; a bare `cargo run` binary has no bundle and keeps the default.
#[cfg(target_os = "macos")]
fn as_this_app() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let in_bundle = std::env::current_exe()
            .is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"));
        if in_bundle {
            let _ = notify_rust::set_application("com.igorkravtsov.kumo");
        }
    });
}

/// In the browser: the Web Notifications API (asked for on the first one).
#[cfg(target_arch = "wasm32")]
pub fn show(title: &str, body: &str) {
    crate::web::notify(title, body);
}
