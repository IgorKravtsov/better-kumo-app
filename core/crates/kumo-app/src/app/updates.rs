//! Checking for and installing a newer Kumo.

use iced::Task;

use super::{App, Message};

impl App {
    pub(super) fn on_update_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::UpdateCheck(clicked) => {
                use crate::updater::UpdateState as U;
                let busy = matches!(
                    self.update,
                    U::Checking | U::Downloading { .. } | U::Restarting(_)
                );
                if busy || self.update_way == crate::updater::Way::Never {
                    return Task::none();
                }
                self.update = U::Checking;
                let fut = self
                    .backend
                    .run(crate::updater::latest_version(self.backend.http.clone()));
                return Task::perform(fut, move |r| Message::UpdateChecked(clicked, r));
            }
            Message::UpdateChecked(clicked, result) => {
                use crate::updater::{UpdateState as U, VERSION, is_newer};
                let before = std::mem::take(&mut self.update);
                self.update = match result {
                    Ok(latest) if is_newer(&latest, VERSION) => {
                        if before != U::Available(latest.clone()) && !clicked {
                            let title = format!("{} {latest} is available", crate::APP_SHORT);
                            // Settings exist only inside a space.
                            if matches!(self.screen, super::Screen::Main(_)) {
                                self.toast_with(
                                    title,
                                    "Click to open Settings → This computer → Updates.",
                                    Message::ShowUpdates,
                                );
                            } else {
                                self.notice(title, "Settings → This computer → Updates.");
                            }
                        }
                        U::Available(latest)
                    }
                    Ok(_) => U::UpToDate,
                    Err(e) if clicked => U::Failed(e),
                    // A failed background check keeps what was known.
                    Err(_) => before,
                };
            }
            Message::UpdateInstall => {
                use crate::updater::UpdateState as U;
                let U::Available(version) = &self.update else {
                    return Task::none();
                };
                let version = version.clone();
                self.update = U::Downloading {
                    version: version.clone(),
                    percent: 0,
                };
                let (tx, rx) = iced::futures::channel::mpsc::unbounded();
                let fut = self.backend.run(crate::updater::install(
                    self.backend.http.clone(),
                    version,
                    move |p| {
                        let _ = tx.unbounded_send(p);
                    },
                ));
                return Task::batch([
                    Task::run(rx, Message::UpdateProgress),
                    Task::perform(fut, Message::UpdateInstalled),
                ]);
            }
            Message::UpdateProgress(p) => {
                if let crate::updater::UpdateState::Downloading { percent, .. } = &mut self.update {
                    *percent = p;
                }
            }
            Message::UpdateInstalled(result) => {
                use crate::updater::UpdateState as U;
                let version = match &self.update {
                    U::Downloading { version, .. } => version.clone(),
                    _ => String::new(),
                };
                match result {
                    Ok(()) => {
                        eprintln!("kumo: update {version} installed, restarting");
                        self.update = U::Restarting(version);
                        // Before the new app starts: it kills this one if it is slow to quit.
                        self.save_drafts();
                        // macOS starts the new app here; on Windows Setup starts it.
                        crate::updater::relaunch();
                        return iced::exit();
                    }
                    Err(e) => {
                        eprintln!("kumo: update {version} failed: {e}");
                        self.update = U::Failed(e);
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }
}
