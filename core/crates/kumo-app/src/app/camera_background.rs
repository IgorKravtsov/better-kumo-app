//! Settings → Calls → Camera background: the choice, its picture, and handing both to the camera.

use iced::Task;

use super::{App, Message};
use crate::camera_background::{Msg, Origin};
use crate::settings::CameraBackground;

impl App {
    /// At start. A saved picture blurs until it has loaded, so the room never shows meanwhile.
    pub(super) fn load_camera_background(&self) -> Task<Message> {
        let kind = self.settings.camera_background;
        self.backend.calls.set_camera_background(kind, None);
        #[cfg(not(target_arch = "wasm32"))]
        if kind == CameraBackground::Picture {
            return self.load_stored_picture(Origin::Startup);
        }
        Task::none()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_stored_picture(&self, origin: Origin) -> Task<Message> {
        let dir = self.backend.data_dir.clone();
        Task::perform(
            async move {
                crate::os::blocking(move || crate::camera_background::load(&dir))
                    .await
                    .and_then(|r| r)
            },
            move |r| Message::CameraBackground(Msg::Loaded(r, origin)),
        )
    }

    pub(super) fn on_camera_background(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Set(CameraBackground::Picture) => {
                if !crate::camera_background::have_picture(&self.backend.data_dir) {
                    return self.on_camera_background(Msg::Choose);
                }
                self.camera_background_request += 1;
                #[cfg(not(target_arch = "wasm32"))]
                return self.load_stored_picture(Origin::Stored(self.camera_background_request));
            }
            Msg::Set(kind) => {
                self.camera_background_request += 1;
                self.use_camera_background(kind, None);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Msg::Choose => {
                self.camera_background_request += 1;
                return crate::pick::image().map(|r| Message::CameraBackground(Msg::Picked(r)));
            }
            #[cfg(target_arch = "wasm32")]
            Msg::Choose => {}
            Msg::Picked(Ok(None)) => {}
            Msg::Picked(Err(e)) => self.toast("Could not choose a picture", e),
            #[cfg(not(target_arch = "wasm32"))]
            Msg::Picked(Ok(Some(path))) => {
                let dir = self.backend.data_dir.clone();
                let request = self.camera_background_request;
                return Task::perform(
                    async move {
                        crate::os::blocking(move || crate::camera_background::import(&path, &dir))
                            .await
                            .and_then(|r| r)
                    },
                    move |r| Message::CameraBackground(Msg::Loaded(r, Origin::Picked(request))),
                );
            }
            #[cfg(target_arch = "wasm32")]
            Msg::Picked(Ok(Some(_))) => {}
            Msg::Loaded(result, origin) => {
                let current = match origin {
                    Origin::Startup => {
                        self.camera_background_request == 0
                            && self.settings.camera_background == CameraBackground::Picture
                    }
                    Origin::Stored(n) | Origin::Picked(n) => n == self.camera_background_request,
                };
                if !current {
                    return Task::none();
                }
                match (result, origin) {
                    (Ok(picture), _) => {
                        self.use_camera_background(CameraBackground::Picture, Some(picture))
                    }
                    // The copy no longer reads: choose another.
                    (Err(_), Origin::Stored(_)) => {
                        return self.on_camera_background(Msg::Choose);
                    }
                    (Err(e), Origin::Startup) => {
                        self.use_camera_background(CameraBackground::Blur, None);
                        self.toast("Your camera background picture did not load", e);
                    }
                    (Err(e), Origin::Picked(_)) => self.toast("Could not use the picture", e),
                }
            }
        }
        Task::none()
    }

    fn use_camera_background(
        &mut self,
        kind: CameraBackground,
        picture: Option<std::sync::Arc<image::RgbaImage>>,
    ) {
        self.backend.calls.set_camera_background(kind, picture);
        if self.settings.camera_background != kind {
            self.settings.camera_background = kind;
            self.settings.save(&self.backend.data_dir);
        }
    }
}
