//! Alert sounds and Settings → Sounds.

use std::path::PathBuf;
use std::time::Duration;

use iced::Task;

use super::{App, Message};
use crate::sound::{self, Sound};

impl App {
    /// Plays an alert sound if sounds are on and this kind is wanted.
    pub(crate) fn chime(&self, sound: Sound, wanted: bool) {
        // As the web client: no sounds while your sound is off.
        if self.settings.sounds && wanted && !self.deafened() {
            self.play_sound(sound);
        }
    }

    fn play_sound(&self, sound: Sound) {
        sound::play(
            sound,
            &self.settings.sound_choice(sound),
            f32::from(self.settings.sound_volume) / 100.0,
            &self.sounds_dir(),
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
        self.play_sound(sound);
    }

    pub(super) fn on_sound_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::PreviewSound(s) => self.play_sound(s),
            Message::ChooseSound(sound, source) => {
                use crate::ui::settings::SoundSource;
                let choice = match source {
                    SoundSource::Kumospace => sound::SoundChoice::Kumospace,
                    SoundSource::Kumo => sound::SoundChoice::Kumo,
                    #[cfg(not(target_arch = "wasm32"))]
                    SoundSource::File => {
                        return Task::perform(
                            async {
                                crate::os::blocking(crate::pick::audio)
                                    .await
                                    .and_then(|r| r)
                            },
                            move |r| Message::SoundFilePicked(sound, r),
                        );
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
            }
            Message::SoundVolumeSet(_) => {}
            _ => {}
        }
        Task::none()
    }
}
