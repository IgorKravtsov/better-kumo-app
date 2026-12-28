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
                // A test copy against kumo-fake stays off GitHub.
                let test = !clicked && self.backend.config.is_test_backend();
                if busy || test || self.update_way == crate::updater::Way::Never {
                    return Task::none();
                }
                // Taken before `Checking` overwrites it: a failed background check restores it.
                let before = std::mem::replace(&mut self.update, U::Checking);
                let fut = self
                    .backend
                    .run(crate::updater::latest_version(self.backend.http.clone()));
                return Task::perform(fut, move |r| Message::UpdateChecked {
                    clicked,
                    before,
                    result: r,
                });
            }
            Message::UpdateChecked {
                clicked,
                before,
                result,
            } => {
                use crate::updater::UpdateState as U;
                let next = checked(clicked, &before, result);
                let announce = announces(clicked, &before, &next);
                self.update = next;
                if announce && let U::Available(latest) = &self.update {
                    let title = format!("{} {latest} is available", crate::APP_SHORT);
                    // Settings exist only inside a space.
                    if matches!(self.screen, super::Screen::Main(_)) {
                        let entry = self.log(
                            crate::inbox::Item::new(title.clone(), crate::inbox::Action::Updates)
                                .key(format!("update:{latest}")),
                        );
                        self.toast_with(
                            title,
                            "Click to open Settings → This computer → Updates.",
                            Message::ShowUpdates,
                            entry,
                        );
                    } else {
                        self.notice(title, "Settings → This computer → Updates.");
                    }
                }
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

/// A failed background check (no network yet after wake, say) keeps what was known; one the
/// user asked for says why.
fn checked(
    clicked: bool,
    before: &crate::updater::UpdateState,
    result: Result<String, String>,
) -> crate::updater::UpdateState {
    use crate::updater::{UpdateState as U, VERSION, is_newer};
    match result {
        Ok(latest) if is_newer(&latest, VERSION) => U::Available(latest),
        Ok(_) => U::UpToDate,
        Err(e) if clicked => U::Failed(e),
        // `Checking` kept here would make `UpdateCheck` treat every later check as busy.
        Err(_) if matches!(before, U::Checking) => U::Unknown,
        Err(_) => before.clone(),
    }
}

/// A background check toasts a version once, not every time it finds it again.
fn announces(
    clicked: bool,
    before: &crate::updater::UpdateState,
    next: &crate::updater::UpdateState,
) -> bool {
    !clicked && matches!(next, crate::updater::UpdateState::Available(_)) && next != before
}

#[cfg(test)]
mod tests {
    use super::{announces, checked};
    use crate::updater::UpdateState as U;

    fn failed() -> Result<String, String> {
        Err("cannot reach GitHub".into())
    }

    #[test]
    fn a_failed_background_check_keeps_what_was_known() {
        assert_eq!(checked(false, &U::Unknown, failed()), U::Unknown);
        assert_eq!(checked(false, &U::UpToDate, failed()), U::UpToDate);
        let available = U::Available("99.0.0".into());
        assert_eq!(checked(false, &available, failed()), available);
    }

    #[test]
    fn a_failed_background_check_never_stays_checking() {
        assert_eq!(checked(false, &U::Checking, failed()), U::Unknown);
    }

    #[test]
    fn a_failed_check_the_user_asked_for_says_why() {
        assert_eq!(
            checked(true, &U::UpToDate, failed()),
            U::Failed("cannot reach GitHub".into())
        );
    }

    #[test]
    fn a_check_that_answers_says_what_it_found() {
        assert_eq!(
            checked(false, &U::Unknown, Ok("99.0.0".into())),
            U::Available("99.0.0".into())
        );
        assert_eq!(checked(true, &U::Unknown, Ok("0.0.1".into())), U::UpToDate);
    }

    #[test]
    fn a_version_is_announced_once() {
        let v = U::Available("99.0.0".into());
        let w = U::Available("99.0.1".into());
        assert!(announces(false, &U::Unknown, &v));
        assert!(announces(false, &U::Failed("x".into()), &v));
        assert!(announces(false, &v, &w));
        assert!(!announces(false, &v, &v));
        assert!(!announces(true, &U::Unknown, &v));
        assert!(!announces(false, &U::Unknown, &U::UpToDate));
    }
}
