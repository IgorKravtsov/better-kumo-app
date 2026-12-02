//! macOS hands a running app its URLs and Dock clicks as Apple Events, not as arguments, and
//! winit (under iced) handles neither: it has no `application:openURLs:` and no reopen event.
//! Kumo installs its own Apple Event handlers with `NSAppleEventManager`:
//!
//! - `GURL` (`kInternetEventClass`/`kAEGetURL`): a `kumospace://` link, registered for
//!   Kumo.app by `CFBundleURLTypes` in its Info.plist (`scripts/build-kumo-macos.sh`). It is
//!   installed in `main` before the event loop starts, so the link that launched Kumo, which
//!   AppKit delivers right after launching, is not missed.
//! - `rapp` (`kAEReopenApplication`): a click on the Dock icon, which must show the window
//!   while it is hidden in the menu bar. AppKit installs its own handler for it while
//!   launching, so Kumo's goes in once the app is running ([`after_launch`]).
//!
//! It also watches trackpad pinches: winit reports them as `PinchGesture`, which iced 0.14
//! drops, so a local `NSEvent` monitor for magnify events passes them on as
//! [`DesktopEvent::Pinch`] (and lets AppKit have them as before).

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{ClassType, class, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

use crate::desktop::{self, DesktopEvent};

/// `'GURL'`: both the event class and the event id of "open this URL".
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN: u32 = u32::from_be_bytes(*b"rapp");
/// `keyDirectObject`: the URL itself.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "KumoAppleEvents"]
    struct Handler;

    impl Handler {
        #[unsafe(method(getUrl:withReply:))]
        fn get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            // SAFETY: `paramDescriptorForKeyword:` takes an AEKeyword (u32) and returns a
            // descriptor or nil.
            let param: Option<Retained<NSAppleEventDescriptor>> =
                unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
            let url = param.and_then(|d| d.stringValue()).map(|s| s.to_string());
            if let Some(url) = url {
                for link in desktop::links([url]) {
                    desktop::send(DesktopEvent::Link(link));
                }
            }
            desktop::send(DesktopEvent::Show);
        }

        #[unsafe(method(reopen:withReply:))]
        fn reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            desktop::send(DesktopEvent::Show);
        }
    }
);

fn handler() -> &'static AnyObject {
    static HANDLER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let ptr = *HANDLER.get_or_init(|| {
        // SAFETY: `new` on an NSObject subclass without instance variables.
        let handler: Retained<Handler> = unsafe { msg_send![Handler::class(), new] };
        // Lives as long as the app: NSAppleEventManager does not retain its handlers.
        Retained::into_raw(handler) as usize
    });
    // SAFETY: the pointer was leaked above and is never freed.
    unsafe { &*(ptr as *const AnyObject) }
}

fn install(selector: Sel, class: u32, id: u32) {
    let manager = NSAppleEventManager::sharedAppleEventManager();
    // SAFETY: the handler lives forever and answers `selector` with the
    // `(event, reply)` signature NSAppleEventManager calls.
    // (Called by selector: objc2-foundation hides this method behind objc2-core-services.)
    unsafe {
        let _: () = msg_send![
            &*manager,
            setEventHandler: handler(),
            andSelector: selector,
            forEventClass: class,
            andEventID: id
        ];
    }
}

/// Before the event loop starts.
pub fn before_launch() {
    install(sel!(getUrl:withReply:), GET_URL, GET_URL);
}

/// Once the app runs (AppKit has installed its own handlers by then); later calls do nothing.
pub fn after_launch() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(after_launch_once);
}

/// `NSEventMaskMagnify`: `1 << NSEventTypeMagnify` (30).
const MAGNIFY_MASK: usize = 1 << 30;

fn watch_pinches() {
    let handler = RcBlock::new(|event: NonNull<AnyObject>| -> *mut AnyObject {
        // SAFETY: the monitor only sees magnify events, which answer `magnification` with
        // a CGFloat.
        let magnification: f64 = unsafe { msg_send![event.as_ref(), magnification] };
        if magnification.is_finite() && magnification != 0.0 {
            desktop::send(DesktopEvent::Pinch(magnification as f32));
        }
        // Returning the event lets AppKit (and winit) handle it as before.
        event.as_ptr()
    });
    // SAFETY: `addLocalMonitorForEventsMatchingMask:handler:` takes an NSEventMask and a
    // block `NSEvent * (^)(NSEvent *)`, and returns the monitor (or nil).
    let monitor: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            class!(NSEvent),
            addLocalMonitorForEventsMatchingMask: MAGNIFY_MASK,
            handler: &*handler
        ]
    };
    // The monitor lasts as long as the app.
    std::mem::forget(monitor);
}

fn after_launch_once() {
    watch_pinches();
    install(sel!(reopen:withReply:), CORE_EVENT_CLASS, REOPEN);
    // Again, in case AppKit replaced it while launching; the launch link was delivered by now.
    install(sel!(getUrl:withReply:), GET_URL, GET_URL);
}

/// System Settings → Accessibility → Display → Reduce motion.
pub fn reduce_motion() -> bool {
    // SAFETY: `NSWorkspace` is AppKit's (loaded with the app); both are plain getters.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        !workspace.is_null() && msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}
