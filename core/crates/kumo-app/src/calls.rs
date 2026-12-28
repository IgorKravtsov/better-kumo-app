//! Calls, as the official app has them: on a Floor you are in its Daily call, and you hear the
//! people in earshot (your room, or near you outside rooms). `kumo-core`'s call machine (the one
//! the phones use) runs it; `daily-sfu` on `webrtc-engine-libwebrtc` is the media, with no browser engine.
//!
//! The office hands out the Floor's Daily credentials in its `room` frame. Being in the call is
//! visible to colleagues, so it waits for the "Join calls" setting.
//!
//! The browser build has `daily` without `calls`: it joins for the participants' presence
//! (their microphones) although it has no media engine.
#![cfg_attr(not(feature = "daily"), allow(dead_code, unused_imports))]

use std::sync::{Arc, Mutex, Weak};

use kumo_core::call::{
    CallChanges, CallPorts, CallSession, CallSource, CallView, CallZone, Credentials, Grant,
    HandoffFailure, Mate, OfficeCallSource, RelayCalls, RenewOutcome,
};
use kumo_core::desktop::Presence;
use kumo_core::space::SpaceState;

use crate::backend::{Backend, Event};

#[cfg(feature = "daily")]
mod daily;
#[cfg(feature = "calls")]
mod heard;

/// Talking, hearing and video.
pub const AVAILABLE: bool = cfg!(feature = "calls");

/// Being in the call, media or not.
pub const JOINS: bool = cfg!(feature = "daily");

#[cfg_attr(feature = "calls", allow(dead_code))]
pub const UNAVAILABLE: &str = if JOINS && cfg!(target_arch = "wasm32") {
    "Talking and video are not in the browser version yet: use Kumo for macOS, Windows or Linux to talk and see people."
} else if JOINS {
    "Sound and video are not in this build of Kumo."
} else {
    "This Kumo is built without calls."
};

#[derive(Default)]
pub struct Calls {
    session: Mutex<Option<CallSession>>,
    /// Counts sessions started, so a late answer can tell whether its call is still the one on.
    sessions: std::sync::atomic::AtomicU64,
    #[cfg(feature = "daily")]
    media: Mutex<Option<Arc<Media>>>,
    #[cfg(feature = "calls")]
    engine: Mutex<Option<Arc<webrtc_engine_libwebrtc::WebRtcEngine>>>,
    /// The call's audio for meetings, tapped from the engine.
    #[cfg(feature = "calls")]
    heard: Arc<heard::Listener>,
    #[cfg(feature = "calls")]
    camera: Mutex<Option<crate::camera::Capture>>,
    /// None: the first camera listed.
    #[cfg(feature = "calls")]
    camera_device: Mutex<Option<String>>,
    /// The last remote frame shown per tile (and screen and Broadcast), to skip ones already shown.
    #[cfg(feature = "calls")]
    seen: Mutex<Seen>,
    /// Broadcasts watched as Agora audience, by `crate::broadcast::Wanted::key`, with their
    /// client's generation; dropping one leaves its channel.
    #[cfg(feature = "calls")]
    broadcasts: Mutex<std::collections::HashMap<String, (u64, agora_audience::Audience)>>,
    screen: std::sync::atomic::AtomicBool,
    /// A phone took the call over (the Relay's handoff); Kumo stays out until it gives it back.
    handed_off: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "calls")]
type Engine = webrtc_engine_libwebrtc::WebRtcEngine;
#[cfg(all(feature = "daily", not(feature = "calls")))]
type Engine = webrtc_engine::NoMedia;

#[cfg(feature = "daily")]
type Media = daily::DailyMedia<Engine>;

impl Calls {
    pub fn view(&self) -> CallView {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.as_ref().map(CallSession::view))
            .unwrap_or_default()
    }

    pub fn active(&self) -> bool {
        self.session.lock().is_ok_and(|s| s.is_some())
    }

    /// The call on now, by number (none while out of calls).
    pub fn session_number(&self) -> Option<u64> {
        self.active()
            .then(|| self.sessions.load(std::sync::atomic::Ordering::SeqCst))
    }

    pub fn handed_off(&self) -> bool {
        self.handed_off.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A phone takes the call: Kumo leaves it and stays out until `reclaim`.
    pub fn hand_off(&self) {
        self.handed_off
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.leave();
    }

    /// The phone is done; Kumo may join again (it does on the next office update when calls are
    /// on). False when no phone had it.
    pub fn reclaim(&self) -> bool {
        self.handed_off
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// New video frames since the last call, by census key: the people whose camera is on in
    /// `view`, and `me` with your own camera.
    /// Pictures are squares of `side` pixels (or their frame's height, if smaller); yours at
    /// most `own_max` (Settings → Calls → Your own camera).
    pub fn video_frames(
        &self,
        view: &CallView,
        me: Option<&str>,
        side: u32,
        own_max: u32,
        mirrored: bool,
    ) -> Vec<(String, u32, Vec<u8>)> {
        #[cfg(not(feature = "calls"))]
        {
            let _ = (view, me, side, own_max, mirrored);
            Vec::new()
        }
        #[cfg(feature = "calls")]
        {
            let mut out = Vec::new();
            let Ok(mut seen) = self.seen.lock() else {
                return out;
            };
            seen.keep_in(view);
            let engine = self.engine.lock().ok().and_then(|e| e.clone());
            if let Some(engine) = engine {
                let near = view
                    .tiles
                    .iter()
                    .filter(|t| t.has_camera && !t.is_local)
                    .filter_map(|t| Some((&t.key, t.participant_id.as_ref()?)));
                let far = view
                    .beyond
                    .iter()
                    .filter(|b| b.has_camera)
                    .map(|b| (&b.key, &b.participant_id));
                for (key, peer) in near.chain(far) {
                    let Some(frame) = engine.latest_frame(peer, "cam-video") else {
                        continue;
                    };
                    if !seen.fresh(key, frame.seq, false) {
                        continue;
                    }
                    if let Some((side, mut px)) =
                        square_thumb(frame.width, frame.height, &frame.data, side)
                    {
                        if mirrored {
                            mirror(side, &mut px);
                        }
                        out.push((key.clone(), side, px));
                    }
                }
            }
            if let (Some(me), Ok(capture)) = (me, self.camera.lock())
                && let Some((side, mut px)) = capture
                    .as_ref()
                    .and_then(|c| c.take_thumb(side.min(own_max)))
            {
                if mirrored {
                    mirror(side, &mut px);
                }
                out.push((me.to_string(), side, px));
            }
            out
        }
    }

    /// The call's audio for meetings, 16 kHz mono, by Daily participant (`None`: you), since
    /// the last poll. `capture` keeps the taps running; `false` stops them.
    pub fn heard(&self, capture: bool) -> Vec<crate::meetings::Heard> {
        #[cfg(feature = "calls")]
        {
            let Some(engine) = self.engine.lock().ok().and_then(|e| e.clone()) else {
                return Vec::new();
            };
            self.heard.listen(capture);
            if capture {
                engine.tap_remote_audio();
            } else {
                engine.stop_audio_taps();
            }
            self.heard
                .take()
                .into_iter()
                .map(|c| crate::meetings::Heard {
                    peer_id: c.peer_id,
                    at_ms: c.at_ms,
                    samples: c.samples,
                })
                .collect()
        }
        #[cfg(not(feature = "calls"))]
        {
            let _ = capture;
            Vec::new()
        }
    }

    /// Why meetings could not capture a voice since the last poll (your microphone did not open).
    pub fn meeting_error(&self) -> Option<String> {
        #[cfg(feature = "calls")]
        return self
            .engine
            .lock()
            .ok()
            .and_then(|e| e.clone())
            .and_then(|_| self.heard.take_error());
        #[cfg(not(feature = "calls"))]
        None
    }

    /// How many voices meetings capture now (remote people and your microphone).
    pub fn capturing(&self) -> usize {
        #[cfg(feature = "calls")]
        return self
            .engine
            .lock()
            .ok()
            .and_then(|e| e.clone())
            .map_or(0, |e| self.heard.capturing(e.audio_taps_running()));
        #[cfg(not(feature = "calls"))]
        0
    }

    pub fn sharing_screen(&self) -> bool {
        self.screen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Joins the Floor's call once the office has given its credentials.
    #[cfg(not(feature = "daily"))]
    pub fn start(&self, _: &Arc<Backend>) {}

    /// The microphones and speakers by name, or none in a build without calls.
    #[cfg(feature = "calls")]
    pub fn devices(&self, backend: &Arc<Backend>) -> (Vec<String>, Vec<String>) {
        let engine = self.engine(backend);
        let names = |list: Vec<webrtc_engine_libwebrtc::AudioDevice>| {
            list.into_iter().map(|d| d.name).collect::<Vec<_>>()
        };
        (
            names(engine.recording_devices()),
            names(engine.playout_devices()),
        )
    }

    #[cfg(not(feature = "calls"))]
    #[allow(dead_code)]
    pub fn devices(&self, _: &Arc<Backend>) -> (Vec<String>, Vec<String>) {
        (Vec::new(), Vec::new())
    }

    /// Capture may have opened before macOS allowed the microphone.
    pub fn restart_recording(&self) {
        #[cfg(feature = "calls")]
        if let Some(engine) = self.engine.lock().ok().and_then(|e| e.clone()) {
            engine.restart_recording();
        }
    }

    pub fn recording_state(&self) -> Option<String> {
        #[cfg(feature = "calls")]
        return self
            .engine
            .lock()
            .ok()
            .and_then(|e| e.clone())
            .map(|e| e.recording_state());
        #[cfg(not(feature = "calls"))]
        None
    }

    /// Uses these devices by name; `None` or a name no longer there keeps the current one.
    pub fn use_devices(&self, backend: &Arc<Backend>, mic: Option<&str>, speaker: Option<&str>) {
        #[cfg(feature = "calls")]
        {
            let engine = self.engine(backend);
            if let Some(d) =
                mic.and_then(|n| engine.recording_devices().into_iter().find(|d| d.name == n))
            {
                engine.set_recording_device(&d.guid);
            }
            if let Some(d) =
                speaker.and_then(|n| engine.playout_devices().into_iter().find(|d| d.name == n))
            {
                engine.set_playout_device(&d.guid);
            }
        }
        #[cfg(not(feature = "calls"))]
        let _ = (backend, mic, speaker);
    }

    /// libwebrtc's engine, made on first use (it costs memory, so not before calls are on).
    #[cfg(feature = "calls")]
    fn engine(&self, backend: &Arc<Backend>) -> Arc<webrtc_engine_libwebrtc::WebRtcEngine> {
        let mut slot = self.engine.lock().expect("engine");
        slot.get_or_insert_with(|| {
            let engine = webrtc_engine_libwebrtc::WebRtcEngine::new(backend.handle());
            engine.set_audio_tap(Some(self.heard.clone()), kumo_meetings::pcm::RATE, 1);
            engine
        })
        .clone()
    }

    /// Joins the Floor's call once the office has given its credentials.
    #[cfg(feature = "daily")]
    pub fn start(&self, backend: &Arc<Backend>) {
        let Ok(mut slot) = self.session.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        let Ok(mut media) = self.media.lock() else {
            return;
        };
        // A port of its own for each session: their call machines count attempts from 1 each,
        // so a shared port mixed up the leaving session's attempt with the new one's.
        let media = media
            .insert({
                #[cfg(feature = "calls")]
                let engine = Some(self.engine(backend));
                #[cfg(not(feature = "calls"))]
                let engine = None;
                let media = daily::DailyMedia::<Engine>::new(
                    backend.runtime(),
                    backend.http.clone(),
                    engine,
                );
                let weak = Arc::downgrade(backend);
                media.set_recording_listener(Some(Arc::new(move |news| {
                    use crate::present::RecordingNews;
                    use daily_sfu::recording::RecordingEvent as E;
                    let news = match news {
                        E::Started {
                            recording_id,
                            instance_id,
                            started_by,
                            recorded,
                        } => RecordingNews::Started {
                            recording_id,
                            instance_id,
                            started_by,
                            recorded,
                        },
                        E::Stopped { instance_id } => RecordingNews::Stopped { instance_id },
                        E::Error {
                            instance_id,
                            message,
                        } => RecordingNews::Error {
                            instance_id,
                            message,
                        },
                    };
                    if let Some(b) = weak.upgrade() {
                        b.notify(Event::Recording(news));
                    }
                })));
                Arc::new(media)
            })
            .clone();
        let weak = Arc::downgrade(backend);
        let ports = CallPorts {
            media,
            office: Arc::new(Office(weak.clone())),
            relay: Arc::new(NoRelay),
            changes: Arc::new(Changes(weak)),
        };
        let _rt = backend.enter();
        self.sessions
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *slot = Some(CallSession::start(
            CallSource::Office,
            ports,
            backend.runtime(),
        ));
    }

    pub fn leave(&self) {
        self.screen
            .store(false, std::sync::atomic::Ordering::SeqCst);
        #[cfg(feature = "calls")]
        if let Ok(mut c) = self.camera.lock() {
            *c = None;
        }
        if let Some(session) = self.session.lock().ok().and_then(|mut s| s.take()) {
            session.leave();
        }
    }

    /// Without media nothing is turned on: colleagues would see a microphone that carries no sound.
    pub fn set_mic(&self, on: bool) {
        let on = on && AVAILABLE;
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.set_mic(on);
        }
    }

    /// The camera on or off: its track in the call, and the capture that feeds it.
    pub fn set_camera(&self, backend: &Arc<Backend>, on: bool) {
        #[cfg(not(feature = "calls"))]
        let _ = backend;
        let on = on && AVAILABLE;
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.set_camera(on);
        }
        #[cfg(feature = "calls")]
        self.capture(backend, on);
    }

    #[cfg(feature = "calls")]
    fn capture(&self, backend: &Arc<Backend>, on: bool) {
        if let Ok(mut capture) = self.camera.lock() {
            *capture = None;
            let engine = self.engine.lock().ok().and_then(|e| e.clone());
            if on && let Some(engine) = engine {
                let device = self.camera_device.lock().ok().and_then(|d| d.clone());
                let weak = Arc::downgrade(backend);
                *capture = Some(crate::camera::Capture::start(
                    engine,
                    device,
                    move |problem| {
                        if let Some(b) = weak.upgrade() {
                            b.notify(Event::CallProblem(problem));
                        }
                    },
                ));
            }
        }
    }

    /// A camera that is on restarts on the new device, or on the chosen one when it had to
    /// fall back to another (it was gone or busy when it opened).
    pub fn use_camera(&self, backend: &Arc<Backend>, device: Option<String>) {
        #[cfg(feature = "calls")]
        {
            let changed = self
                .camera_device
                .lock()
                .is_ok_and(|mut d| std::mem::replace(&mut *d, device.clone()) != device);
            if self.camera_on() && (changed || device.is_some() && self.camera_in_use() != device) {
                self.capture(backend, true);
            }
        }
        #[cfg(not(feature = "calls"))]
        let _ = (backend, device);
    }

    /// The camera capturing now, once it opened.
    pub fn camera_in_use(&self) -> Option<String> {
        #[cfg(feature = "calls")]
        return self.camera.lock().ok()?.as_ref()?.opened();
        #[cfg(not(feature = "calls"))]
        None
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn cameras(&self) -> Vec<String> {
        #[cfg(feature = "calls")]
        return crate::camera::cameras();
        #[cfg(not(feature = "calls"))]
        Vec::new()
    }

    /// What others (and you) see behind you from now on, the camera on or not.
    pub fn set_camera_background(
        &self,
        kind: crate::settings::CameraBackground,
        picture: Option<Arc<image::RgbaImage>>,
    ) {
        #[cfg(feature = "calls")]
        crate::camera_effect::set(kind, picture);
        #[cfg(not(feature = "calls"))]
        let _ = (kind, picture);
    }

    pub fn camera_on(&self) -> bool {
        #[cfg(feature = "calls")]
        return self.camera.lock().is_ok_and(|c| c.is_some());
        #[cfg(not(feature = "calls"))]
        false
    }

    /// The screens and windows Present can share (empty without calls, or where the system
    /// lists none).
    pub fn share_sources(&self, backend: &Arc<Backend>) -> Vec<ShareSource> {
        #[cfg(feature = "calls")]
        {
            self.engine(backend)
                .screen_sources()
                .into_iter()
                .map(|s| ShareSource {
                    window: s.window,
                    id: s.id,
                    title: s.title,
                })
                .collect()
        }
        #[cfg(not(feature = "calls"))]
        {
            let _ = backend;
            Vec::new()
        }
    }

    /// The shared screen gives pictures: chosen in the system's picker, if it asked.
    pub fn screen_live(&self) -> bool {
        #[cfg(feature = "calls")]
        {
            self.sharing_screen()
                && self
                    .engine
                    .lock()
                    .ok()
                    .and_then(|e| e.clone())
                    .is_some_and(|e| e.screen_live())
        }
        #[cfg(not(feature = "calls"))]
        self.sharing_screen()
    }

    /// Shares a screen or window (`None`: the system's own picker, or the main screen).
    pub fn share(&self, backend: &Arc<Backend>, source: Option<ShareSource>, max_height: u32) {
        #[cfg(feature = "calls")]
        self.engine(backend).set_screen_max_height(max_height);
        #[cfg(feature = "calls")]
        self.engine(backend).set_screen_choice(match source {
            Some(s) => webrtc_engine_libwebrtc::ScreenChoice::Source(
                webrtc_engine_libwebrtc::ScreenSource {
                    window: s.window,
                    id: s.id,
                    title: s.title,
                },
            ),
            None => webrtc_engine_libwebrtc::ScreenChoice::System,
        });
        #[cfg(not(feature = "calls"))]
        let _ = (backend, source, max_height);
        self.set_screen_share(true);
    }

    /// The shared screen's resolution, changed while it is shared too (see `ScreenQuality`).
    pub fn set_screen_max_height(&self, max_height: u32) {
        #[cfg(feature = "calls")]
        if let Some(engine) = self.engine.lock().ok().and_then(|e| e.clone()) {
            engine.set_screen_max_height(max_height);
        }
        #[cfg(not(feature = "calls"))]
        let _ = max_height;
    }

    /// Whom you hear among the people in earshot, as the web client sets each one's volume:
    /// nobody when your sound is off (deafened), and not the camera presenters of a Broadcast
    /// (by census key; their voice comes with the Broadcast).
    pub fn set_audio_rules(&self, view: &CallView, deafened: bool, presenters: &[&str]) {
        #[cfg(feature = "calls")]
        if let Some(engine) = self.engine.lock().ok().and_then(|e| e.clone()) {
            let silenced = view
                .tiles
                .iter()
                .filter(|t| !t.is_local && presenters.contains(&t.key.as_str()))
                .filter_map(|t| t.participant_id.clone())
                .collect();
            engine.set_audio_rules(deafened, silenced);
        }
        #[cfg(not(feature = "calls"))]
        let _ = (view, deafened, presenters);
    }

    pub fn set_screen_share(&self, on: bool) {
        let on = on && AVAILABLE;
        self.screen.store(on, std::sync::atomic::Ordering::SeqCst);
        #[cfg(feature = "calls")]
        if let Ok(m) = self.media.lock()
            && let Some(m) = m.as_ref()
        {
            m.set_screen_share(on);
        }
    }

    /// Kumo decodes no video it does not show.
    pub fn camera_video(
        &self,
        from: Option<std::collections::BTreeSet<String>>,
        layer: u8,
        screens: std::collections::BTreeSet<String>,
    ) {
        #[cfg(feature = "calls")]
        if let Ok(m) = self.media.lock()
            && let Some(m) = m.as_ref()
        {
            m.camera_video(daily_sfu::call::CameraVideo {
                from,
                screens,
                spatial_layer: Some(layer),
            });
        }
        #[cfg(not(feature = "calls"))]
        let _ = (from, layer, screens);
    }

    /// The latest frame of your own screen share, as [`Self::screen_frame`].
    pub fn own_screen_frame(&self, max_width: u32, again: bool) -> Option<(u32, u32, Vec<u8>)> {
        #[cfg(feature = "calls")]
        {
            self.screen_frame(webrtc_engine_libwebrtc::LOCAL_PEER, max_width, again)
        }
        #[cfg(not(feature = "calls"))]
        {
            let _ = (max_width, again);
            None
        }
    }

    /// The latest frame of someone's screen share (their Daily participant id), at most
    /// `max_width` pixels wide, when it is a new one (or, `again`, the caller has none to show):
    /// `(width, height, rgba)`.
    pub fn screen_frame(
        &self,
        peer: &str,
        max_width: u32,
        again: bool,
    ) -> Option<(u32, u32, Vec<u8>)> {
        #[cfg(feature = "calls")]
        {
            let engine = self.engine.lock().ok().and_then(|e| e.clone())?;
            let frame = engine.latest_frame(peer, "screen-video")?;
            if let Ok(mut seen) = self.seen.lock()
                && !seen.fresh(&format!("{SCREEN}{peer}"), frame.seq, again)
            {
                return None;
            }
            scaled(frame.width, frame.height, &frame.data, max_width)
        }
        #[cfg(not(feature = "calls"))]
        {
            let _ = (peer, max_width, again);
            None
        }
    }

    /// Forgets which frames were shown, so each picture asked for next is given, changed or not.
    pub fn forget_frames(&self) {
        #[cfg(feature = "calls")]
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Seen::default();
        }
    }

    /// Starts a cloud recording of the call (Daily's, as Kumospace records); false when not
    /// in a call.
    pub fn start_recording(&self, instance_id: &str) -> bool {
        #[cfg(feature = "calls")]
        return self
            .media
            .lock()
            .ok()
            .and_then(|m| m.clone())
            .is_some_and(|m| m.start_recording(instance_id));
        #[cfg(not(feature = "calls"))]
        {
            let _ = instance_id;
            false
        }
    }

    pub fn stop_recording(&self, instance_id: &str) {
        #[cfg(feature = "calls")]
        if let Some(m) = self.media.lock().ok().and_then(|m| m.clone()) {
            m.stop_recording(instance_id);
        }
        #[cfg(not(feature = "calls"))]
        let _ = instance_id;
    }

    /// Watches these Broadcasts (joining their Agora channels as audience on the call's
    /// engine) and leaves any other.
    pub fn sync_broadcasts(&self, backend: &Arc<Backend>, watch: &[crate::broadcast::Watch]) {
        #[cfg(feature = "calls")]
        {
            let Ok(mut open) = self.broadcasts.lock() else {
                return;
            };
            open.retain(|key, (generation, _)| {
                watch
                    .iter()
                    .any(|w| &w.wanted.key == key && w.generation == *generation)
            });
            for crate::broadcast::Watch {
                wanted: w,
                generation,
            } in watch
            {
                let generation = *generation;
                if open.contains_key(&w.key) {
                    continue;
                }
                let mut options = agora_audience::AudienceOptions::new(
                    &w.channel.app_id,
                    &w.channel.channel,
                    &w.channel.token,
                    &w.uid,
                    &crate::broadcast::peer_prefix(w.kind, generation),
                );
                options.access_points.http = backend.http.clone();
                options.browser = agora_user_agent();
                let engine = self.engine(backend);
                let _rt = backend.handle().enter();
                let (audience, mut events) = agora_audience::Audience::join(engine, options);
                let weak = Arc::downgrade(backend);
                let key = w.key.clone();
                backend.handle().spawn(async move {
                    while let Some(e) = events.recv().await {
                        let Some(backend) = weak.upgrade() else { break };
                        if let Some(event) = viewer_event(e) {
                            backend.notify(Event::Broadcast {
                                key: key.clone(),
                                generation,
                                event,
                            });
                        }
                    }
                });
                open.insert(w.key.clone(), (generation, audience));
            }
        }
        #[cfg(not(feature = "calls"))]
        let _ = (backend, watch);
    }

    /// Takes the office's state again at `at` (a Broadcast hold's deadline), news or not.
    pub fn wake_broadcasts_at(&self, backend: &Arc<Backend>, at: web_time::Instant) {
        #[cfg(feature = "calls")]
        {
            let weak = Arc::downgrade(backend);
            backend.handle().spawn(async move {
                tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                if let Some(backend) = weak.upgrade() {
                    backend.notify(Event::SpaceChanged);
                }
            });
        }
        #[cfg(not(feature = "calls"))]
        let _ = (backend, at);
    }

    /// Leaves one Broadcast, so the next [`Self::sync_broadcasts`] joins it again.
    pub fn forget_broadcast(&self, key: &str) {
        #[cfg(feature = "calls")]
        if let Ok(mut open) = self.broadcasts.lock() {
            open.remove(key);
        }
        #[cfg(not(feature = "calls"))]
        let _ = key;
    }

    /// Leaves every Broadcast (signing out).
    pub fn stop_broadcasts(&self) {
        #[cfg(feature = "calls")]
        if let Ok(mut open) = self.broadcasts.lock() {
            open.clear();
        }
    }

    /// Broadcasts' audio off (your sound off, or muted) or on.
    pub fn set_broadcast_muted(&self, muted: bool) {
        #[cfg(feature = "calls")]
        if let Some(engine) = self.engine.lock().ok().and_then(|e| e.clone()) {
            engine.set_group_muted(crate::broadcast::PEER_PREFIX, muted);
        }
        #[cfg(not(feature = "calls"))]
        let _ = muted;
    }

    /// A Broadcast presenter's newest picture (their engine peer id), at most `max_width`
    /// wide, when it is a new one (or, `again`, the caller has none of theirs to show):
    /// `(width, height, rgba)`.
    pub fn broadcast_frame(
        &self,
        peer: &str,
        max_width: u32,
        again: bool,
    ) -> Option<(u32, u32, Vec<u8>)> {
        #[cfg(feature = "calls")]
        {
            let engine = self.engine.lock().ok().and_then(|e| e.clone())?;
            let frame = engine.latest_frame(peer, agora_audience::client::VIDEO_TAG)?;
            if let Ok(mut seen) = self.seen.lock()
                && !seen.fresh(&format!("{BROADCAST}{peer}"), frame.seq, again)
            {
                return None;
            }
            scaled(frame.width, frame.height, &frame.data, max_width)
        }
        #[cfg(not(feature = "calls"))]
        {
            let _ = (peer, max_width, again);
            None
        }
    }

    /// The office moved on (people walked, credentials arrived): who to hear may have changed.
    pub fn office_changed(&self) {
        if let Ok(s) = self.session.lock()
            && let Some(s) = s.as_ref()
        {
            s.office_changed();
        }
    }
}

/// What Kumo tells Agora's gateway it is (`browser`): an honest user agent, Kumo on which system.
#[cfg(feature = "calls")]
fn agora_user_agent() -> String {
    format!(
        "Kumo/{} ({}; libwebrtc) AgoraWebSDK-compatible/{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        agora_audience::ap::SDK_VERSION
    )
}

/// The Agora audience client's news as the Broadcast window takes it.
#[cfg(feature = "calls")]
fn viewer_event(e: agora_audience::AudienceEvent) -> Option<crate::broadcast::ViewerEvent> {
    use crate::broadcast::{TrackView, ViewerEvent};
    use agora_audience::AudienceEvent as A;
    Some(match e {
        A::Connecting => ViewerEvent::Connecting,
        A::Connected => ViewerEvent::Connected,
        A::Reconnecting { .. } => ViewerEvent::Reconnecting,
        A::Tracks(tracks) => ViewerEvent::Tracks(
            tracks
                .into_iter()
                .map(|t| TrackView {
                    user: t.user,
                    video: t.kind == agora_audience::Kind::Video,
                    peer_id: t.peer_id,
                    muted: t.muted,
                })
                .collect(),
        ),
        // Kumospace's web client does not renew Broadcast tokens either.
        A::TokenWillExpire => return None,
        A::Ended { reason } => ViewerEvent::Ended(reason),
    })
}

/// `Seen`'s keys of screens (`screen:<Daily participant id>`; yours `screen:`, as the engine's
/// `LOCAL_PEER` is empty) and Broadcast pictures (`broadcast:<engine peer id>`); a camera's is its
/// census key.
#[cfg(feature = "calls")]
const SCREEN: &str = "screen:";
#[cfg(feature = "calls")]
const BROADCAST: &str = "broadcast:";

/// The engine's frame number last handed out per picture, so an unchanged frame is not scaled
/// (and drawn) again at each video tick. Frame numbers are unique across tracks, so a restarted
/// share or a new track (of any size) always comes as new.
#[cfg(feature = "calls")]
#[derive(Default)]
struct Seen(std::collections::HashMap<String, u64>);

#[cfg(feature = "calls")]
impl Seen {
    /// Whether frame `seq` under `key` is to be handed out: a new one, or `again` (the caller
    /// has nothing of it to show, as when a view opens). Remembered as handed out.
    fn fresh(&mut self, key: &str, seq: u64, again: bool) -> bool {
        match self.0.get_mut(key) {
            Some(last) if *last == seq => again,
            Some(last) => {
                *last = seq;
                true
            }
            None => {
                self.0.insert(key.to_string(), seq);
                true
            }
        }
    }

    /// Keeps the cameras and screens of the people in `view`, your own screen (`LOCAL_PEER` is
    /// no one in `view`) and Broadcasts (few and small: they stay until `forget_frames`).
    fn keep_in(&mut self, view: &CallView) {
        self.0.retain(|key, _| {
            if key.starts_with(BROADCAST) {
                return true;
            }
            match key.strip_prefix(SCREEN) {
                Some(webrtc_engine_libwebrtc::LOCAL_PEER) => true,
                Some(peer) => {
                    view.tiles
                        .iter()
                        .any(|t| t.participant_id.as_deref() == Some(peer))
                        || view.beyond.iter().any(|b| b.participant_id == peer)
                }
                None => {
                    view.tiles.iter().any(|t| t.key == *key)
                        || view.beyond.iter().any(|b| b.key == *key)
                }
            }
        });
    }
}

/// A screen or a window that Present can share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSource {
    pub window: bool,
    pub id: u64,
    pub title: String,
}

/// Video in an avatar: a square from the middle of the frame, at most `max` pixels a side
/// (avatars are small; a full frame per person costs memory and upload time for nothing).
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub fn square_thumb(width: u32, height: u32, rgba: &[u8], max: u32) -> Option<(u32, Vec<u8>)> {
    let side = width.min(height);
    if side == 0 || rgba.len() < (width * height * 4) as usize {
        return None;
    }
    let at = ((width - side) / 2, (height - side) / 2);
    let (out, _, pixels) = scaled_part(width, rgba, at, (side, side), max);
    Some((out, pixels))
}

/// A frame shrunk to at most `max_width` pixels wide. Each pixel is the average of the ones it
/// stands for: picking one of them instead tore up the small text of a shared screen.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
pub fn scaled(width: u32, height: u32, rgba: &[u8], max_width: u32) -> Option<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
        return None;
    }
    Some(scaled_part(width, rgba, (0, 0), (width, height), max_width))
}

/// [`scaled`] of the `size` part at `at` of a frame `stride` pixels wide, so a part needs no copy
/// first. The caller checks that the part is inside the frame and not empty.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
fn scaled_part(
    stride: u32,
    rgba: &[u8],
    at: (u32, u32),
    size: (u32, u32),
    max_width: u32,
) -> (u32, u32, Vec<u8>) {
    let ((x_at, y_at), (width, height)) = (at, size);
    debug_assert!(
        x_at + width <= stride
            && (y_at + height) as usize * stride as usize * 4 <= rgba.len()
            && width > 0
            && height > 0
    );
    let row_of = |y: u32| ((y_at + y) as usize * stride as usize + x_at as usize) * 4;
    if width <= max_width {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let row = row_of(y);
            pixels.extend_from_slice(&rgba[row..row + width as usize * 4]);
        }
        return (width, height, pixels);
    }
    let (w, h) = (
        max_width,
        (height as u64 * max_width as u64 / width as u64).max(1) as u32,
    );
    let span = |i: u32, out: u32, of: u32| {
        let a = (u64::from(i) * u64::from(of) / u64::from(out)) as u32;
        let b = ((u64::from(i) + 1) * u64::from(of) / u64::from(out)) as u32;
        (a, b.max(a + 1).min(of))
    };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let (y0, y1) = span(y, h, height);
        for x in 0..w {
            let (x0, x1) = span(x, w, width);
            let mut sum = [0u32; 4];
            for sy in y0..y1 {
                let row = row_of(sy);
                for sx in x0..x1 {
                    let i = row + sx as usize * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(rgba[i + c]);
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            pixels.extend(sum.iter().map(|v| ((v + n / 2) / n) as u8));
        }
    }
    (w, h, pixels)
}

/// The side of a video thumbnail; avatars are 80 px on screen at most, so 2× for retina.
pub const THUMB: u32 = 160;

/// Who you hear, as the official app decides it: everyone in your room, or, outside rooms,
/// everyone within the Floor's audio range who is outside rooms too.
pub fn earshot_zone(state: &SpaceState) -> CallZone {
    let mate = |a: &kumo_core::space::Avatar| Mate {
        key: a.id.clone(),
        name: a.name.clone(),
        avatar: a.avatar_url.clone(),
        presence: Presence::of(a.availability.parse().ok(), false),
    };
    let map = &state.map;
    let me = map.me();
    let room_name = me
        .and_then(|m| m.zone_id.as_ref())
        .and_then(|z| map.zones.get(z))
        .map(|z| z.name.clone())
        .or_else(|| map.current_floor().map(|f| f.name.clone()))
        .unwrap_or_default();
    CallZone {
        room_name,
        me: me.map(mate),
        mates: map.in_earshot().into_iter().map(mate).collect(),
    }
}

struct Office(Weak<Backend>);

impl OfficeCallSource for Office {
    fn credentials(&self) -> Option<Credentials> {
        self.0.upgrade()?.space_snapshot_quiet()?.call_credentials()
    }

    fn zone(&self) -> CallZone {
        self.0
            .upgrade()
            .and_then(|b| b.space_snapshot_quiet())
            .map(|s| earshot_zone(&s))
            .unwrap_or_default()
    }

    fn refresh_token(&self) {
        if let Some(b) = self.0.upgrade() {
            b.send(kumo_core::ClientOp::RefreshDailyToken);
        }
    }

    /// Leaving the call doesn't leave the office: Kumo is the office.
    fn leave(&self) {}
}

/// Kumo is the desktop; there is no other one to take a call over from.
struct NoRelay;

impl RelayCalls for NoRelay {
    fn handoff(&self) -> kumo_core::platform::BoxFuture<'static, Result<Grant, HandoffFailure>> {
        Box::pin(async { Err(HandoffFailure::Unreachable) })
    }

    fn renew(&self, _: String) -> kumo_core::platform::BoxFuture<'static, RenewOutcome> {
        Box::pin(async { RenewOutcome::Unreachable })
    }

    fn reclaim(&self, _: String) -> kumo_core::platform::BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn zone(&self) -> kumo_core::platform::BoxFuture<'static, Option<CallZone>> {
        Box::pin(async { None })
    }
}

struct Changes(Weak<Backend>);

impl CallChanges for Changes {
    fn call_changed(&self) {
        if let Some(b) = self.0.upgrade() {
            b.notify(Event::CallChanged);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumo_core::space::{Avatar, FloorMap};

    fn avatar(id: &str, x: f64, zone: Option<&str>, is_self: bool) -> (String, Avatar) {
        (
            id.into(),
            Avatar {
                id: id.into(),
                uid: format!("uid-{id}"),
                name: id.to_uppercase(),
                avatar_url: String::new(),
                availability: "available".into(),
                x,
                y: 0.0,
                zone_id: zone.map(Into::into),
                floor_id: None,
                emoji: None,
                hand_raised: false,
                is_self,
                ..Avatar::default()
            },
        )
    }

    #[test]
    fn a_frame_shrinks_by_averaging_and_a_small_one_stays_as_it_is() {
        // 4×2: black and white columns; halved, each pixel is their grey.
        let px: Vec<u8> = (0..8)
            .flat_map(|i| {
                let v = if i % 2 == 0 { 0 } else { 255 };
                [v, v, v, 255]
            })
            .collect();
        let (w, h, out) = scaled(4, 2, &px, 2).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&out[..4], &[128, 128, 128, 255]);
        assert_eq!(scaled(4, 2, &px, 4).unwrap().2, px);
    }

    #[test]
    fn video_thumbs_are_the_middle_square_scaled_down() {
        // 4×2: left column red, middle two green, right column blue.
        let px = |r, g, b| [r, g, b, 255u8];
        let row: Vec<u8> = [px(255, 0, 0), px(0, 255, 0), px(0, 255, 0), px(0, 0, 255)].concat();
        let frame = [row.clone(), row].concat();
        let (side, out) = square_thumb(4, 2, &frame, 160).unwrap();
        assert_eq!(side, 2);
        assert!(
            out.chunks(4).all(|p| p == [0, 255, 0, 255]),
            "only the middle"
        );
        let big = vec![7u8; 640 * 480 * 4];
        let (side, out) = square_thumb(640, 480, &big, 160).unwrap();
        assert_eq!((side, out.len()), (160, 160 * 160 * 4));
        assert!(square_thumb(4, 4, &[0; 3], 160).is_none());
    }

    #[test]
    fn a_part_scales_as_a_copy_of_it_would() {
        let (w, h) = (37u32, 23u32);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let (at, size) = ((5, 3), (17, 17));
        let mut part = Vec::new();
        for y in at.1..at.1 + size.1 {
            let row = ((y * w + at.0) * 4) as usize;
            part.extend_from_slice(&px[row..row + (size.0 * 4) as usize]);
        }
        for max in [5, 16, 17, 40] {
            assert_eq!(
                scaled_part(w, &px, at, size, max),
                scaled(size.0, size.1, &part, max).unwrap(),
                "at most {max} wide"
            );
        }
    }

    /// Your own screen's frames are kept under `screen:` (the engine's `LOCAL_PEER` is ""), a
    /// key no one in the call has: forgotten at each tick, the same frame was scaled again and
    /// drawn as new 15 times a second while you presented. Broadcasts' alike.
    #[cfg(feature = "calls")]
    #[test]
    fn an_unchanged_frame_of_your_screen_or_a_broadcast_is_not_handed_out_again() {
        let view = CallView::default();
        let own = format!("{SCREEN}{}", webrtc_engine_libwebrtc::LOCAL_PEER);
        let broadcast = format!("{BROADCAST}agora-7");
        let mut seen = Seen::default();
        for key in [&own, &broadcast] {
            assert!(seen.fresh(key, 10, false), "{key}: the first frame");
            seen.keep_in(&view);
            assert!(
                !seen.fresh(key, 10, false),
                "{key}: the same frame, a tick later"
            );
            assert!(
                seen.fresh(key, 10, true),
                "{key}: again, for a view just opened"
            );
            seen.keep_in(&view);
            assert!(seen.fresh(key, 11, false), "{key}: a new frame");
        }
        seen.fresh("screen:gone", 3, false);
        seen.fresh("cam-of-someone-gone", 3, false);
        seen.keep_in(&view);
        assert!(
            seen.fresh("screen:gone", 3, false),
            "a peer gone is forgotten"
        );
        assert!(seen.fresh("cam-of-someone-gone", 3, false));
    }

    #[test]
    fn hears_the_people_near_you_outside_rooms_and_your_room_inside_one() {
        let mut map = FloorMap {
            self_id: Some("me".into()),
            ..FloorMap::default()
        };
        map.avatars = [
            avatar("me", 0.0, None, true),
            avatar("near", 50.0, None, false),
            avatar("far", 100_000.0, None, false),
            avatar("in-room", 10.0, Some("z"), false),
        ]
        .into_iter()
        .collect();
        let state = SpaceState {
            map: map.clone(),
            ..SpaceState::default()
        };
        let zone = earshot_zone(&state);
        let keys: Vec<_> = zone.mates.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["near"]);
        assert_eq!(zone.me.map(|m| m.name), Some("ME".into()));

        map.avatars.get_mut("me").unwrap().zone_id = Some("z".into());
        let state = SpaceState {
            map,
            ..SpaceState::default()
        };
        let keys: Vec<_> = earshot_zone(&state)
            .mates
            .iter()
            .map(|m| m.key.clone())
            .collect();
        assert_eq!(keys, ["in-room"]);
    }
}

/// Flips a square RGBA picture left to right: everyone's camera shows as in a mirror, as the
/// official app's "Mirror videos" (on by default) shows them; the video sent to others stays as
/// the camera takes it.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
fn mirror(side: u32, px: &mut [u8]) {
    for row in px.chunks_exact_mut(side as usize * 4) {
        let pixels = side as usize;
        for i in 0..pixels / 2 {
            let (a, b) = (i * 4, (pixels - 1 - i) * 4);
            for c in 0..4 {
                row.swap(a + c, b + c);
            }
        }
    }
}

#[cfg(test)]
mod mirror_tests {
    #[test]
    fn your_own_camera_is_shown_as_in_a_mirror() {
        let mut px = vec![1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4];
        super::mirror(2, &mut px);
        assert_eq!(px, [2, 2, 2, 2, 1, 1, 1, 1, 4, 4, 4, 4, 3, 3, 3, 3]);
    }
}
