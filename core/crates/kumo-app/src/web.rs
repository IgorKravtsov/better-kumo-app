//! The browser build's stand-ins for what the desktop gets from the system: links open in a
//! new tab, notifications through the Web Notifications API, sounds through Web Audio, the
//! clipboard through `navigator.clipboard`, and the tab's title instead of a tray icon.

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

fn window() -> Option<web_sys::Window> {
    web_sys::window()
}

/// Opens `url` in a new tab.
pub fn open_url(url: &str) {
    if let Some(w) = window() {
        // Without noopener the opened page gets `window.opener` and could navigate this tab.
        let _ = w.open_with_url_and_target_and_features(url, "_blank", "noopener,noreferrer");
    }
}

pub fn set_title(title: &str) {
    if let Some(doc) = window().and_then(|w| w.document()) {
        doc.set_title(title);
    }
}

/// Shows a notification, asking for permission the first time.
pub fn notify(title: &str, body: &str) {
    use web_sys::{Notification, NotificationOptions, NotificationPermission};
    let show = {
        let (title, body) = (title.to_string(), body.to_string());
        move || {
            let options = NotificationOptions::new();
            options.set_body(&body);
            let _ = Notification::new_with_options(&title, &options);
        }
    };
    match Notification::permission() {
        NotificationPermission::Granted => show(),
        NotificationPermission::Default => {
            if let Ok(asked) = Notification::request_permission() {
                wasm_bindgen_futures::spawn_local(async move {
                    let answer = wasm_bindgen_futures::JsFuture::from(asked).await;
                    if answer.ok().and_then(|a| a.as_string()).as_deref() == Some("granted") {
                        show();
                    }
                });
            }
        }
        _ => {}
    }
}

/// Plays a sound file from `url` at `volume` (0–1). `fallback` runs instead when the file
/// cannot be played: it fails to load (an `error` event) or `play()`'s promise is rejected.
pub fn play_url(url: &str, volume: f32, fallback: impl FnOnce() + 'static) {
    let Ok(audio) = web_sys::HtmlAudioElement::new_with_src(url) else {
        return fallback();
    };
    audio.set_volume(f64::from(volume.clamp(0.0, 1.0)));
    // Settled by `ended` or `error`, with the event: the listener is a plain JS function, so
    // no Rust closure outlives the sound.
    let mut listening = true;
    let done = js_sys::Promise::new(&mut |resolve, _| {
        listening = ["ended", "error"]
            .iter()
            .all(|e| audio.add_event_listener_with_callback(e, &resolve).is_ok());
    });
    if !listening {
        return fallback();
    }
    match audio.play() {
        // An error before playing rejects `play` itself.
        Ok(promise) => wasm_bindgen_futures::spawn_local(async move {
            let failed = match wasm_bindgen_futures::JsFuture::from(promise).await {
                Err(_) => true,
                Ok(_) => wasm_bindgen_futures::JsFuture::from(done)
                    .await
                    .ok()
                    .and_then(|ev| js_sys::Reflect::get(&ev, &"type".into()).ok())
                    .and_then(|t| t.as_string())
                    .is_some_and(|t| t == "error"),
            };
            if failed {
                fallback();
            }
        }),
        Err(_) => fallback(),
    }
}

/// Plays mono samples at `rate` Hz.
pub fn play(samples: &[f32], rate: f32) {
    let played = || -> Result<(), JsValue> {
        let ctx = web_sys::AudioContext::new()?;
        let buffer = ctx.create_buffer(1, samples.len() as u32, rate)?;
        buffer.copy_to_channel(samples, 0)?;
        let source = ctx.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&ctx.destination())?;
        // Close the context once the sound ended, so none are left open.
        let closing = ctx.clone();
        let ended = Closure::once_into_js(move || {
            let _ = closing.close();
        });
        source.add_event_listener_with_callback("ended", ended.unchecked_ref())?;
        source.start()?;
        Ok(())
    };
    let _ = played();
}

/// The query parameter `name` of the page's URL.
pub fn query(name: &str) -> Option<String> {
    let search = window()?.location().search().ok()?;
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

fn local_storage() -> Option<web_sys::Storage> {
    window()?.local_storage().ok().flatten()
}

/// A value saved in `localStorage`.
pub fn load(key: &str) -> Option<String> {
    local_storage()?.get_item(key).ok().flatten()
}

pub fn store(key: &str, value: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(key, value);
    }
}

/// Copy and paste in the page. iced draws on a canvas, so the browser offers no Paste of its own,
/// and iced's clipboard is empty there: a ⌘V/Ctrl+V keystroke is kept from iced (which would
/// type "v", or read nothing) until the browser's `paste` event brings its text, then iced gets
/// it as Ctrl+V (iced's shortcut key in a browser). On a Mac (and an iPad with a keyboard), the
/// text editing shortcuts ⌘A/C/X/Z/Y reach iced as Ctrl+A/C/X/Z/Y; other ⌘ keys stay the
/// browser's. ⌘/Ctrl+Shift+C, Chat's key, is taken from the browser everywhere.
pub fn clipboard() {
    use std::cell::Cell;
    use std::rc::Rc;
    iced_winit::clipboard::web::set_writer(write_clipboard);
    let Some(w) = window() else {
        return;
    };
    let mac = w
        .navigator()
        .platform()
        .is_ok_and(|p| p.starts_with("Mac") || p.starts_with("iP"));
    // Whether Ctrl, ⌘ and Shift are really held, from the last real key event: the keystrokes
    // sent to iced keep them as they are, so iced does not take a held Ctrl as released.
    let held = Rc::new(Cell::new((false, false, false)));
    // `Fn`, not `FnMut`: the keystrokes it sends pass through it again while it runs.
    let keys = {
        let held = held.clone();
        Closure::<dyn Fn(web_sys::KeyboardEvent)>::new(move |e: web_sys::KeyboardEvent| {
            if !e.is_trusted() {
                return;
            }
            held.set((e.ctrl_key(), e.meta_key(), e.shift_key()));
            // Only keys meant for the canvas: an HTML field keeps the browser's own.
            if e.alt_key() || !on_page(e.target()) {
                return;
            }
            let shortcut = if mac {
                e.meta_key() && !e.ctrl_key()
            } else {
                e.ctrl_key() && !e.meta_key()
            };
            match letter(&e) {
                // Not prevented: the browser's paste event follows. A Mac's Ctrl+V is kept from
                // iced too, so it does not paste what an earlier paste left unread.
                Some('v') if shortcut || (mac && e.ctrl_key()) => e.stop_propagation(),
                // Chat's key, sent lowercase: the browser's "C" comes with its text, which a
                // field would type.
                Some('c') if e.shift_key() && (shortcut || (mac && e.ctrl_key())) => {
                    e.stop_propagation();
                    e.prevent_default();
                    if e.type_() == "keydown"
                        && !e.repeat()
                        && let Some(target) = canvas()
                    {
                        let modifiers = (e.ctrl_key(), e.meta_key(), true);
                        with_ctrl(&target, true, "c", "KeyC", modifiers);
                        with_ctrl(&target, false, "c", "KeyC", modifiers);
                    }
                }
                Some(letter @ ('a' | 'c' | 'x' | 'z' | 'y')) if mac && shortcut => {
                    e.stop_propagation();
                    e.prevent_default();
                    // The whole keystroke at once: ⌘ may be let go before the letter, and the
                    // letter's release would then come without it.
                    if e.type_() == "keydown"
                        && let Some(target) = canvas()
                    {
                        let key = if e.key().len() == 1 {
                            e.key()
                        } else {
                            letter.to_string()
                        };
                        let modifiers = (false, true, e.shift_key());
                        with_ctrl(&target, true, &key, &e.code(), modifiers);
                        with_ctrl(&target, false, &key, &e.code(), modifiers);
                    }
                }
                _ => {}
            }
        })
    };
    let paste = {
        let held = held.clone();
        Closure::<dyn Fn(web_sys::ClipboardEvent)>::new(move |e: web_sys::ClipboardEvent| {
            if !on_page(e.target()) {
                return;
            }
            // A picture or file has no text: nothing to paste (an empty paste would delete
            // the selection).
            let Some(text) = e
                .clipboard_data()
                .and_then(|d| d.get_data("text/plain").ok())
                .filter(|t| !t.is_empty())
            else {
                return;
            };
            e.prevent_default();
            iced_winit::clipboard::web::set_pasted(text);
            if let Some(target) = canvas() {
                let (ctrl, meta, shift) = held.get();
                let modifiers = (ctrl, meta, shift);
                with_ctrl(&target, true, "v", "KeyV", modifiers);
                with_ctrl(&target, false, "v", "KeyV", modifiers);
            }
        })
    };
    // A key let go in another tab or window never reaches the page.
    let blur = Closure::<dyn Fn()>::new(move || held.set((false, false, false)));
    let capture = web_sys::AddEventListenerOptions::new();
    capture.set_capture(true);
    for kind in ["keydown", "keyup"] {
        let _ = w.add_event_listener_with_callback_and_add_event_listener_options(
            kind,
            keys.as_ref().unchecked_ref(),
            &capture,
        );
    }
    let _ = w.add_event_listener_with_callback("paste", paste.as_ref().unchecked_ref());
    let _ = w.add_event_listener_with_callback("blur", blur.as_ref().unchecked_ref());
    // For the page's lifetime.
    keys.forget();
    paste.forget();
    blur.forget();
}

/// The canvas iced draws on: the focused one, else the first.
fn canvas() -> Option<web_sys::Element> {
    let doc = window()?.document()?;
    doc.active_element()
        .filter(|el| el.tag_name().eq_ignore_ascii_case("canvas"))
        .or_else(|| doc.query_selector("canvas").ok().flatten())
}

/// Whether an event is for the canvas: sent to it, or to the page with nothing focused.
fn on_page(target: Option<web_sys::EventTarget>) -> bool {
    target
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_none_or(|el| {
            matches!(
                el.tag_name().to_ascii_lowercase().as_str(),
                "canvas" | "body" | "html"
            )
        })
}

/// The letter of a shortcut: the one the layout gives the key, or, where that is no ASCII
/// character (a Cyrillic layout), the one printed on a US keyboard.
fn letter(e: &web_sys::KeyboardEvent) -> Option<char> {
    let key = e.key();
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii() => Some(c.to_ascii_lowercase()),
        (Some(_), None) => e
            .code()
            .strip_prefix("Key")
            .and_then(|c| c.chars().next())
            .map(|c| c.to_ascii_lowercase()),
        _ => None,
    }
}

/// A keystroke with Ctrl, which iced takes as its shortcut key in a browser, as a keyboard sends
/// it: Ctrl goes down first and up last. winit tells iced of a new modifier only after the key
/// that brought it, so a letter that came with Ctrl alone would reach iced without it. `held` is
/// (Ctrl, ⌘, Shift) as really held: a Ctrl that is held is neither pressed nor let go again.
fn with_ctrl(
    target: &web_sys::EventTarget,
    down: bool,
    key: &str,
    code: &str,
    (ctrl, meta, shift): (bool, bool, bool),
) {
    let kind = if down { "keydown" } else { "keyup" };
    let letter = key_event(kind, key, code, true, meta, shift);
    let events = match (ctrl, down) {
        (true, _) => vec![letter],
        (false, true) => vec![
            key_event(kind, "Control", "ControlLeft", true, meta, shift),
            letter,
        ],
        (false, false) => vec![
            letter,
            key_event(kind, "Control", "ControlLeft", false, meta, shift),
        ],
    };
    for event in events {
        let _ = target.dispatch_event(&event);
    }
}

fn key_event(
    kind: &str,
    key: &str,
    code: &str,
    ctrl: bool,
    meta: bool,
    shift: bool,
) -> web_sys::Event {
    let init = web_sys::KeyboardEventInit::new();
    init.set_key(key);
    init.set_code(code);
    init.set_ctrl_key(ctrl);
    init.set_meta_key(meta);
    init.set_shift_key(shift);
    init.set_bubbles(true);
    init.set_cancelable(true);
    web_sys::KeyboardEvent::new_with_keyboard_event_init_dict(kind, &init)
        .map(Into::into)
        .unwrap_or_else(|_| web_sys::Event::new(kind).expect("an event"))
}

fn write_clipboard(text: &str) {
    let Some(w) = window() else {
        return;
    };
    // `navigator.clipboard` exists only on a secure page (https or localhost).
    let navigator = w.navigator();
    if js_sys::Reflect::get(&navigator, &"clipboard".into()).is_ok_and(|c| !c.is_undefined()) {
        let written = navigator.clipboard().write_text(text);
        // A refusal (no focus, no permission) leaves the clipboard as it was; caught here so
        // it is not reported as an unhandled rejection.
        wasm_bindgen_futures::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(written).await;
        });
    }
}

/// Noto Color Emoji, put beside the page by `scripts/build-kumo-web.sh`: the browser gives a
/// canvas no system fonts, and in the wasm it would add 10 MB to every start.
pub async fn emoji_font(http: reqwest::Client) -> Option<Vec<u8>> {
    let page = url::Url::parse(&window()?.location().href().ok()?).ok()?;
    let fetched = async {
        http.get(page.join("NotoColorEmoji.ttf").ok()?)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .bytes()
            .await
            .ok()
    };
    let bytes = fetched.await;
    if bytes.is_none() {
        web_sys::console::warn_1(
            &"NotoColorEmoji.ttf did not load: emoji are drawn without colour".into(),
        );
    }
    Some(Vec::from(bytes?))
}
