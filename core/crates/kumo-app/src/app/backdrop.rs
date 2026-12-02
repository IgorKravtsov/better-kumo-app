//! Settings → Office → Backdrop: choosing, keeping and loading the picture behind the Floor.

use iced::Task;

use super::{App, Message};
use crate::backdrop::Msg;

impl App {
    /// Loads the chosen backdrop, if any (at start).
    pub(super) fn load_backdrop(&self) -> Task<Message> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(name) = self.settings.backdrop.picture.clone() {
            let dir = self.backend.data_dir.clone();
            return Task::perform(
                async move {
                    crate::os::blocking(move || crate::backdrop::load(&dir, &name))
                        .await
                        .and_then(|r| r)
                },
                |r| Message::Backdrop(Msg::Loaded(r)),
            );
        }
        Task::none()
    }

    pub(super) fn on_backdrop(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            #[cfg(not(target_arch = "wasm32"))]
            Msg::Choose => {
                return Task::perform(
                    async {
                        crate::os::blocking(crate::pick::image)
                            .await
                            .and_then(|r| r)
                    },
                    |r| Message::Backdrop(Msg::Picked(r)),
                );
            }
            #[cfg(target_arch = "wasm32")]
            Msg::Choose => {}
            Msg::Picked(Ok(None)) => {}
            Msg::Picked(Err(e)) => self.toast("Could not choose a picture", e),
            #[cfg(not(target_arch = "wasm32"))]
            Msg::Picked(Ok(Some(path))) => {
                let dir = self.backend.data_dir.clone();
                return Task::perform(
                    async move {
                        crate::os::blocking(move || crate::backdrop::import(&path, &dir))
                            .await
                            .and_then(|r| r)
                    },
                    |r| Message::Backdrop(Msg::Loaded(r)),
                );
            }
            #[cfg(target_arch = "wasm32")]
            Msg::Picked(Ok(Some(_))) => {}
            Msg::Loaded(Ok(picture)) => {
                self.backdrop = Some(picture);
                if self.settings.backdrop.picture.is_none() {
                    self.settings.backdrop.picture = Some(crate::backdrop::FILE.into());
                    self.settings.save(&self.backend.data_dir);
                }
            }
            Msg::Loaded(Err(e)) => self.toast("Could not use the picture", e),
            Msg::Clear => {
                self.backdrop = None;
                self.settings.backdrop.picture = None;
                self.settings.save(&self.backend.data_dir);
                #[cfg(not(target_arch = "wasm32"))]
                let _ = std::fs::remove_file(self.backend.data_dir.join(crate::backdrop::FILE));
            }
            Msg::Parallax(on) => {
                self.settings.backdrop.parallax = on;
                self.settings.save(&self.backend.data_dir);
            }
        }
        Task::none()
    }
}
