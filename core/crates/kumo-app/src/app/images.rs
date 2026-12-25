//! Pictures to load: the office's sprites and avatars, the chat's photos and GIFs.

use iced::Task;

use super::{App, FLOOR_WAIT, Main, Message, Screen};
use crate::images::{Key as ImageKey, Loaded, Shape};
use crate::ui;

fn office_image_keys(m: &Main, images: &crate::images::Images, recent: &[String]) -> Vec<ImageKey> {
    let mut keys = ui::map::wanted_images(&m.office.map, images);
    keys.extend(ui::map::wanted_gifs(&m.office.map, m.camera.zoom));
    keys.extend(m.build.wanted_images(recent, &m.office.map));
    // Here, not with the chat's: a request for the office's alone could evict them while shown.
    if let Some(url) = &m.photo_open {
        keys.push(ImageKey {
            url: url.clone(),
            shape: ui::chat::PHOTO,
        });
        if ui::chat::wants_full(images, url) {
            keys.push(ImageKey {
                url: url.clone(),
                shape: ui::chat::PHOTO_FULL,
            });
        }
    }
    keys.extend(
        m.office
            .people
            .values()
            .map(|p| ui::map::list_avatar_key(images, &p.avatar_url)),
    );
    keys
}

impl App {
    /// Shows the Floor once every picture it draws is in (or failed), or after [`FLOOR_WAIT`].
    pub(super) fn check_floor_ready(&mut self) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        if m.floor_ready || m.office.map.current_floor().is_none() {
            return;
        }
        let loaded = ui::map::wanted_images(&m.office.map, &self.images)
            .iter()
            .all(|k| k.url.is_empty() || self.images.settled(k));
        if loaded || m.floor_since.elapsed() >= FLOOR_WAIT {
            m.floor_ready = true;
            m.redraw_floor();
        }
    }

    pub(crate) fn load_images(&mut self, keys: Vec<ImageKey>) -> Task<Message> {
        let missing = self.images.missing(keys);
        Task::batch(missing.into_iter().map(|key| {
            let loader = self.images.loader();
            let k = key.clone();
            let pending = crate::composer::is_pending(&key.url)
                .then(|| self.pending_file(&key.url))
                .flatten();
            Task::perform(
                async move {
                    match pending {
                        Some(file) => loader.load_pending(key, file).await,
                        None => loader.load(key).await,
                    }
                },
                move |r| Message::ImageLoaded(k.clone(), r),
            )
        }))
    }

    /// The unsent file whose preview is `url`.
    pub(crate) fn pending_file(
        &self,
        url: &str,
    ) -> Option<std::sync::Arc<kumo_core::chat::Attachment>> {
        let Screen::Main(m) = &self.screen else {
            return None;
        };
        std::iter::once(&m.chat)
            .chain(m.popouts.iter().map(|p| &p.pane))
            .flat_map(|p| p.composer.files.iter())
            .find(|f| f.preview.as_deref() == Some(url))
            .map(|f| f.file.clone())
    }

    pub(super) fn want_office_images(&mut self) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        let keys = office_image_keys(m, &self.images, &self.settings.build.recent);
        self.load_images(keys)
    }

    pub(super) fn want_chat_images(&mut self) -> Task<Message> {
        let Screen::Main(m) = &self.screen else {
            return Task::none();
        };
        // The office's too: the Floor is drawn from a cache that does not mark its sprites as
        // used, so a chat-only request could evict sprites that are on screen.
        let mut keys: Vec<ImageKey> =
            office_image_keys(m, &self.images, &self.settings.build.recent);
        for card in &self.cards.list {
            keys.push(ui::map::avatar_key(&self.images, &card.note.avatar_url));
        }
        if m.map_menu == Some(crate::app::MapMenu::Notifications) {
            let urls: std::collections::HashSet<&str> = m
                .inbox
                .entries()
                .iter()
                .map(|e| e.avatar_url.as_str())
                .filter(|u| !u.is_empty())
                .collect();
            for url in urls {
                keys.push(ui::map::list_avatar_key(&self.images, url));
            }
        }
        for c in &m.channels {
            for member in c.members.iter().filter(|x| x.user_id != m.self_id).take(1) {
                keys.push(ui::map::list_avatar_key(&self.images, &member.profile_url));
            }
        }
        let panes = || std::iter::once(&m.chat).chain(m.popouts.iter().map(|p| &p.pane));
        if !panes().any(|p| p.composer.gifs.open) {
            self.images.drop_shape(ui::chat::GIF_PREVIEW);
        }
        // The viewer closed by the screen going (another space, signed out).
        if m.photo_open.is_none() {
            self.images.drop_shape(ui::chat::PHOTO_FULL);
        }
        let attached: std::collections::HashSet<&str> = panes()
            .flat_map(|p| p.composer.files.iter())
            .filter_map(|f| f.preview.as_deref())
            .collect();
        self.images.drop_pending_except(&attached);
        for f in panes().flat_map(|p| p.composer.files.iter()) {
            if let Some(url) = f.preview.clone() {
                keys.push(ImageKey {
                    url,
                    shape: ui::chat::ATTACHMENT_THUMB,
                });
            }
        }
        for g in panes().filter(|p| p.composer.gifs.open) {
            keys.extend(g.composer.gifs.found.iter().map(|g| ImageKey {
                url: g.preview_url.clone(),
                shape: ui::chat::GIF_PREVIEW,
            }));
        }
        let rows = panes().flat_map(|p| {
            p.messages
                .iter()
                .chain(p.thread.iter().flat_map(|t| t.messages.iter()))
        });
        for msg in rows {
            keys.push(ui::map::list_avatar_key(&self.images, &msg.sender_avatar));
            if let Some(url) = ui::chat::image_url(msg) {
                keys.push(ImageKey {
                    url: self
                        .backend
                        .chat()
                        .map(|c| c.authorized_file_url(&url))
                        .unwrap_or(url),
                    shape: ui::chat::PHOTO,
                });
            }
            if crate::video_preview::SUPPORTED
                && let Some(url) = crate::video_preview::video_url(msg)
            {
                keys.push(ImageKey {
                    url: self
                        .backend
                        .chat()
                        .map(|c| c.authorized_file_url(&url))
                        .unwrap_or(url),
                    shape: crate::video_preview::FRAME,
                });
            }
            for url in kumo_core::chat::markdown::parse(&msg.text).images {
                keys.push(ImageKey {
                    url,
                    shape: ui::chat::PHOTO,
                });
            }
        }
        self.load_images(keys)
    }

    pub(super) fn image_loaded(
        &mut self,
        key: ImageKey,
        result: Result<Loaded, String>,
    ) -> Task<Message> {
        // A Floor GIF leaves the cached layers once its frames are in.
        let sprite = matches!(key.shape, Shape::Fit { .. } | Shape::Picture { .. });
        // An unsent file's viewer waits for this copy to tell whether it needs the full one
        // (see `ui::chat::wants_full`).
        let full_next = key.shape == ui::chat::PHOTO
            && crate::composer::is_pending(&key.url)
            && matches!(&self.screen, Screen::Main(m) if m.photo_open.as_ref() == Some(&key.url));
        self.images.finish(key, result);
        self.check_floor_ready();
        if let Screen::Main(m) = &self.screen
            && sprite
        {
            m.redraw_floor();
        }
        if full_next {
            return self.want_office_images();
        }
        Task::none()
    }

    /// Redraws (each GIF picks its frame from the clock), loads the frames of a stopped GIF
    /// drawn moving again, and the Floor's GIFs at another size once the zoom has settled
    /// across a halving (they move at the old size meanwhile).
    pub(super) fn gif_tick(&mut self) -> Task<Message> {
        let mut want = self.images.take_reload();
        if let Screen::Main(m) = &mut self.screen
            && m.camera_goal.is_none()
        {
            let divisor = ui::map::gif_divisor(m.camera.zoom);
            want |= std::mem::replace(&mut m.gif_divisor, divisor) != divisor;
        }
        if want {
            return self.want_chat_images();
        }
        Task::none()
    }
}
