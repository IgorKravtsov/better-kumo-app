//! System notifications. Shown from a short-lived thread: on some systems showing one blocks.
//!
//! Kumo.app on macOS posts through [`center`]: macOS drops notify-rust's `NSUserNotification`s.
//! A binary without a bundle (`cargo run`) keeps notify-rust.

#[cfg(not(target_arch = "wasm32"))]
pub fn show(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    if center::available() {
        return center::post(title, body, None);
    }
    plain(title, body);
}

/// Replaces the one shown before with the same `key` where the system can (macOS).
#[cfg(not(target_arch = "wasm32"))]
pub fn show_replacing(title: &str, body: &str, key: &str) {
    #[cfg(target_os = "macos")]
    if center::available() {
        return center::post(title, body, Some(key.to_string()));
    }
    let _ = key;
    plain(title, body);
}

#[cfg(not(target_arch = "wasm32"))]
fn plain(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname(crate::APP_NAME);
        let _ = n.show();
    });
}

/// A message's notification: a click brings Kumo to the front with the conversation open, and
/// the thread for a reply in one.
#[cfg(not(target_arch = "wasm32"))]
pub fn show_conversation(title: &str, body: &str, channel_url: &str, parent_id: Option<i64>) {
    post_conversation(title, body, channel_url, parent_id, false);
}

/// A reaction's notification has an id of its own, so it never replaces a message's.
#[cfg(not(target_arch = "wasm32"))]
pub fn show_reaction(title: &str, body: &str, channel_url: &str, parent_id: Option<i64>) {
    post_conversation(title, body, channel_url, parent_id, true);
}

#[cfg(not(target_arch = "wasm32"))]
fn post_conversation(
    title: &str,
    body: &str,
    channel_url: &str,
    parent_id: Option<i64>,
    reaction: bool,
) {
    let mut link = conversation_link(channel_url, parent_id);
    if reaction {
        link.push_str("&about=reaction");
    }
    #[cfg(target_os = "macos")]
    if center::available() {
        // A thread's or a reaction's notification has an id of its own: withdrawing the conversation's must
        // find it too (the conversation's, and one per thread).
        if (parent_id.is_some() || reaction)
            && let Ok(mut posted) = POSTED.lock()
        {
            posted
                .entry(channel_url.to_string())
                .or_default()
                .insert(link.clone());
        }
        return center::post(title, body, Some(link));
    }
    conversation_waiting_for_click(title, body, link);
}

/// A notification a click on which opens a `kumospace://` link in Kumo (`desktop::link_action`).
#[cfg(not(target_arch = "wasm32"))]
pub fn show_link(title: &str, body: &str, link: String) {
    #[cfg(target_os = "macos")]
    if center::available() {
        return center::post(title, body, Some(link));
    }
    conversation_waiting_for_click(title, body, link);
}

/// The ids of the thread and reaction notifications posted, by conversation.
#[cfg(target_os = "macos")]
static POSTED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::collections::HashSet<String>>>,
> = std::sync::LazyLock::new(Default::default);

/// Waiting for the click holds a thread until the notification is clicked or cleared, so only
/// a few wait at once; the rest are plain notifications.
#[cfg(not(target_arch = "wasm32"))]
fn conversation_waiting_for_click(title: &str, body: &str, link: String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    const MAX_WAITING: usize = 8;
    if cfg!(windows) || WAITING.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
        if !cfg!(windows) {
            WAITING.fetch_sub(1, Ordering::SeqCst);
        }
        return plain(title, body);
    }
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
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

/// Takes a conversation's notifications away once it has been read in Kumo (macOS).
pub fn withdraw_conversation(channel_url: &str) {
    #[cfg(target_os = "macos")]
    if center::available() {
        let threads = POSTED
            .lock()
            .ok()
            .and_then(|mut p| p.remove(channel_url))
            .unwrap_or_default();
        center::withdraw(&conversation_link(channel_url, None));
        for id in threads {
            center::withdraw(&id);
        }
    }
    let _ = channel_url;
}

/// macOS prompts the first time; elsewhere there is nothing to ask.
#[cfg(not(target_arch = "wasm32"))]
pub fn ask_permission() {
    #[cfg(target_os = "macos")]
    if center::available() {
        center::ask();
    }
}

#[cfg(target_arch = "wasm32")]
pub fn ask_permission() {}

/// The system refuses Kumo's notifications (macOS: turned off in System Settings).
pub async fn denied() -> bool {
    #[cfg(target_os = "macos")]
    if center::available() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = std::sync::Mutex::new(Some(tx));
        center::status(move |status| {
            if let Some(tx) = tx.lock().ok().and_then(|mut t| t.take()) {
                let _ = tx.send(status == center::DENIED);
            }
        });
        return rx.await.unwrap_or(false);
    }
    false
}

/// Before the event loop starts: a click on a notification that launched Kumo reaches it only
/// through a delegate set by then.
#[cfg(target_os = "macos")]
pub fn before_launch() {
    if center::available() {
        center::get();
    }
}

/// macOS Notification Center (`UNUserNotificationCenter`), for Kumo.app.
#[cfg(target_os = "macos")]
mod center {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use block2::{Block, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
    use objc2::{ClassType, define_class, msg_send};
    use objc2_foundation::{NSArray, NSString};

    use crate::desktop::{self, DesktopEvent};

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    /// `UNAuthorizationOptionAlert`: Kumo plays its own sounds.
    const ALERT: usize = 1 << 2;
    /// `UNNotificationPresentationOptionList | UNNotificationPresentationOptionBanner`.
    const LIST_AND_BANNER: usize = (1 << 3) | (1 << 4);
    /// `UNNotificationDefaultActionIdentifier`.
    const DEFAULT_ACTION: &str = "com.apple.UNNotificationDefaultActionIdentifier";
    /// `UNAuthorizationStatus`: notDetermined, denied, authorized, provisional.
    const NOT_DETERMINED: isize = 0;
    pub const DENIED: isize = 1;
    const AUTHORIZED: isize = 2;
    const PROVISIONAL: isize = 3;

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "KumoNotificationDelegate"]
        struct Delegate;

        impl Delegate {
            /// Posted while Kumo is in front only when another of its windows has focus: show it.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &AnyObject,
                _notification: &AnyObject,
                done: &Block<dyn Fn(usize)>,
            ) {
                done.call((LIST_AND_BANNER,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _center: &AnyObject, response: &AnyObject, done: &Block<dyn Fn()>) {
                if let Some((action, id)) = clicked(response)
                    && action == DEFAULT_ACTION
                {
                    desktop::send(DesktopEvent::Show);
                    if id.starts_with("kumospace://") {
                        desktop::send(DesktopEvent::Link(id));
                    }
                }
                done.call(());
            }
        }
    );

    /// The action and the request identifier (a conversation's link) of a response.
    fn clicked(response: &AnyObject) -> Option<(String, String)> {
        // SAFETY: a UNNotificationResponse; each getter returns an object or nil.
        unsafe {
            let action: Option<Retained<NSString>> = msg_send![response, actionIdentifier];
            let notification: Option<Retained<AnyObject>> = msg_send![response, notification];
            let request: Option<Retained<AnyObject>> = msg_send![&*notification?, request];
            let id: Option<Retained<NSString>> = msg_send![&*request?, identifier];
            Some((action?.to_string(), id?.to_string()))
        }
    }

    /// `currentNotificationCenter` throws for a process without a bundle identifier.
    pub fn available() -> bool {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            let Some(bundle) = AnyClass::get(c"NSBundle") else {
                return false;
            };
            // SAFETY: `+mainBundle` returns an NSBundle; `bundleIdentifier` an NSString or nil.
            let id: Option<Retained<NSString>> = unsafe {
                let main: Retained<AnyObject> = msg_send![bundle, mainBundle];
                msg_send![&*main, bundleIdentifier]
            };
            id.is_some() && AnyClass::get(c"UNUserNotificationCenter").is_some()
        })
    }

    /// The app's notification center, with Kumo's delegate set.
    pub fn get() -> Retained<AnyObject> {
        static DELEGATE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let class =
            AnyClass::get(c"UNUserNotificationCenter").expect("UserNotifications is linked");
        // SAFETY: `+currentNotificationCenter` returns the shared center (`available`).
        let center: Retained<AnyObject> = unsafe { msg_send![class, currentNotificationCenter] };
        DELEGATE.get_or_init(|| {
            // SAFETY: `new` on an NSObject subclass without instance variables.
            let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::class(), new] };
            // SAFETY: the center keeps its delegate weakly; the leaked one lives forever.
            unsafe {
                let _: () = msg_send![&*center, setDelegate: &*delegate];
            }
            Retained::into_raw(delegate) as usize
        });
        center
    }

    /// Shows macOS's prompt, once per run while undecided.
    pub fn ask() {
        static ASKED: AtomicBool = AtomicBool::new(false);
        if ASKED.swap(true, Ordering::SeqCst) {
            return;
        }
        let answer = RcBlock::new(|_granted: Bool, _error: *mut AnyObject| {});
        // SAFETY: `-requestAuthorizationWithOptions:completionHandler:` takes an NSUInteger
        // and a `void (^)(BOOL, NSError *)` block, which it copies.
        unsafe {
            let _: () = msg_send![
                &*get(),
                requestAuthorizationWithOptions: ALERT,
                completionHandler: &*answer
            ];
        }
    }

    /// Calls `then` with the `UNAuthorizationStatus`, on a thread of the system's.
    pub fn status(then: impl Fn(isize) + Send + 'static) {
        let answer = RcBlock::new(move |settings: *mut AnyObject| {
            // SAFETY: a UNNotificationSettings or nil; `authorizationStatus` is an NSInteger.
            let status = unsafe { settings.as_ref() }.map_or(NOT_DETERMINED, |s| unsafe {
                msg_send![s, authorizationStatus]
            });
            then(status);
        });
        // SAFETY: takes a `void (^)(UNNotificationSettings *)` block, which it copies.
        unsafe {
            let _: () = msg_send![&*get(), getNotificationSettingsWithCompletionHandler: &*answer];
        }
    }

    /// Dropped while macOS has not been asked (the card in Kumo has it). An `id` replaces the
    /// one posted with the same id; a click opens it when it is a link.
    pub fn post(title: &str, body: &str, id: Option<String>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (title, body) = (title.to_string(), body.to_string());
        status(move |status| match status {
            AUTHORIZED | PROVISIONAL => {
                let unique = || {
                    format!(
                        "kumo-{}-{}",
                        kumo_core::platform::now_ms(),
                        NEXT.fetch_add(1, Ordering::Relaxed)
                    )
                };
                add(&title, &body, id.clone().ok_or_else(unique));
            }
            NOT_DETERMINED => ask(),
            _ => {}
        });
    }

    /// `Ok`: an id that groups and replaces; `Err`: a one-off.
    fn add(title: &str, body: &str, id: Result<String, String>) {
        let (Some(content_class), Some(request_class)) = (
            AnyClass::get(c"UNMutableNotificationContent"),
            AnyClass::get(c"UNNotificationRequest"),
        ) else {
            return;
        };
        let done = RcBlock::new(|error: *mut AnyObject| {
            // SAFETY: an NSError or nil; `localizedDescription` is an NSString.
            if let Some(error) = unsafe { error.as_ref() } {
                let text: Option<Retained<NSString>> =
                    unsafe { msg_send![error, localizedDescription] };
                log::warn!(
                    "notification not shown: {}",
                    text.map(|t| t.to_string()).unwrap_or_default()
                );
            }
        });
        // SAFETY: UNMutableNotificationContent's setters take NSStrings; a request with a nil
        // trigger is delivered at once; the completion block is copied.
        unsafe {
            let content: Retained<AnyObject> = msg_send![content_class, new];
            let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
            let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
            if let Ok(id) = &id {
                let _: () = msg_send![&*content, setThreadIdentifier: &*NSString::from_str(id)];
            }
            let id = id.unwrap_or_else(|unique| unique);
            let request: Retained<AnyObject> = msg_send![
                request_class,
                requestWithIdentifier: &*NSString::from_str(&id),
                content: &*content,
                trigger: Option::<&AnyObject>::None
            ];
            let _: () = msg_send![
                &*get(),
                addNotificationRequest: &*request,
                withCompletionHandler: &*done
            ];
        }
    }

    pub fn withdraw(id: &str) {
        let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
        // SAFETY: takes an NSArray<NSString *>.
        unsafe {
            let _: () = msg_send![&*get(), removeDeliveredNotificationsWithIdentifiers: &*ids];
        }
    }
}

/// In the browser: a plain notification.
#[cfg(target_arch = "wasm32")]
pub fn show_conversation(title: &str, body: &str, _channel_url: &str, _parent_id: Option<i64>) {
    show(title, body);
}

#[cfg(target_arch = "wasm32")]
pub fn show_reaction(title: &str, body: &str, _channel_url: &str, _parent_id: Option<i64>) {
    show(title, body);
}

#[cfg(target_arch = "wasm32")]
pub fn show_link(title: &str, body: &str, _link: String) {
    show(title, body);
}

#[cfg(target_arch = "wasm32")]
pub fn show_replacing(title: &str, body: &str, _key: &str) {
    show(title, body);
}

/// The `kumospace://` link that opens a conversation (see `desktop::link_action`).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn conversation_link(channel_url: &str, parent_id: Option<i64>) -> String {
    let mut url = url::Url::parse("kumospace://chat/channel").expect("a valid link");
    url.query_pairs_mut().append_pair("channelUrl", channel_url);
    if let Some(p) = parent_id {
        url.query_pairs_mut()
            .append_pair("parentMessageId", &p.to_string());
    }
    url.into()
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
        for parent_id in [None, Some(42)] {
            assert_eq!(
                crate::desktop::link_action(&super::conversation_link(url, parent_id)),
                crate::desktop::LinkAction::OpenChannel {
                    url: url.into(),
                    parent_id
                }
            );
        }
    }
}
