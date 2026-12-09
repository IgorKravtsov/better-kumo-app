//! A chat attachment's menu: Copy and Download (see [`crate::attachment`]).

use web_time::Instant;

use iced::Task;

use super::{App, Message, Screen};
use crate::attachment::{Action, Done};

impl App {
    pub(super) fn update_attachments(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::AttachmentMenu(key) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.close_menus(Instant::now());
                    m.attachment_menu = key;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Message::Attachment(action, file) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.attachment_menu = None;
                }
                return self.act_on_attachment(action, file);
            }
            #[cfg(target_arch = "wasm32")]
            Message::Attachment(_, file) => {
                if let Screen::Main(m) = &mut self.screen {
                    m.attachment_menu = None;
                }
                crate::web::open_url(&file.url);
            }
            Message::AttachmentDone(action, result) => match (action, result) {
                (_, Ok(Done::CopiedPicture)) => {
                    self.toast("Copied", "The picture is on the clipboard")
                }
                (_, Ok(Done::CopiedFile)) => self.toast("Copied", "The file is on the clipboard"),
                (_, Ok(Done::Saved(path))) => {
                    let name = |p: Option<&std::path::Path>| {
                        p.and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    };
                    let body = format!("{} is in {}", name(Some(&path)), name(path.parent()));
                    self.toast_with("Downloaded", body, Message::RevealFile(path));
                }
                (Action::Copy, Err(e)) => self.toast("Could not copy", e),
                (Action::Download, Err(e)) => self.toast("Could not download", e),
            },
            #[cfg(not(target_arch = "wasm32"))]
            Message::RevealFile(path) => crate::attachment::reveal(&path),
            _ => {}
        }
        Task::none()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn act_on_attachment(
        &mut self,
        action: Action,
        file: crate::attachment::File,
    ) -> Task<Message> {
        let name = crate::attachment::file_name(&file);
        let bytes = self.images.loader().attachment(file.url);
        Task::perform(
            async move {
                let bytes = bytes.await?;
                crate::os::blocking(move || match action {
                    Action::Copy => crate::attachment::copy(&bytes, &name),
                    Action::Download => crate::attachment::save(&bytes, &name).map(Done::Saved),
                })
                .await?
            },
            move |r| Message::AttachmentDone(action, r),
        )
    }
}
