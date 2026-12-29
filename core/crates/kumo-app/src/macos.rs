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
//!
//! And it brings Kumo to the front ([`activate`]) and opens AppKit's file panel
//! ([`open_panel`]).

use std::path::PathBuf;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, Sel};
use objc2::{ClassType, class, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSString, NSURL};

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
    crate::notify::before_launch();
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

/// `DesktopEvent::Activated` whenever Kumo becomes the active app (⌘Tab and clicks too, not only
/// the Dock's reopen): a window put to sleep (`App::sleep_window`) opens again.
fn watch_activation() {
    observe(
        "NSApplicationDidBecomeActiveNotification",
        DesktopEvent::Activated,
    );
}

/// `DesktopEvent::FullScreenLeft` when a window has left full screen, by Kumo's button or the
/// system's (the green button, View → Exit Full Screen): winit says so only after the resizes.
fn watch_full_screen() {
    observe(
        "NSWindowDidExitFullScreenNotification",
        DesktopEvent::FullScreenLeft,
    );
}

/// Sends `event` on each of AppKit's notifications called `name`.
fn observe(name: &str, event: DesktopEvent) {
    let handler = RcBlock::new(move |_note: NonNull<AnyObject>| {
        desktop::send(event.clone());
    });
    let name = NSString::from_str(name);
    // SAFETY: `-[NSNotificationCenter addObserverForName:object:queue:usingBlock:]` takes an
    // NSString, nil, an NSOperationQueue (main) and a block `void (^)(NSNotification *)`, and
    // returns the observer.
    let observer: Option<Retained<AnyObject>> = unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];
        let none: *mut AnyObject = std::ptr::null_mut();
        msg_send![
            center,
            addObserverForName: &*name,
            object: none,
            queue: queue,
            usingBlock: &*handler
        ]
    };
    // It lasts as long as the app.
    std::mem::forget(observer);
}

/// The window of `ns_view` (its content view) is out of sight: minimized, or wholly covered or
/// off screen (AppKit's occlusion state without its visible bit).
pub fn out_of_sight(ns_view: usize) -> bool {
    if ns_view == 0 {
        return false;
    }
    /// `NSWindowOcclusionStateVisible`.
    const VISIBLE: usize = 1 << 1;
    // SAFETY: a live NSView (the caller forgets it when its window closes); `window`,
    // `isMiniaturized` and `occlusionState` are plain getters; on the main thread (`update`).
    unsafe {
        let window: *mut AnyObject = msg_send![ns_view as *mut AnyObject, window];
        if window.is_null() {
            return false;
        }
        let minimized: bool = msg_send![window, isMiniaturized];
        let occlusion: usize = msg_send![window, occlusionState];
        minimized || occlusion & VISIBLE == 0
    }
}

fn after_launch_once() {
    watch_pinches();
    watch_activation();
    watch_full_screen();
    install(sel!(reopen:withReply:), CORE_EVENT_CLASS, REOPEN);
    // Again, in case AppKit replaced it while launching; the launch link was delivered by now.
    install(sel!(getUrl:withReply:), GET_URL, GET_URL);
}

/// Makes Kumo the active app, in front of the one the user was in: winit's window focus only
/// orders the window front within Kumo, which stays behind while another app is active (a
/// click on the menu bar icon leaves that app active).
pub fn activate() {
    // SAFETY: `NSApplication` is AppKit's; `activate` (macOS 14+) and
    // `activateIgnoringOtherApps:` take nothing and a BOOL; run on the main thread (`update`).
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let modern: bool = msg_send![app, respondsToSelector: sel!(activate)];
        if modern {
            let _: () = msg_send![app, activate];
        }
        // Still what brings an accessory or background app forward at once.
        let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
    }
}

/// Leaves Kumo's windows out of screen captures (`NSWindowSharingNone`), or puts them back
/// (`NSWindowSharingReadOnly`, the default).
pub fn hide_from_capture(hidden: bool) {
    // SAFETY: AppKit's `-[NSApplication windows]` gives an NSArray of NSWindow, and
    // `-[NSWindow setSharingType:]` takes an NSUInteger; run on the main thread (`update`).
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() {
            return;
        }
        let windows: *mut AnyObject = msg_send![app, windows];
        if windows.is_null() {
            return;
        }
        let count: usize = msg_send![windows, count];
        let sharing: usize = if hidden { 0 } else { 1 };
        for i in 0..count {
            let w: *mut AnyObject = msg_send![windows, objectAtIndex: i];
            if !w.is_null() {
                let _: () = msg_send![w, setSharingType: sharing];
            }
        }
    }
}

/// Makes a window invisible (`alphaValue` 0) while it still draws: shrunk before it closes
/// (see `App`'s close to the tray), it is not seen shrinking. `ns_view` is its content view.
pub fn make_invisible(ns_view: *mut std::ffi::c_void) {
    if ns_view.is_null() {
        return;
    }
    // SAFETY: a live NSView from the window's handle; `window` gives its NSWindow or nil, and
    // `setAlphaValue:` takes a CGFloat; on the main thread (iced's window `run`).
    unsafe {
        let window: *mut AnyObject = msg_send![ns_view.cast::<AnyObject>(), window];
        if !window.is_null() {
            let _: () = msg_send![window, setAlphaValue: 0.0f64];
        }
    }
}

/// Lets go of a window's Metal drawables before it closes: the closed window's CAMetalLayer
/// is kept alive somewhere (two 20 MB drawables stayed per window closed to the tray), so its
/// drawables are shrunk to a pixel and its contents (the last one shown) let go. `ns_view` is the window's
/// content view (its raw handle).
pub fn release_drawables(ns_view: *mut std::ffi::c_void) {
    fn shrink(layer: *mut AnyObject) {
        if layer.is_null() {
            return;
        }
        // SAFETY: CALayer and CAMetalLayer are QuartzCore's; `sublayers` is an NSArray of
        // CALayer (or nil); `setDrawableSize:` takes a CGSize, `setContents:` an object or
        // nil; on the main thread (iced's window `run`).
        unsafe {
            if let Some(metal) = objc2::runtime::AnyClass::get(c"CAMetalLayer") {
                let is_metal: bool = msg_send![layer, isKindOfClass: metal];
                if is_metal {
                    let one = objc2_foundation::NSSize::new(1.0, 1.0);
                    let _: () = msg_send![layer, setDrawableSize: one];
                }
                // The last drawable shown stays as the layer's contents: one full-size
                // drawable a closed window, without this.
                let none: *mut AnyObject = std::ptr::null_mut();
                let _: () = msg_send![layer, setContents: none];
            }
            let subs: *mut AnyObject = msg_send![layer, sublayers];
            if subs.is_null() {
                return;
            }
            let count: usize = msg_send![subs, count];
            for i in 0..count {
                let sub: *mut AnyObject = msg_send![subs, objectAtIndex: i];
                shrink(sub);
            }
        }
    }
    if ns_view.is_null() {
        return;
    }
    // SAFETY: a live NSView from the window's handle; `layer` gives its CALayer or nil.
    let layer: *mut AnyObject = unsafe { msg_send![ns_view.cast::<AnyObject>(), layer] };
    shrink(layer);
}

/// Opens AppKit's open panel at once (no helper process): files of the Uniform Type
/// Identifiers `types` (any if empty), several if `multiple`. Must run on the main thread.
/// Resolves to what was chosen, empty if cancelled.
pub fn open_panel(types: &[&str], multiple: bool) -> tokio::sync::oneshot::Receiver<Vec<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    activate();
    // SAFETY: AppKit's documented NSOpenPanel API, on the main thread. The completion block
    // keeps the panel alive until it answers; AppKit copies the block.
    unsafe {
        let panel: Option<Retained<AnyObject>> = msg_send![class!(NSOpenPanel), openPanel];
        let Some(panel) = panel else {
            let _ = tx.send(Vec::new());
            return rx;
        };
        let _: () = msg_send![&*panel, setCanChooseFiles: Bool::YES];
        let _: () = msg_send![&*panel, setCanChooseDirectories: Bool::NO];
        let _: () = msg_send![&*panel, setAllowsMultipleSelection: Bool::new(multiple)];
        if !types.is_empty() {
            let types: Vec<Retained<NSString>> =
                types.iter().map(|t| NSString::from_str(t)).collect();
            let types = NSArray::from_retained_slice(&types);
            // Deprecated for `allowedContentTypes` (UTType objects), but still honoured, and
            // it takes the identifiers as strings.
            let _: () = msg_send![&*panel, setAllowedFileTypes: &*types];
        }
        let tx = std::cell::Cell::new(Some(tx));
        let answered = panel.clone();
        let done = RcBlock::new(move |response: isize| {
            // NSModalResponseOK.
            let chosen = if response == 1 {
                let urls: Retained<NSArray<NSURL>> = msg_send![&*answered, URLs];
                (0..urls.count())
                    .filter_map(|i| urls.objectAtIndex(i).path())
                    .map(|p| PathBuf::from(p.to_string()))
                    .collect()
            } else {
                Vec::new()
            };
            if let Some(tx) = tx.take() {
                let _ = tx.send(chosen);
            }
        });
        let _: () = msg_send![&*panel, beginWithCompletionHandler: &*done];
    }
    rx
}

/// System Settings → Accessibility → Display → Reduce motion.
pub fn reduce_motion() -> bool {
    // SAFETY: `NSWorkspace` is AppKit's (loaded with the app); both are plain getters.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        !workspace.is_null() && msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}

/// What macOS lets Kumo do with the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicAccess {
    Allowed,
    /// Not asked yet: [`ask_microphone`] shows macOS's prompt.
    Unasked,
    /// Denied or restricted: only System Settings can change it.
    Refused,
}

/// `AVMediaTypeAudio`.
const AUDIO: &str = "soun";

fn capture_device() -> Option<&'static objc2::runtime::AnyClass> {
    objc2::runtime::AnyClass::get(c"AVCaptureDevice")
}

/// The microphone permission. libwebrtc records through Core Audio, which gets silence (and,
/// for an app run from a bundle, no prompt) until it is granted, so Kumo asks AVFoundation
/// before it turns the microphone on, as it does for the camera.
pub fn microphone_access() -> MicAccess {
    let Some(device) = capture_device() else {
        return MicAccess::Allowed;
    };
    let media = NSString::from_str(AUDIO);
    // SAFETY: `+[AVCaptureDevice authorizationStatusForMediaType:]` takes an NSString and
    // returns an NSInteger (AVAuthorizationStatus).
    let status: isize = unsafe { msg_send![device, authorizationStatusForMediaType: &*media] };
    match status {
        0 => MicAccess::Unasked,
        3 => MicAccess::Allowed,
        _ => MicAccess::Refused,
    }
}

/// Shows macOS's microphone prompt and waits (off the UI thread) for the answer.
pub fn ask_microphone() -> bool {
    let Some(device) = capture_device() else {
        return true;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let answer = RcBlock::new(move |granted: Bool| {
        let _ = tx.send(granted.as_bool());
    });
    let media = NSString::from_str(AUDIO);
    // SAFETY: `+[AVCaptureDevice requestAccessForMediaType:completionHandler:]` takes an
    // NSString and a `void (^)(BOOL)` block, which it copies.
    unsafe {
        let _: () =
            msg_send![device, requestAccessForMediaType: &*media, completionHandler: &*answer];
    }
    rx.recv_timeout(std::time::Duration::from_secs(300))
        .unwrap_or(false)
}

#[link(name = "AVKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "KumoVideoWindow"]
    struct VideoWindow;

    impl VideoWindow {
        // Leaving full screen (Escape, the green button) closes it, as Escape closes a photo.
        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full_screen(&self, note: &AnyObject) {
            // SAFETY: an NSWindow notification's object is the window; on the main thread.
            unsafe {
                let window: *mut AnyObject = msg_send![note, object];
                let _: () = msg_send![window, close];
            }
        }

        // A closed window would go on playing the sound.
        #[unsafe(method(windowWillClose:))]
        fn will_close(&self, note: &AnyObject) {
            // SAFETY: the window's content view is the AVPlayerView `play_video` set.
            unsafe {
                let window: *mut AnyObject = msg_send![note, object];
                let view: *mut AnyObject = msg_send![window, contentView];
                if !view.is_null() {
                    let player: *mut AnyObject = msg_send![view, player];
                    if !player.is_null() {
                        let _: () = msg_send![player, pause];
                    }
                    let _: () = msg_send![view, setPlayer: std::ptr::null_mut::<AnyObject>()];
                }
            }
        }
    }
);

thread_local! {
    /// Open video windows with their delegates (an NSWindow holds its delegate weakly); closed
    /// ones go at the next `play_video`, not while AppKit is still closing them.
    static VIDEO_WINDOWS: std::cell::RefCell<Vec<(Retained<AnyObject>, Retained<VideoWindow>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Plays `url` in AVKit's player, full screen at once: it streams the file and plays what
/// macOS plays (HEVC from an iPhone too), with its own controls. False when it could not start.
pub fn play_video(url: &str, title: &str) -> bool {
    use objc2::AnyThread;
    use objc2::rc::Allocated;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    // Titled, closable, miniaturizable, resizable.
    const STYLE: usize = 1 | 2 | 4 | 8;
    const BUFFERED: usize = 2;
    const FULL_SCREEN_PRIMARY: usize = 1 << 7;
    let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(url)) else {
        return false;
    };
    // SAFETY: AppKit's and AVKit's documented API, on the main thread (`update`). The window is
    // not released on close: `VIDEO_WINDOWS` owns it.
    unsafe {
        let player: Option<Retained<AnyObject>> =
            msg_send![class!(AVPlayer), playerWithURL: &*nsurl];
        let Some(player) = player else {
            return false;
        };
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(960.0, 540.0));
        let view: Allocated<AnyObject> = msg_send![class!(AVPlayerView), alloc];
        let view: Option<Retained<AnyObject>> = msg_send![view, initWithFrame: frame];
        let window: Allocated<AnyObject> = msg_send![class!(NSWindow), alloc];
        let window: Option<Retained<AnyObject>> = msg_send![
            window,
            initWithContentRect: frame,
            styleMask: STYLE,
            backing: BUFFERED,
            defer: Bool::NO
        ];
        let (Some(view), Some(window)) = (view, window) else {
            return false;
        };
        let delegate: Retained<VideoWindow> = msg_send![VideoWindow::alloc(), init];
        let _: () = msg_send![&*view, setPlayer: &*player];
        let _: () = msg_send![&*window, setReleasedWhenClosed: Bool::NO];
        let _: () = msg_send![&*window, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*window, setCollectionBehavior: FULL_SCREEN_PRIMARY];
        let _: () = msg_send![&*window, setContentView: &*view];
        let _: () = msg_send![&*window, setDelegate: &*delegate];
        let _: () = msg_send![&*window, center];
        activate();
        let _: () = msg_send![&*window, makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()];
        let _: () = msg_send![&*window, toggleFullScreen: std::ptr::null_mut::<AnyObject>()];
        let _: () = msg_send![&*player, play];
        VIDEO_WINDOWS.with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(win, _)| msg_send![&**win, isVisible]);
            w.push((window, delegate));
        });
    }
    true
}
