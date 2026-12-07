//! Alert sounds, furniture sounds and Settings → Sounds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use web_time::Instant;

use iced::Task;

use super::{App, Message, Screen};
use crate::ambience::{self, Voice};
use crate::sound::{self, Sound};

/// Furniture sounds: their files and the loops that play.
#[derive(Default)]
pub struct FurnitureAudio {
    /// Links fetched or being fetched. The browser build fetches nothing itself.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    files: HashMap<String, Kept>,
    /// Sound effects waiting for their file: link, id, plays while sound is off, asked when.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    waiting: Vec<(String, Option<String>, bool, Instant)>,
    /// The loops last asked for.
    playing: Vec<Voice>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum Kept {
    Fetching,
    File(PathBuf),
    Failed(Instant),
}

/// A sound effect whose file comes later than this is not played: it would sound late.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const EFFECT_WAIT: Duration = Duration::from_secs(4);
/// A link that failed is tried again after this.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const RETRY: Duration = Duration::from_secs(60);

impl App {
    /// Kumo's sound volume over the web client's 20 %: 1 at the default, 0 with sounds off.
    fn furniture_gain(&self) -> f32 {
        if self.settings.sounds {
            f32::from(self.settings.sound_volume) / 100.0 / sound::DEFAULT_VOLUME
        } else {
            0.0
        }
    }

    /// Sound effects are on, and your sound too (unless the server overrides it, as the web
    /// client lets `overrideMute` do).
    fn effects_on(&self, override_mute: bool) -> bool {
        self.settings.sounds && self.settings.sound_effects && (override_mute || !self.deafened())
    }

    /// Plays a furniture sound effect from its link, once its file is in.
    pub(crate) fn sound_effect(
        &mut self,
        url: String,
        id: Option<String>,
        override_mute: bool,
    ) -> Task<Message> {
        if !self.effects_on(override_mute) || !crate::images::fetchable(&url) {
            return Task::none();
        }
        let volume = f32::from(self.settings.sound_volume) / 100.0;
        #[cfg(target_arch = "wasm32")]
        {
            sound::play_effect(&url, volume, id);
            Task::none()
        }
        #[cfg(not(target_arch = "wasm32"))]
        match self.furniture_audio.files.get(&url) {
            Some(Kept::File(path)) => {
                sound::play_effect(path, volume, id);
                Task::none()
            }
            Some(Kept::Failed(at)) if at.elapsed() < RETRY => Task::none(),
            kept => {
                let fetching = matches!(kept, Some(Kept::Fetching));
                self.furniture_audio
                    .waiting
                    .push((url.clone(), id, override_mute, Instant::now()));
                if fetching {
                    Task::none()
                } else {
                    self.fetch_audio(url)
                }
            }
        }
    }

    /// Plays the music furniture near you and stops the rest (after the office, the settings
    /// or your sound changed).
    pub(crate) fn sync_ambience(&mut self) -> Task<Message> {
        let gain = if self.settings.ambient_sounds && !self.deafened() {
            self.furniture_gain()
        } else {
            0.0
        };
        let wanted = match &self.screen {
            Screen::Main(m) => ambience::wanted(&m.office.map, gain),
            _ => Vec::new(),
        };
        let mut voices = Vec::new();
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut fetch: Vec<String> = Vec::new();
        for v in wanted {
            #[cfg(target_arch = "wasm32")]
            if crate::images::fetchable(&v.url) {
                voices.push(v);
            }
            #[cfg(not(target_arch = "wasm32"))]
            match self.furniture_audio.files.get(&v.url) {
                Some(Kept::File(path)) => voices.push(Voice {
                    file: path.clone(),
                    ..v
                }),
                Some(Kept::Fetching) => {}
                Some(Kept::Failed(at)) if at.elapsed() < RETRY => {}
                _ => fetch.push(v.url),
            }
        }
        if voices != self.furniture_audio.playing {
            self.furniture_audio.playing = voices.clone();
            ambience::set(voices);
        }
        fetch.sort();
        fetch.dedup();
        #[cfg(not(target_arch = "wasm32"))]
        {
            Task::batch(fetch.into_iter().map(|url| self.fetch_audio(url)))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Task::none()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn fetch_audio(&mut self, url: String) -> Task<Message> {
        self.furniture_audio
            .files
            .insert(url.clone(), Kept::Fetching);
        let loader = self.images.loader();
        Task::perform(loader.audio(url.clone()), move |r| {
            Message::AudioFetched(url.clone(), r)
        })
    }

    pub(super) fn audio_fetched(
        &mut self,
        url: String,
        result: Result<PathBuf, String>,
    ) -> Task<Message> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let file = result.as_ref().ok().cloned();
            let kept = match result {
                Ok(path) => Kept::File(path),
                Err(_) => Kept::Failed(Instant::now()),
            };
            self.furniture_audio.files.insert(url.clone(), kept);
            let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.furniture_audio.waiting)
                .into_iter()
                .partition(|w| w.0 == url);
            self.furniture_audio.waiting = rest;
            if let Some(file) = file {
                let volume = f32::from(self.settings.sound_volume) / 100.0;
                for (_, id, override_mute, at) in due {
                    if at.elapsed() < EFFECT_WAIT && self.effects_on(override_mute) {
                        sound::play_effect(&file, volume, id);
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (url, result);
        self.sync_ambience()
    }

    /// Plays an alert sound if sounds are on and this kind is wanted.
    pub(crate) fn chime(&self, sound: Sound, wanted: bool) {
        // As the web client: no sounds while your sound is off.
        if self.settings.sounds && wanted && !self.deafened() {
            self.play_sound(sound, false);
        }
    }

    /// `urgent`: a Settings preview, so it cuts in instead of being skipped.
    fn play_sound(&self, sound: Sound, urgent: bool) {
        sound::play(
            sound,
            &self.settings.sound_choice(sound),
            f32::from(self.settings.sound_volume) / 100.0,
            &self.sounds_dir(),
            urgent,
        );
    }

    /// Fetches the official app's sounds that are not kept yet (once; then they are on disk).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn fetch_sounds(&self) -> Task<Message> {
        let fetch = sound::fetch_official(self.backend.http.clone(), self.sounds_dir());
        Task::perform(
            self.backend.run(async move {
                fetch.await;
                Ok(())
            }),
            |_: Result<(), String>| Message::SoundsFetched,
        )
    }

    /// The browser plays them straight from Kumospace.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn fetch_sounds(&self) -> Task<Message> {
        Task::none()
    }

    fn sounds_dir(&self) -> PathBuf {
        self.backend.data_dir.join("sounds")
    }

    fn set_sound_choice(&mut self, sound: Sound, choice: sound::SoundChoice) {
        if choice == sound::SoundChoice::default() {
            self.settings.sound_choices.remove(sound.id());
        } else {
            self.settings
                .sound_choices
                .insert(sound.id().to_string(), choice);
        }
        self.settings.save(&self.backend.data_dir);
        self.play_sound(sound, true);
    }

    pub(super) fn on_sound_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::PreviewSound(s) => self.play_sound(s, true),
            Message::ChooseSound(sound, source) => {
                use crate::ui::settings::SoundSource;
                let choice = match source {
                    SoundSource::Kumospace => sound::SoundChoice::Kumospace,
                    SoundSource::Kumo => sound::SoundChoice::Kumo,
                    #[cfg(not(target_arch = "wasm32"))]
                    SoundSource::File => {
                        return crate::pick::audio()
                            .map(move |r| Message::SoundFilePicked(sound, r));
                    }
                    #[cfg(target_arch = "wasm32")]
                    SoundSource::File => return Task::none(),
                };
                self.set_sound_choice(sound, choice);
            }
            Message::SoundFilePicked(sound, picked) => match picked {
                Ok(Some(path)) => self.set_sound_choice(sound, sound::SoundChoice::File(path)),
                Ok(None) => {}
                Err(e) => self.toast("Could not choose a sound", e),
            },
            Message::SoundsFetched => {}
            Message::SoundVolume(v) => {
                // Saved once the slider rests, not at every step of a drag.
                self.settings.sound_volume = v.min(100);
                let v = self.settings.sound_volume;
                return Task::perform(crate::os::sleep(Duration::from_millis(400)), move |_| {
                    Message::SoundVolumeSet(v)
                });
            }
            Message::SoundVolumeSet(v) if v == self.settings.sound_volume => {
                self.settings.save(&self.backend.data_dir);
                return self.sync_ambience();
            }
            Message::SoundVolumeSet(_) => {}
            Message::SoundDevice(crate::ui::settings::Speakers::Absent(_)) => {}
            Message::SoundDevice(speakers) => {
                let device = speakers.device();
                sound::set_output(device.as_ref());
                self.settings.sound_device = device;
                self.settings.save(&self.backend.data_dir);
                self.play_sound(Sound::Message, true);
                // Resent even though unchanged, for the ambience to reopen on the new device.
                self.furniture_audio.playing.clear();
                return self.sync_ambience();
            }
            Message::SoundDevices(devices) => self.sound_devices = devices,
            Message::ReadSoundDevices => return read_sound_devices(),
            _ => {}
        }
        Task::none()
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_sound_devices() -> Task<Message> {
    Task::perform(crate::os::blocking(sound::output_devices), |devices| {
        Message::SoundDevices(devices.unwrap_or_default())
    })
}

#[cfg(target_arch = "wasm32")]
pub(super) fn read_sound_devices() -> Task<Message> {
    Task::none()
}
