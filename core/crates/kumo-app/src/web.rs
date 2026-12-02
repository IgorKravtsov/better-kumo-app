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
