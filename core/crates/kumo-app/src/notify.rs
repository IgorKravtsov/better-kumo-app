//! System notifications. Shown from a short-lived thread: on some systems showing one blocks.

#[cfg(not(target_arch = "wasm32"))]
pub fn show(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        as_this_app();
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname(crate::APP_NAME);
        let _ = n.show();
    });
}

/// A message's notification: a click brings Kumo to the front with the conversation open.
/// Waiting for the click holds a thread until the notification is clicked or cleared, so only
/// a few wait at once; the rest are plain notifications.
#[cfg(not(target_arch = "wasm32"))]
pub fn show_conversation(title: &str, body: &str, channel_url: &str) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    const MAX_WAITING: usize = 8;
    if cfg!(windows) || WAITING.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
        if !cfg!(windows) {
            WAITING.fetch_sub(1, Ordering::SeqCst);
        }
        return show(title, body);
    }
    let (title, body) = (title.to_string(), body.to_string());
    let link = conversation_link(channel_url);
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        as_this_app();
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname(crate::APP_NAME);
        #[cfg(all(unix, not(target_os = "macos")))]
        n.action("default", "Open");
        if let Ok(handle) = n.show() {
            #[cfg(not(windows))]
            handle.wait_for_action(|action| {
                if action == "default" {
                    crate::desktop::send(crate::desktop::DesktopEvent::Show);
                    crate::desktop::send(crate::desktop::DesktopEvent::Link(link));
                }
            });
            #[cfg(windows)]
            drop((handle, link));
        }
        WAITING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// In the browser: a plain notification.
#[cfg(target_arch = "wasm32")]
pub fn show_conversation(title: &str, body: &str, _channel_url: &str) {
    show(title, body);
}

/// The `kumospace://` link that opens a conversation (see `desktop::link_action`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn conversation_link(channel_url: &str) -> String {
    let mut url = url::Url::parse("kumospace://chat/channel").expect("a valid link");
    url.query_pairs_mut().append_pair("channelUrl", channel_url);
    url.into()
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_notification_link_opens_its_conversation() {
        let url = "sendbird_group_channel_1&x=y #2";
        assert_eq!(
            crate::desktop::link_action(&super::conversation_link(url)),
            crate::desktop::LinkAction::OpenChannel(url.into())
        );
    }
}
