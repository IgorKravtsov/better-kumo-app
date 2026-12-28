//! The Floor's call, its pop-out window and the Broadcasts.

use std::collections::HashSet;

use web_time::Instant;

use iced::{Task, window};
use kumo_core::ClientOp;

use super::{App, DeviceMenu, Message, Screen};

/// An open microphone prompt: its number, and the call it was asked in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MicAsk {
    pub ask: u64,
    pub call: Option<u64>,
}

/// Whether macOS's answer to prompt `ask` may still turn the microphone on.
fn grant_applies(pending: Option<MicAsk>, ask: u64, call_now: Option<u64>) -> bool {
    pending.is_some_and(|p| p.ask == ask && p.call == call_now)
}

const MIC_REFUSED: &str = "Kumo may not use the microphone: allow it in System Settings → Privacy & Security → Microphone, then turn the microphone on again.";

/// Who started the cloud recordings running in the call, by census key: you for yours once
/// Kumospace took it, the others by their call session wherever they are.
fn recorders(
    call: &kumo_core::call::CallView,
    present: &crate::present::Present,
    self_id: Option<&str>,
) -> Vec<String> {
    if call.phase != kumo_core::call::CallPhase::Joined {
        return Vec::new();
    }
    let key_of = |session: &str| {
        call.sessions
            .iter()
            .find(|(s, _)| s == session)
            .map(|(_, key)| key.clone())
            // The demo's made-up call has tiles but no sessions.
            .or_else(|| {
                call.tiles
                    .iter()
                    .find(|t| t.participant_id.as_deref() == Some(session))
                    .map(|t| t.key.clone())
            })
    };
    let mine = present
        .recording
        .as_ref()
        .filter(|r| r.recording_id.is_some())
        .and(self_id)
        .map(String::from);
    let mut keys: Vec<String> = present
        .others_recording
        .iter()
        .filter_map(|r| key_of(r.started_by.as_deref()?))
        .chain(mine)
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// The call's speakers and the people in it with their microphone off, by census key.
fn call_marks(call: &kumo_core::call::CallView) -> (Vec<String>, Vec<String>) {
    if call.phase != kumo_core::call::CallPhase::Joined {
        return Default::default();
    }
    let keys = |keep: fn(&kumo_core::call::CallTile) -> bool| {
        call.tiles
            .iter()
            .filter(|t| keep(t))
            .map(|t| t.key.clone())
            .collect()
    };
    (keys(|t| t.speaking), call.muted.clone())
}

impl App {
    /// Opens or closes the call's pop-out window: small, above other windows, in the top
    /// right corner of the screen.
    pub(super) fn toggle_pip(&mut self) -> Task<Message> {
        if let Some(id) = self.pip.take() {
            return window::close(id);
        }
        let (id, open) = window::open(window::Settings {
            size: iced::Size::new(300.0, 260.0),
            min_size: Some(iced::Size::new(220.0, 160.0)),
            position: window::Position::SpecificWith(|window, screen| {
                iced::Point::new(screen.width - window.width - 24.0, 48.0)
            }),
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            ..crate::window()
        });
        self.pip = Some(id);
        open.discard()
    }

    /// The pop-out closes once you are out of the call.
    pub(super) fn close_pip_after_call(&mut self) -> Task<Message> {
        if self.pip.is_some() && self.call.phase != kumo_core::call::CallPhase::Joined {
            return self.toggle_pip();
        }
        Task::none()
    }

    /// Who else you hear in the call, among those available (the official app rings only for
    /// them).
    pub(super) fn others_in_call(&self) -> HashSet<String> {
        self.call
            .tiles
            .iter()
            .filter(|t| {
                !t.is_local && t.in_call && t.presence == kumo_core::desktop::Presence::Available
            })
            .map(|t| t.key.clone())
            .collect()
    }

    /// Opens Gallery with a share that has just started in your earshot (see
    /// [`crate::present::Shares`]), unless you watch one already.
    pub(super) fn open_started_share(&mut self, was_joined: bool) -> Task<Message> {
        if !crate::calls::AVAILABLE || self.call.phase != kumo_core::call::CallPhase::Joined {
            return Task::none();
        }
        let all = self
            .call
            .tiles
            .iter()
            .filter(|t| t.has_screen && !t.is_local)
            .map(|t| t.key.as_str())
            .chain(
                self.call
                    .beyond
                    .iter()
                    .filter(|b| b.has_screen)
                    .map(|b| b.key.as_str()),
            );
        let key = self
            .shares
            .update(was_joined, near_shares(&self.call), all, Instant::now());
        let Screen::Main(m) = &mut self.screen else {
            return Task::none();
        };
        let Some(key) = key.filter(|_| m.opens_started_shares(self.settings.open_nearby_screens))
        else {
            return Task::none();
        };
        if m.present.viewing.is_some() {
            return Task::none();
        }
        m.open_gallery_for_share();
        self.update_present(crate::present::Msg::View(key))
    }

    pub(super) fn deafened(&self) -> bool {
        matches!(&self.screen, Screen::Main(m) if m.office.map.me().is_some_and(|a| a.deafened))
    }

    /// The call from the call machine, without the cameras and screens others' privacy hides.
    pub(super) fn call_view(&self) -> kumo_core::call::CallView {
        let mut view = self.backend.calls.view();
        self.privacy_hidden.apply(&mut view);
        view
    }

    /// Call after the office or the privacy rules changed.
    pub(super) fn check_privacy(&mut self) -> Task<Message> {
        // The demo's call is made up: the call machine has none to take again.
        if crate::demo::dir().is_some() {
            return Task::none();
        }
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let mates = m.office.zone_mates();
        let Some(hidden) = self.settings.others_privacy.hidden(&m.office.map, &mates) else {
            return Task::none();
        };
        if hidden == self.privacy_hidden {
            return Task::none();
        }
        let watching_hidden = m.present.viewing.as_ref().is_some_and(|v| {
            m.office.map.self_id.as_ref() != Some(&v.presenter) && hidden.hides(&v.presenter)
        });
        let broadcasts_changed = hidden.broadcasts != self.privacy_hidden.broadcasts;
        self.privacy_hidden = hidden;
        self.call = self.call_view();
        self.mark_call_tiles();
        self.update_videos(self.pictures_drawn.cameras);
        if broadcasts_changed {
            self.sync_broadcasts();
            // A camera presenter is silenced in the call only while their Broadcast plays.
            self.sync_call();
        }
        if watching_hidden {
            return self.update_present(crate::present::Msg::CloseView);
        }
        Task::none()
    }

    /// After the office or the call changed: whom to hear, and the connection to report.
    pub(super) fn sync_call(&mut self) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        let presenters = m.broadcast.voiced_presenters();
        self.backend
            .calls
            .set_audio_rules(&self.call, self.deafened(), &presenters);
        // Broadcasts play at `soundEnabled ? volume : 0`, as in the web client.
        self.backend
            .calls
            .set_broadcast_muted(m.broadcast.audio_muted(self.deafened()));
        if !m.office.connected {
            // A new connection starts without it, as the web client resends it once ready.
            self.network_sent = None;
        }
        if let Some(q) = self.call.network
            && self.network_sent != Some(q)
            && m.office.connected
        {
            self.network_sent = Some(q);
            self.backend
                .send(ClientOp::SetNetworkThreshold(q.wire().to_string()));
        }
    }

    /// Watches the Broadcasts there are now (see `crate::broadcast`), and no others.
    pub(super) fn sync_broadcasts(&mut self) {
        let allowed = crate::calls::AVAILABLE
            && self.settings.watch_broadcasts
            && !self.privacy_hidden.broadcasts;
        let wanted = match &mut self.screen {
            Screen::Main(m) => {
                let wanted = m.broadcast.update(&m.office, allowed, Instant::now());
                if let Some(at) = m.broadcast.wake_at() {
                    self.backend.calls.wake_broadcasts_at(&self.backend, at);
                }
                let Some(wanted) = wanted else {
                    return;
                };
                if !m.broadcast.visible() {
                    m.broadcast_frame = None;
                }
                wanted
            }
            _ => Vec::new(),
        };
        self.backend.calls.sync_broadcasts(&self.backend, &wanted);
    }

    /// The Broadcast window's newest picture.
    fn update_broadcast_frame(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        let Some(peer) = m.broadcast.shown().and_then(|s| s.video_peer) else {
            return;
        };
        // Sharp at the window's size on a Retina screen.
        let width = (m.broadcast.width * 2.0) as u32;
        let again = m
            .broadcast_frame
            .as_ref()
            .is_none_or(|(_, p, w)| *p != peer || *w != width);
        if let Some((w, h, px)) = self.backend.calls.broadcast_frame(&peer, width, again) {
            m.broadcast_frame = Some((
                iced::widget::image::Handle::from_rgba(w, h, px),
                peer,
                width,
            ));
        }
    }

    /// The call's marks for the map and the Gallery: speaking, microphone off, presenting,
    /// recording.
    pub(crate) fn mark_call_tiles(&mut self) {
        self.recording = self.recorders();
        let (speaking, mic_off) = call_marks(&self.call);
        self.speaking = speaking;
        self.mic_off = mic_off;
        self.presenting = if self.call.phase == kumo_core::call::CallPhase::Joined {
            let near = self
                .call
                .tiles
                .iter()
                .filter(|t| t.has_screen && !t.is_local);
            let far = self.call.beyond.iter().filter(|b| b.has_screen);
            let own = match &self.screen {
                Screen::Main(m) if self.backend.calls.sharing_screen() => {
                    m.office.map.self_id.clone()
                }
                _ => None,
            };
            near.map(|t| t.key.clone())
                .chain(far.map(|b| b.key.clone()))
                .chain(own)
                .collect()
        } else {
            Vec::new()
        };
    }

    fn recorders(&self) -> Vec<String> {
        match &self.screen {
            Screen::Main(m) => recorders(&self.call, &m.present, m.office.map.self_id.as_deref()),
            _ => Vec::new(),
        }
    }

    /// A waiting share has its first picture: you present now and, as in the official app, see
    /// what you present, with the others' pointers and drawings on it.
    fn share_live(&mut self) -> Option<Task<Message>> {
        let Screen::Main(m) = &mut self.screen else {
            return None;
        };
        if !m.share_waiting {
            return None;
        }
        if !self.backend.calls.sharing_screen() {
            m.share_waiting = false;
            return None;
        }
        if !self.backend.calls.screen_live() {
            return None;
        }
        m.share_waiting = false;
        let me = m.office.map.self_id.clone();
        self.announce_presenting(true);
        me.map(|me| self.update(crate::present::Msg::View(me).into()))
    }

    pub(super) fn wants_video(&self) -> bool {
        if let Some((_, secs)) = demo_video()
            && let Screen::Main(m) = &self.screen
            && (demo_start().elapsed().as_secs() < secs || !m.videos.is_empty())
        {
            return true;
        }
        if !crate::calls::AVAILABLE {
            return false;
        }
        if matches!(&self.screen, Screen::Main(m) if m.share_waiting) {
            return true;
        }
        if matches!(&self.screen, Screen::Main(m) if m.broadcast.shown().is_some_and(|s| s.video_peer.is_some()))
        {
            return true;
        }
        let viewing = matches!(&self.screen, Screen::Main(m) if m.present.viewing.is_some());
        self.call.phase == kumo_core::call::CallPhase::Joined
            && (viewing
                || self.backend.calls.camera_on()
                || self.call.tiles.iter().any(|t| t.has_camera)
                || self.call.beyond.iter().any(|b| b.has_camera))
    }

    /// Where call pictures can be seen now. The main window counts while it is open and (macOS)
    /// neither minimized nor covered: a covered window that is itself being captured (a
    /// recording of it) then shows still pictures, until `sleep_window` closes it.
    fn pictures_in_sight(&self) -> Sight {
        #[cfg(target_os = "macos")]
        let covered = self.main_view.is_some_and(crate::macos::out_of_sight);
        #[cfg(not(target_os = "macos"))]
        let covered = false;
        Sight::of(self.window.is_some(), covered, self.pip.is_some())
    }

    /// Makes no call picture where none can be seen, lets the held ones go with the window, and
    /// forgets what was shown when pictures come back in sight, so each comes anew.
    fn sync_pictures_sight(&mut self) -> Sight {
        let sight = self.pictures_in_sight();
        let was = std::mem::replace(&mut self.pictures_drawn, sight);
        if sight != was {
            if std::env::var_os("KUMO_MEM_LOG").is_some()
                || std::env::var_os("DAILY_SFU_TRACE").is_some()
            {
                eprintln!("kumo: call pictures {sight:?}");
            }
            if sight.back_from(was) {
                self.backend.calls.forget_frames();
            }
        }
        if self.window.is_none() {
            self.let_pictures_go();
        }
        sight
    }

    /// The main window is gone: its presentation and Broadcast pictures go, and the cameras'
    /// too unless the call's pop-out shows them. Marked out of sight at once, so a window opened
    /// again before the next tick still has every picture given anew.
    pub(super) fn let_pictures_go(&mut self) {
        self.pictures_drawn.main = false;
        self.pictures_drawn.cameras &= self.pip.is_some();
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        m.broadcast_frame = None;
        if let Some(v) = m.present.viewing.as_mut() {
            v.frame = None;
        }
        if self.pip.is_none() {
            m.videos.clear();
        }
    }

    pub(super) fn update_videos(&mut self, in_sight: bool) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        // `KUMO_DEMO_VIDEO=<side>[,<seconds>]` (demo): everyone on the Floor sends a moving
        // camera of that side at the video tick (for that long), to measure what cameras cost.
        if let Some((side, secs)) = demo_video() {
            let start = demo_start();
            if start.elapsed().as_secs() >= secs {
                if !m.videos.is_empty() {
                    eprintln!("demo-video: stopped");
                }
                m.videos.clear();
                return;
            }
            if !in_sight {
                return;
            }
            let shift = (start.elapsed().as_millis() / 16) as u32;
            let ids: Vec<String> = m.office.people.keys().cloned().collect();
            for (n, id) in ids.into_iter().enumerate() {
                let mut px = vec![0u8; (side * side * 4) as usize];
                for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let (x, y) = (i as u32 % side, i as u32 / side);
                    p.copy_from_slice(&[
                        ((x + shift) / 4) as u8,
                        (y / 3) as u8,
                        (n * 40) as u8,
                        255,
                    ]);
                }
                m.videos
                    .insert(id, iced::widget::image::Handle::from_rgba(side, side, px));
            }
            return;
        }
        let me = m.office.map.self_id.clone();
        let (faces, people) = (m.faces_shown(), m.people_shown());
        let (side, layer) = if faces || self.pip.is_some() {
            video_size(true, m.camera.zoom)
        } else if people {
            // Sharp on a Retina screen.
            let (_, tile) = crate::present::people_tiles(m.present.place.people_drawn.get());
            drawn_video_size(tile * 2.0)
        } else {
            video_size(false, m.camera.zoom)
        };
        if in_sight {
            for (key, side, pixels) in self.backend.calls.video_frames(
                &self.call,
                me.as_deref(),
                side,
                self.settings.own_camera.max_side(),
                self.settings.mirror_videos,
            ) {
                m.videos.insert(
                    key,
                    iced::widget::image::Handle::from_rgba(side, side, pixels),
                );
            }
        }
        let camera_on = self.backend.calls.camera_on();
        let call = &self.call;
        m.videos.retain(|key, _| {
            (camera_on && me.as_deref() == Some(key.as_str()))
                || call.tiles.iter().any(|t| t.has_camera && &t.key == key)
                || call.beyond.iter().any(|b| b.has_camera && &b.key == key)
        });
        let everyone = faces || people || self.pip.is_some() || self.settings.show_minimap;
        let near = call
            .tiles
            .iter()
            .filter(|t| t.has_camera && !t.is_local)
            .filter_map(|t| Some((&t.key, t.participant_id.as_ref()?)));
        let far = call
            .beyond
            .iter()
            .filter(|b| b.has_camera)
            .map(|b| (&b.key, &b.participant_id));
        let mut from = shown_cameras(m.map_view.get(), m.camera, &m.positions, far);
        if everyone {
            from.extend(near.map(|(_, pid)| pid.clone()));
        } else {
            from.extend(shown_cameras(
                m.map_view.get(),
                m.camera,
                &m.positions,
                near,
            ));
        }
        let screens = m
            .present
            .viewing
            .as_ref()
            .and_then(|v| {
                call.beyond
                    .iter()
                    .find(|b| b.key == v.presenter && b.has_screen)
            })
            .map(|b| b.participant_id.clone())
            .into_iter()
            .collect();
        let wish = (
            self.backend.calls.session_number(),
            Some(from),
            screens,
            layer,
        );
        if self.camera_wish.as_ref() != Some(&wish) {
            self.backend
                .calls
                .camera_video(wish.1.clone(), layer, wish.2.clone());
            self.camera_wish = Some(wish);
        }
    }

    /// In the Floor's call, as the official app is, once the office has given its credentials
    /// and the user has turned calls on.
    pub(super) fn join_call_when_ready(&mut self) {
        let Screen::Main(m) = &self.screen else {
            return;
        };
        if self.settings.join_calls
            && crate::calls::JOINS
            && m.office.call.is_some()
            && !self.backend.calls.active()
            && !self.backend.calls.handed_off()
        {
            self.backend.calls.start(&self.backend);
            self.backend.calls.use_devices(
                &self.backend,
                self.settings.mic_device.as_deref(),
                self.settings.speaker_device.as_deref(),
            );
            self.backend
                .calls
                .use_camera(&self.backend, self.settings.camera_device.clone());
        }
    }

    pub(super) fn mic_on(&mut self) -> Task<Message> {
        #[cfg(target_os = "macos")]
        {
            use crate::macos::MicAccess;
            let access = crate::macos::microphone_access();
            if std::env::var_os("DAILY_SFU_TRACE").is_some() {
                eprintln!(
                    "kumo: call: microphone access {access:?}; {:?}",
                    self.backend.calls.recording_state()
                );
            }
            match access {
                MicAccess::Allowed => {}
                MicAccess::Refused => {
                    self.toast("Microphone", MIC_REFUSED);
                    return Task::none();
                }
                MicAccess::Unasked => {
                    self.mic_asks += 1;
                    let ask = self.mic_asks;
                    self.mic_asking = Some(MicAsk {
                        ask,
                        call: self.backend.calls.session_number(),
                    });
                    return Task::perform(
                        crate::os::blocking(crate::macos::ask_microphone),
                        move |r| Message::MicAllowed(ask, r.unwrap_or(false)),
                    );
                }
            }
        }
        self.backend.calls.set_mic(true);
        Task::none()
    }

    pub(super) fn on_call_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ToggleMic | Message::ToggleCamera | Message::ToggleGallery
                if !crate::calls::AVAILABLE =>
            {
                self.toast("Calls", crate::calls::UNAVAILABLE);
            }
            Message::ToggleMic if self.call.mic_on || self.mic_asking.is_some() => {
                self.mic_asking = None;
                self.backend.calls.set_mic(false);
            }
            Message::MicOff => {
                self.mic_asking = None;
                self.backend.calls.set_mic(false);
            }
            Message::ToggleMic => return self.mic_on(),
            Message::MicAllowed(ask, _)
                if !grant_applies(self.mic_asking, ask, self.backend.calls.session_number()) =>
            {
                if self.mic_asking.is_some_and(|p| p.ask == ask) {
                    self.mic_asking = None;
                }
            }
            Message::MicAllowed(_, true) => {
                self.mic_asking = None;
                self.backend.calls.restart_recording();
                self.backend.calls.use_devices(
                    &self.backend,
                    self.settings.mic_device.as_deref(),
                    None,
                );
                self.backend.calls.set_mic(true);
                if std::env::var_os("DAILY_SFU_TRACE").is_some() {
                    eprintln!(
                        "kumo: call: microphone allowed; {:?}",
                        self.backend.calls.recording_state()
                    );
                }
            }
            Message::MicAllowed(_, false) => {
                self.mic_asking = None;
                self.toast("Microphone", MIC_REFUSED);
            }
            Message::VideoTick => {
                if let Some(task) = self.share_live() {
                    return task;
                }
                let sight = self.sync_pictures_sight();
                self.update_videos(sight.cameras);
                let ended = self.update_presentation_frame(sight.main);
                if sight.main {
                    self.update_broadcast_frame();
                }
                if let Some(task) = ended {
                    return task;
                }
            }
            Message::BroadcastMute(muted) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.muted = muted;
                }
                self.sync_call();
            }
            Message::BroadcastRetry(key) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.retry(&key);
                }
                self.backend.calls.forget_broadcast(&key);
                self.sync_broadcasts();
            }
            Message::BroadcastDrag(d) => {
                use crate::ui::broadcast::DragMsg;
                if let Screen::Main(m) = &mut self.screen {
                    match d {
                        DragMsg::Start => m.broadcast.drag_start(),
                        DragMsg::Resize => m.broadcast.resize_start(),
                        DragMsg::Move(p) => m.broadcast.drag_to((p.x, p.y)),
                        DragMsg::End => m.broadcast.drag_end(),
                    }
                }
            }
            Message::BroadcastZoom(grow) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.broadcast.zoom(grow);
                }
            }
            Message::ToggleGallery => {
                if let Screen::Main(m) = &mut self.screen
                    && (m.gallery || self.call.phase == kumo_core::call::CallPhase::Joined)
                {
                    m.gallery = !m.gallery;
                    m.gallery_auto = false;
                    let viewing = m.present.viewing.as_ref().map(|v| &v.presenter);
                    if m.gallery && viewing.is_some() {
                        if viewing != m.office.map.self_id.as_ref() {
                            m.present.place.for_gallery();
                        }
                    } else if m.gallery
                        && let Some(key) = near_shares(&self.call).min().map(String::from)
                    {
                        return self.update_present(crate::present::Msg::View(key));
                    }
                }
            }
            Message::AudioDevices(mics, speakers) => {
                self.audio_devices = (mics, speakers);
                if self.devices_reading == Some(DeviceMenu::Mic) {
                    self.devices_reading = None;
                }
            }
            Message::Cameras(cameras) => {
                self.cameras = cameras;
                if self.devices_reading == Some(DeviceMenu::Camera) {
                    self.devices_reading = None;
                }
            }
            Message::CameraDevice(name) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.device_menu = None;
                }
                self.backend
                    .calls
                    .use_camera(&self.backend, Some(name.clone()));
                self.settings.camera_device = Some(name);
                self.settings.save(&self.backend.data_dir);
            }
            Message::ToggleDeviceMenu(menu) => {
                let Screen::Main(m) = &mut self.screen else {
                    return Task::none();
                };
                if m.device_menu == Some(menu) {
                    m.device_menu = None;
                    return Task::none();
                }
                m.close_menus(Instant::now());
                m.device_menu = Some(menu);
                self.devices_reading = Some(menu);
                // The lists are read anew each time: a device plugged in since shows.
                let backend = self.backend.clone();
                return match menu {
                    DeviceMenu::Camera => super::panels::read_cameras(backend),
                    DeviceMenu::Mic => super::panels::read_audio_devices(backend),
                };
            }
            Message::MicDevice(name) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.device_menu = None;
                }
                self.backend
                    .calls
                    .use_devices(&self.backend, Some(&name), None);
                self.settings.mic_device = Some(name);
                self.settings.save(&self.backend.data_dir);
            }
            Message::OwnCamera(quality) => {
                self.settings.own_camera = quality;
                self.settings.save(&self.backend.data_dir);
            }
            Message::SpeakerDevice(name) => {
                self.backend
                    .calls
                    .use_devices(&self.backend, None, Some(&name));
                self.settings.speaker_device = Some(name);
                self.settings.save(&self.backend.data_dir);
            }
            Message::ToggleCamera => {
                let on = !self.backend.calls.camera_on();
                self.backend.calls.set_camera(&self.backend, on);
            }
            Message::ToggleScreenShare => {
                if self.backend.calls.sharing_screen() {
                    if let Screen::Main(m) = &mut self.screen {
                        m.share_waiting = false;
                    }
                    self.backend.calls.set_screen_share(false);
                    self.announce_presenting(false);
                    if let Screen::Main(m) = &self.screen
                        && m.present.viewing.as_ref().map(|v| &v.presenter)
                            == m.office.map.self_id.as_ref()
                    {
                        return self.update(crate::present::Msg::CloseView.into());
                    }
                } else if let Screen::Main(m) = &mut self.screen {
                    m.device_menu = None;
                    m.share_picker = match m.share_picker {
                        Some(_) => None,
                        None => Some(self.backend.calls.share_sources(&self.backend)),
                    };
                }
            }
            Message::ShareScreen(source) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.share_picker = None;
                    m.share_waiting = true;
                }
                // Presenting starts with the first picture (`share_live`): macOS first asks
                // which screen or window, and until then there is nothing to show.
                self.backend.calls.share(
                    &self.backend,
                    source,
                    self.settings.screen_quality.max_height(),
                );
            }
            Message::ScreenQuality(quality) => {
                self.settings.screen_quality = quality;
                self.settings.save(&self.backend.data_dir);
                self.backend
                    .calls
                    .set_screen_max_height(quality.max_height());
            }
            Message::CloseSharePicker => {
                if let Screen::Main(m) = &mut self.screen {
                    m.share_picker = None;
                }
            }
            Message::MuteParticipant(key) => {
                self.backend
                    .send(ClientOp::MuteParticipant { muted_id: key });
            }
            _ => {}
        }
        Task::none()
    }
}

/// Within an avatar of the edge counts: their video is ready as they come into view.
fn shown_cameras<'a>(
    view: iced::Size,
    camera: crate::ui::map::Camera,
    positions: &std::collections::HashMap<String, iced::Point>,
    cameras: impl Iterator<Item = (&'a String, &'a String)>,
) -> std::collections::BTreeSet<String> {
    let margin = crate::ui::map::avatar_side(camera.zoom);
    cameras
        .filter(|(key, _)| {
            positions.get(*key).is_some_and(|p| {
                let s = camera.to_screen(view, *p);
                (-margin..view.width + margin).contains(&s.x)
                    && (-margin..view.height + margin).contains(&s.y)
            })
        })
        .map(|(_, pid)| pid.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_cameras_of_people_on_screen_are_received() {
        let cameras: Vec<(String, String)> = ["near", "edge", "far", "not-on-this-floor"]
            .iter()
            .map(|k| (k.to_string(), format!("d-{k}")))
            .collect();
        let positions = std::collections::HashMap::from([
            ("near".to_string(), iced::Point::new(500.0, 500.0)),
            ("edge".to_string(), iced::Point::new(950.0, 500.0)),
            ("far".to_string(), iced::Point::new(3000.0, 500.0)),
        ]);
        let camera = crate::ui::map::Camera {
            center: iced::Point::new(500.0, 500.0),
            zoom: 1.0,
        };
        let shown = super::shown_cameras(
            iced::Size::new(800.0, 600.0),
            camera,
            &positions,
            cameras.iter().map(|(k, p)| (k, p)),
        );
        assert_eq!(shown.into_iter().collect::<Vec<_>>(), ["d-edge", "d-near"]);
    }

    #[test]
    fn a_late_microphone_grant_unmutes_only_the_call_it_was_asked_in() {
        let asked = Some(MicAsk {
            ask: 3,
            call: Some(7),
        });
        assert!(grant_applies(asked, 3, Some(7)));
        // Muted again or toggled meanwhile: nothing is pending.
        assert!(!grant_applies(None, 3, Some(7)));
        // An older prompt's answer.
        assert!(!grant_applies(asked, 2, Some(7)));
        // Calls turned off, or off and on again (a new session).
        assert!(!grant_applies(asked, 3, None));
        assert!(!grant_applies(asked, 3, Some(8)));
    }

    use super::*;

    #[test]
    fn a_recording_marks_whoever_started_it() {
        use crate::present::{MyRecording, OtherRecording, Present};
        use kumo_core::call::{CallPhase, CallView};
        let other = |by: &str| OtherRecording {
            instance_id: format!("i-{by}"),
            started_by: Some(by.into()),
            who: by.into(),
        };
        let mut call = CallView {
            phase: CallPhase::Joined,
            sessions: vec![("s-far".into(), "far".into()), ("s-me".into(), "me".into())],
            ..CallView::idle()
        };
        let mut present = Present::default();
        // A starter out of earshot is found by their session; one who left is not; two
        // recordings by the same person make one mark.
        present.others_recording = vec![other("s-far"), other("s-gone"), other("s-far")];
        assert_eq!(recorders(&call, &present, Some("me")), ["far"]);
        // Yours, once Kumospace gave it an id.
        present.recording = Some(MyRecording {
            instance_id: "mine".into(),
            recording_id: None,
            since: web_time::Instant::now(),
        });
        assert_eq!(recorders(&call, &present, Some("me")), ["far"]);
        present.recording.as_mut().unwrap().recording_id = Some("r".into());
        assert_eq!(recorders(&call, &present, Some("me")), ["far", "me"]);
        call.phase = CallPhase::Idle;
        assert!(recorders(&call, &present, Some("me")).is_empty());
    }

    #[test]
    fn mic_badges_only_for_people_in_the_call() {
        use kumo_core::call::{CallPhase, CallTile, CallView};
        let tile = |key: &str, in_call: bool, mic_on: bool, speaking: bool| CallTile {
            key: key.into(),
            participant_id: None,
            name: key.into(),
            avatar: String::new(),
            presence: kumo_core::desktop::Presence::Offline,
            is_local: key == "me",
            in_call,
            mic_on,
            has_camera: false,
            has_screen: false,
            speaking,
        };
        let mut call = CallView {
            phase: CallPhase::Joined,
            tiles: vec![
                tile("me", true, false, false),
                tile("amy", true, true, true),
                tile("bob", true, false, false),
                tile("cat", false, false, false),
            ],
            // Everyone muted in the call, also "dan" far away whom you don't hear.
            muted: vec!["me".into(), "bob".into(), "dan".into()],
            ..CallView::idle()
        };
        let (speaking, mic_off) = call_marks(&call);
        assert_eq!(speaking, vec!["amy".to_string()]);
        assert_eq!(mic_off, vec!["me", "bob", "dan"]);
        call.phase = CallPhase::Joining;
        assert_eq!(call_marks(&call), (vec![], vec![]));
    }

    #[test]
    fn cameras_show_in_the_pop_out_and_the_rest_only_in_the_main_window() {
        let tray = Sight::of(false, false, false);
        assert_eq!(
            tray,
            Sight {
                cameras: false,
                main: false
            }
        );
        let tray_pip = Sight::of(false, false, true);
        assert_eq!(
            tray_pip,
            Sight {
                cameras: true,
                main: false
            }
        );
        let covered_pip = Sight::of(true, true, true);
        assert_eq!(covered_pip, tray_pip);
        let shown = Sight::of(true, false, true);
        assert_eq!(
            shown,
            Sight {
                cameras: true,
                main: true
            }
        );
        assert!(
            shown.back_from(covered_pip),
            "uncovered with the pop-out open"
        );
        assert!(tray_pip.back_from(tray), "the pop-out opened in the tray");
        assert!(!tray.back_from(shown) && !covered_pip.back_from(shown));
    }
}

/// Where call pictures can be seen (see `App::pictures_in_sight`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sight {
    /// Cameras: in the main window or the call's pop-out.
    pub cameras: bool,
    /// The presentation and the Broadcast: only in the main window.
    pub main: bool,
}

impl Sight {
    fn of(window_open: bool, covered: bool, pip: bool) -> Self {
        let main = window_open && !covered;
        Self {
            cameras: main || pip,
            main,
        }
    }

    /// Some pictures not drawn under `was` are drawn now: what was shown must be forgotten.
    fn back_from(self, was: Self) -> bool {
        (self.cameras && !was.cameras) || (self.main && !was.main)
    }
}

/// `KUMO_DEMO_VIDEO=<side>[,<seconds>]` on the demo Floor (see `update_videos`).
fn demo_video() -> Option<(u32, u64)> {
    crate::demo::dir()?;
    let v = crate::os::env("KUMO_DEMO_VIDEO")?;
    let mut parts = v.split(',');
    let side = parts.next()?.parse().ok()?;
    let secs = parts
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(u64::MAX);
    Some((side, secs))
}

fn demo_start() -> web_time::Instant {
    static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    *START.get_or_init(web_time::Instant::now)
}

/// Shares in your earshot (census keys), not your own.
fn near_shares(call: &kumo_core::call::CallView) -> impl Iterator<Item = &str> {
    call.tiles
        .iter()
        .filter(|t| t.has_screen && t.in_call && !t.is_local)
        .map(|t| t.key.as_str())
}

/// How big others' cameras are kept, in pixels, and the simulcast layer that gives that much:
/// as large as they are drawn (on a Retina screen), not one size for all. The smallest layer
/// (about 320×180) cut to 160 px squares was blown up into blocks in the gallery and close up.
fn video_size(large: bool, zoom: f32) -> (u32, u8) {
    let drawn = if large {
        720.0
    } else {
        crate::ui::map::avatar_side(zoom) * 2.0
    };
    drawn_video_size(drawn)
}

/// The side and simulcast layer for cameras drawn `drawn` pixels wide.
fn drawn_video_size(drawn: f32) -> (u32, u8) {
    let side = (drawn.ceil() as u32).clamp(crate::calls::THUMB, 720);
    let layer = match side {
        0..=200 => 0,
        201..=400 => 1,
        _ => 2,
    };
    (side, layer)
}

#[cfg(test)]
mod video_size_tests {
    #[test]
    fn cameras_come_as_large_as_they_are_drawn() {
        assert_eq!(super::video_size(true, 0.5), (720, 2), "the gallery");
        let (far, layer) = super::video_size(false, 0.1);
        assert_eq!((far, layer), (crate::calls::THUMB, 0), "small on the map");
        let (near, layer) = super::video_size(false, 3.0);
        assert!(near > 400 && layer == 2, "close up: {near}");
    }
}
