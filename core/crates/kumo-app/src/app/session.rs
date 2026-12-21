//! Signing in, choosing a space and entering it.

use std::time::Duration;

use web_time::Instant;

use iced::Task;
use kumo_core::chat::Attachment;

use super::{
    App, Main, MapMenu, Message, PasswordPrompt, PromptKind, Screen, SignIn, Spaces, ThemeDraft,
    Thread,
};
use crate::anim;
use crate::backend::{self, Backend};
use crate::chat_state::{ReactionPicker, ThreadMode};
use crate::settings::SpaceRef;
use crate::ui;

impl App {
    /// Where to go once a session exists (or doesn't).
    pub(super) fn after_sign_in(&mut self) -> Task<Message> {
        if let Some(dir) = crate::demo::dir() {
            let space = SpaceRef {
                name: "demo".into(),
                uid: "demo".into(),
                display_name: "Demo floor".into(),
                guest: None,
            };
            let mut office = crate::demo::load(&dir);
            if crate::os::env("KUMO_DEMO_SHOW").is_some_and(|s| s.contains("extras")) {
                crate::demo::call_extras(&mut office);
            }
            if crate::os::env("KUMO_DEMO_SHOW").is_some_and(|s| s.contains("emote")) {
                crate::demo::reactions(&mut office);
            }
            if crate::os::env("KUMO_DEMO_SHOW").is_some_and(|s| s.contains("hands")) {
                crate::demo::raise_hands(&mut office);
            }
            self.backend.start_demo(office);
            // Before the new space reads its drafts.
            self.leave_main();
            let mut main = Main::new(
                space.clone(),
                self.settings.zoom,
                crate::drafts::dir(&self.backend.data_dir, crate::demo::SELF_ID, &space.uid),
            );
            main.self_id = crate::demo::SELF_ID.into();
            main.inbox = crate::inbox::Inbox::load(crate::inbox::file(
                &self.backend.data_dir,
                crate::demo::SELF_ID,
                &space.uid,
            ));
            // `KUMO_DEMO_ZOOM=<zoom>`: the Floor from near or far, for screenshots.
            if let Some(zoom) = crate::os::env("KUMO_DEMO_ZOOM").and_then(|z| z.parse().ok()) {
                main.camera.zoom = zoom;
            }
            main.channels = crate::demo::channels();
            // The demo's screenshots and tour show the chat.
            main.chat_panel = anim::toggle(true, anim::PANEL);
            if let Some(url) = crate::os::env("KUMO_DEMO_OPEN") {
                main.conversation = anim::toggle(true, anim::PANEL);
                main.chat.messages = crate::demo::messages(&url);
                main.chat.open = Some(url);
            }
            // Opens panels at start, for screenshots of the demo.
            let show = crate::os::env("KUMO_DEMO_SHOW").unwrap_or_default();
            let now = Instant::now();
            if show.contains("settings") {
                main.settings_dialog.go_mut(true, now);
                if show.contains("calls") {
                    main.settings_page = crate::settings_page::Page::Calls;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if show.contains("relay") {
                    self.relay_pane = crate::relay_pane::demo();
                    // `relay,agents` / `relay,meetings`: that Relay page instead of Phones.
                    if show.contains("agents") {
                        main.settings_page = crate::settings_page::Page::Agents;
                    } else if show.contains("meetings") {
                        main.settings_page = crate::settings_page::Page::Recordings;
                    }
                }
            }
            if show.contains("fonts") {
                self.font_picker = Some(crate::os::env("KUMO_DEMO_FONTS").unwrap_or_default());
            }
            if show.contains("status") {
                main.status_menu.go_mut(true, now);
                // The field as opening the menu fills it: the demo person's message
                // (`demo::load`). `statussave`: the "Save as" choices open.
                main.status_message = "Reviewing the new floor plan".into();
                main.status_saving = show.contains("statussave");
                // `savededit`: the first saved status is being renamed (none without
                // `saved_statuses` in the data dir's settings.json).
                if show.contains("savededit")
                    && let Some(first) = self.settings.saved_statuses.first()
                {
                    main.saved_edit = Some(crate::status_note::SavedEdit::new(0, first));
                }
                // `dockstatus`: opened from the dock's status button.
                if show.contains("dockstatus") {
                    main.status_anchor = crate::app::Anchor::Dock;
                }
            }
            if show.contains("quickstatus") {
                main.status_note = Some(crate::status_note::StatusNote {
                    availability: kumo_core::ws::Availability::Away,
                    draft: "Lunch, back at 2".into(),
                });
            }
            if show.contains("recordmenu") {
                main.present.menu = Some(crate::present::DockMenu::Record);
                main.present.local = Some(crate::present::LocalRecording {
                    phase: crate::present::LocalPhase::Recording {
                        since_ms: kumo_core::platform::now_ms() as i64 - 95_000,
                    },
                    auto_start: true,
                    transcribing: 1,
                    transcription: Some("Transcribing 40% · about 6 min left".into()),
                    transcription_paused: false,
                    model_download: None,
                    problem: None,
                });
            }
            // `attachmenu`: the newest file's menu is open.
            if show.contains("attachmenu") {
                main.attachment_menu = main
                    .chat
                    .messages
                    .iter()
                    .rev()
                    .find(|m| !m.file_url.is_empty())
                    .map(|m| crate::ui::chat::menu_key(&main.chat, m.id, false, 0));
            }
            if show.contains("joinoffer") {
                main.present.menu = Some(crate::present::DockMenu::JoinToPresent);
            }
            // `thread`: in the side panel; `inline`: under its message.
            for (word, mode) in [
                ("thread", ThreadMode::Panel),
                ("inline", ThreadMode::Inline),
            ] {
                if show.contains(word)
                    && let Some(parent) = main.chat.messages.iter().find(|m| m.reply_count > 0)
                {
                    let mut t = Thread::new(parent.id, mode);
                    t.messages = crate::demo::replies(&parent.channel_url, parent.id);
                    main.chat.thread = Some(t);
                    if mode == ThreadMode::Panel {
                        main.chat.thread_panel.go_mut(true, now);
                    }
                }
            }
            if show.split(',').any(|w| w == "react")
                && let Some(id) = main.chat.messages.last().map(|last| last.id)
            {
                main.chat.hover_row(id);
                main.chat.reaction_picker = Some(ReactionPicker {
                    message_id: id,
                    ..Default::default()
                });
            }
            if show.contains("emoji") {
                main.chat.composer.emoji_open = true;
            }
            if show.contains("mention") {
                main.chat.composer.paste("Thanks @");
            }
            if show.contains("attach") || show.contains("viewermenu") {
                let picture = Attachment {
                    name: "Wave.gif".into(),
                    mime_type: "image/gif".into(),
                    data: crate::demo::picture(crate::demo::PICTURE_GIF).unwrap_or_default(),
                };
                main.chat.composer.attach([
                    Attachment {
                        name: "Quarterly report.pdf".into(),
                        mime_type: "application/pdf".into(),
                        data: vec![0; 180_000],
                    },
                    picture,
                ]);
                if show.contains("attachview") || show.contains("viewermenu") {
                    main.photo_open = main
                        .chat
                        .composer
                        .files
                        .last()
                        .and_then(|f| f.preview.clone());
                }
                if show.contains("viewermenu") {
                    main.attachment_menu = Some(crate::ui::chat::VIEWER_MENU.to_string());
                }
            }
            // `away` / `focusing`: the status banner.
            for (word, availability) in [
                ("away", kumo_core::ws::Availability::Away),
                ("focusing", kumo_core::ws::Availability::Focusing),
            ] {
                if show.contains(word) {
                    self.backend.send(kumo_core::ClientOp::SetUserStatus(
                        crate::status_note::user_change(availability, ""),
                    ));
                }
            }
            if show.contains("edit")
                && let Some(mine) = main
                    .chat
                    .messages
                    .iter()
                    .rev()
                    .find(|r| r.sender_id == crate::demo::SELF_ID)
            {
                main.chat.edit = Some(crate::composer::InlineEdit::new(
                    mine.id,
                    &mine.text,
                    |_| None,
                ));
            }
            if show.contains("editor") {
                self.theme_editor = Some(ThemeDraft {
                    id: None,
                    name: "Lagoon".into(),
                    dark: true,
                    colors: ["#06141b", "#0b1f29", "#e2f1f5", "#2dd4bf"].map(String::from),
                });
                self.apply_theme();
            }
            if show.split(',').any(|w| w == "map" || w == "minimap") {
                self.settings.show_minimap = true;
            }
            main.shortcuts_open = show.contains("shortcuts");
            if show.contains("reactions") {
                main.map_menu = Some(MapMenu::Reactions);
            }
            if show.contains("whereabouts") {
                self.settings.show_place = true;
            }
            if show.contains("password") {
                main.password = Some(PasswordPrompt {
                    floor: String::new(),
                    draft: String::new(),
                    wrong: show.contains("wrong"),
                });
            }
            // Prompts from the first people on the demo Floor.
            main.office = self.backend.space_snapshot().unwrap_or_default();
            let others: Vec<(String, String)> = main
                .office
                .map
                .avatars
                .values()
                .filter(|a| !a.is_self && !a.name.is_empty())
                .map(|a| (a.id.clone(), a.name.clone()))
                .take(2)
                .collect();
            if show.contains("knock")
                && let Some((id, name)) = others.first()
            {
                let kind = PromptKind::Knock {
                    zone: None,
                    wall: None,
                };
                main.push_prompt(kind, id.clone(), name.clone());
            }
            if show.contains("follow")
                && let Some((id, name)) = others.last()
            {
                main.push_prompt(PromptKind::Follow, id.clone(), name.clone());
            }
            main.account.open(&main.office, None);
            crate::build::demo_show(&mut main, &show);
            if show.contains("delete") {
                main.chat.delete_confirm = Some(5);
            }
            if show.contains("nearby") {
                main.conversation = anim::toggle(true, anim::PANEL);
                main.session_open = true;
                main.session_unread = [0, 2, 0];
                use kumo_core::space::SessionChat::{Nearby, Public};
                for (chat, sender, text, mine) in [
                    (Nearby, "Cleo Park", "Anyone up for coffee?", false),
                    (Nearby, "You", "Sure, in five", true),
                    (Public, "Amy Lee", "Town hall moved to 4 pm", false),
                    (Public, "Bob Stone", "Pizza in the Lounge 🍕", false),
                ] {
                    main.session.push(super::SessionLine {
                        chat,
                        sender: sender.into(),
                        text: text.into(),
                        at: kumo_core::platform::now_ms() as i64,
                        mine,
                    });
                }
            }
            if show.split(',').any(|w| w == "inbox") {
                use crate::inbox::{Action, Item};
                let amy = others.first().map(|(id, _)| id.clone()).unwrap_or_default();
                // In memory: a second screenshot run must not show the first's.
                main.inbox = crate::inbox::Inbox::default();
                let rec = "3c4d5e6f-7a8b-4c9d-8e0f-1a2b3c4d5e6f".into();
                main.inbox.push(
                    Item::new("Your recording is ready", Action::Recording { id: rec })
                        .body("Open it in Settings → Recordings to download it"),
                );
                main.inbox.push(
                    Item::new(
                        "Amy Lee knocked on the Door",
                        Action::Person { key: amy.clone() },
                    )
                    .from(amy.clone(), "Amy Lee", ""),
                );
                main.inbox.push(
                    Item::new(
                        "Amy Lee",
                        Action::Direct {
                            uid: "u-amy".into(),
                        },
                    )
                    .body("Can you look at the floor plan before 3?")
                    .from(amy, "Amy Lee", ""),
                );
                main.inbox
                    .push(Item::new("Bob Stone started recording", Action::None));
                let knock = main.inbox.entries()[2].id;
                main.inbox.mark_read(knock);
                main.map_menu = Some(MapMenu::Notifications);
            }
            if show.contains("sortmenu") {
                main.sort_menu = true;
            }
            if show.contains("people") {
                main.people_panel.go_mut(true, now);
                main.selected_person = others.last().map(|(id, _)| id.clone());
            }
            if show.contains("card") {
                main.map_card = others.last().map(|(id, _)| id.clone());
            }
            if show.contains("crop") {
                let img = image::RgbaImage::from_fn(900, 600, |x, y| {
                    image::Rgba([(x / 4) as u8, (y / 3) as u8, 160, 255])
                });
                main.account.crop = Some(crate::account::Crop::new(std::sync::Arc::new(img)));
                main.settings_dialog.go_mut(true, now);
            }
            // Settings on a page by its word, with `KUMO_DEMO_SEARCH=<words>` in its search, or
            // scrolled by `KUMO_DEMO_SCROLL=<px>`, for screenshots.
            use crate::settings_page::Page;
            for (word, page) in [
                ("avatars", Page::Avatars),
                ("desktop", Page::Computer),
                ("sounds", Page::Sounds),
                ("office", Page::Office),
            ] {
                if show.contains(word) {
                    main.settings_page = page;
                    main.settings_dialog.go_mut(true, now);
                }
            }
            // Whole words: `chat` and `react` are other words' parts.
            if show.split(',').any(|w| w == "chatpage") {
                main.settings_page = Page::Chat;
                main.settings_dialog.go_mut(true, now);
            }
            // `quickreact`: Settings → Chat with the first slot's picker open.
            if show.split(',').any(|w| w == "quickreact") {
                main.settings_page = Page::Chat;
                main.settings_dialog.go_mut(true, now);
                self.quick_reaction_edit = Some(Default::default());
            }
            if let Some(query) = crate::os::env("KUMO_DEMO_SEARCH") {
                main.settings_query = query;
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("settings") {
                main.settings_dialog.go_mut(true, now);
            }
            // The setup guide, on a step by its title: `guide`, `guide-phone`, `guide-done`…
            for step in crate::onboarding::all() {
                let word = step.title().to_lowercase().replace(' ', "-");
                let first = step == crate::onboarding::Step::Welcome;
                if (first && show.split(',').any(|w| w == "guide"))
                    || show.contains(&format!("guide-{word}"))
                {
                    main.guide = Some(crate::onboarding::Guide { step });
                    main.settings_dialog.go_mut(true, now);
                    #[cfg(not(target_arch = "wasm32"))]
                    if step.uses_relay() {
                        self.relay_pane.tab = crate::relay_pane::Tab::Relay;
                    }
                }
            }
            let scroll = crate::os::env("KUMO_DEMO_SCROLL").and_then(|v| v.parse::<f32>().ok());
            if scroll.is_some() {
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("gallery") {
                // A made-up call with the demo's people.
                use kumo_core::call::{CallPhase, CallTile, CallView};
                let mut near = main.office.map.in_earshot();
                if near.is_empty() {
                    near = main
                        .office
                        .map
                        .avatars_here()
                        .filter(|a| !a.is_self)
                        .collect();
                    near.sort_by(|a, b| a.name.cmp(&b.name));
                    near.truncate(5);
                }
                let tiles = near
                    .into_iter()
                    .chain(main.office.map.me())
                    .enumerate()
                    .map(|(i, a)| CallTile {
                        key: a.id.clone(),
                        participant_id: Some(a.id.clone()),
                        name: a.name.clone(),
                        avatar: a.avatar_url.clone(),
                        presence: kumo_core::desktop::Presence::Offline,
                        is_local: a.is_self,
                        in_call: true,
                        mic_on: i % 2 == 0,
                        has_camera: false,
                        has_screen: false,
                        speaking: i == 0,
                    })
                    .collect();
                self.call = CallView {
                    phase: CallPhase::Joined,
                    tiles,
                    ..CallView::idle()
                };
                self.mark_call_tiles();
                self.settings.join_calls = true;
                main.gallery = true;
            }
            if show.contains("tilepick") || show.contains("mepick") {
                // Else the Gallery's first sync forgets the hover set here.
                main.sync_gallery_card(&self.call);
                main.own_tile_hovered = true;
                main.own_avatar_hovered = true;
                main.map_menu = Some(MapMenu::OwnReactions);
            }
            if show.contains("tilecard")
                && let Some(t) = self.call.tiles.iter().find(|t| !t.is_local && t.in_call)
            {
                main.sync_gallery_card(&self.call);
                main.hover(Some(t.key.clone()));
            }
            // `KUMO_DEMO_CARD=<place>:<who>`: the pointer resting on someone (`me` or the first
            // other in the call) in a list's place (`present`, `people`), for screenshots.
            if let Some((place, who)) = crate::os::env("KUMO_DEMO_CARD")
                .as_deref()
                .and_then(|v| v.split_once(':'))
                && let Some(t) = self
                    .call
                    .tiles
                    .iter()
                    .find(|t| t.in_call && t.is_local == (who == "me"))
            {
                main.chat_card.update(
                    crate::person_card::Msg::Enter {
                        anchor: format!("{place}:{}", t.key),
                        id: t.key.clone(),
                    },
                    now - Duration::from_secs(1),
                );
            }
            if show.contains("cameras") {
                // To see the marks over video.
                for t in self.call.tiles.iter().step_by(2) {
                    let (w, h) = (320u32, 240u32);
                    let px: Vec<u8> = (0..w * h)
                        .flat_map(|i| {
                            let (x, y) = (i % w, i / w);
                            [(x * 255 / w) as u8, (y * 255 / h) as u8, 200, 255]
                        })
                        .collect();
                    main.videos.insert(
                        t.key.clone(),
                        iced::widget::image::Handle::from_rgba(w, h, px),
                    );
                }
            }
            if show.contains("pinned")
                && let Some(t) = self.call.tiles.iter().find(|t| !t.is_local)
            {
                main.present.pinned.push(t.key.clone());
            }
            if show.contains("present") {
                crate::demo::presentation(&mut main, &mut self.call);
                self.mark_call_tiles();
                main.present.place.mode = if show.contains("window") {
                    crate::present::ViewMode::Window
                } else {
                    crate::present::ViewMode::App
                };
                main.present.place.chat = show.contains("chat");
                main.present.place.people = show.contains("camerapanel");
                main.present.place.people_left = show.contains("panelleft");
            }
            if show.contains("sharing") {
                if let Some(t) = self.call.tiles.iter_mut().find(|t| !t.is_local) {
                    t.has_screen = true;
                }
                let far = main
                    .office
                    .map
                    .avatars_here()
                    .find(|a| !a.is_self && !self.call.tiles.iter().any(|t| t.key == a.id))
                    .map(|a| a.id.clone());
                if let Some(key) = far {
                    self.call.beyond.push(kumo_core::call::FarMedia {
                        key,
                        participant_id: "demo-far".into(),
                        has_camera: false,
                        has_screen: true,
                    });
                }
                main.gallery = false;
                self.mark_call_tiles();
            }
            if show.contains("recording") {
                main.present.recording = Some(crate::present::MyRecording {
                    instance_id: "demo".into(),
                    recording_id: Some("demo-rec".into()),
                    since: now - Duration::from_secs(83),
                });
                if let Some(t) = self.call.tiles.iter().find(|t| !t.is_local && t.in_call) {
                    main.present
                        .others_recording
                        .push(crate::present::OtherRecording {
                            instance_id: "demo-other".into(),
                            started_by: t.participant_id.clone(),
                            who: t.name.clone(),
                        });
                }
            }
            if show.contains("recordings") {
                main.present.recordings_open = true;
                main.present.recordings = Some(Ok(crate::demo::recordings()));
                main.settings_dialog.go_mut(true, now);
            }
            if show.contains("share") {
                main.share_picker = Some(vec![
                    crate::calls::ShareSource {
                        window: false,
                        id: 1,
                        title: "Screen 1".into(),
                    },
                    crate::calls::ShareSource {
                        window: true,
                        id: 2,
                        title: "Notes — Weekly plan".into(),
                    },
                ]);
            }
            // `draft`: a draft in each conversation not open; `rowmenu`: the first one's menu
            // open; `popout`: the open one (`KUMO_DEMO_OPEN`) in a window of its own.
            if show.contains("draft") {
                let open = main.chat.open.clone();
                for c in main
                    .channels
                    .iter()
                    .filter(|c| Some(&c.url) != open.as_ref())
                {
                    let mut composer = crate::composer::Composer::default();
                    composer.paste("Half a thought, to finish later");
                    main.drafts.stash(&c.url, &mut composer);
                }
            }
            if show.contains("rowmenu") {
                main.row_menu = main.channels.first().map(|c| c.url.clone());
            }
            let popout = show
                .contains("popout")
                .then(|| main.chat.open.clone())
                .flatten();
            #[cfg(not(target_arch = "wasm32"))]
            self.relay_pane.closed();
            self.screen = Screen::Main(Box::new(main));
            // `recorders` reads `Main`, which exists only now.
            self.mark_call_tiles();
            let mut calendar = Task::done(Message::Account(crate::account::Msg::CalendarTick));
            if let Some(url) = popout {
                calendar = Task::batch([calendar, Task::done(Message::PopOut(url))]);
            }
            if show.contains("cards") {
                // Messages arrive one by one; `cards-hold` keeps the cards for screenshots and
                // `cards-reply` opens Reply on the newest.
                let events = crate::demo::incoming();
                // The Floor entry makes a notice, not a card: card ids run 1..=cards.
                let cards = events
                    .iter()
                    .filter(|e| {
                        !matches!(
                            e,
                            crate::backend::Event::Space(
                                kumo_core::space::SpaceUpdate::FloorEntry { .. }
                            )
                        )
                    })
                    .count() as u64;
                let n = events.len() as u64;
                let mut tasks = vec![calendar];
                for (i, event) in events.into_iter().enumerate() {
                    let at = Duration::from_millis(2000 + 700 * i as u64);
                    tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                        Message::Backend(event)
                    }));
                }
                let at = Duration::from_millis(2000 + 700 * n);
                if show.contains("cards-hold") || show.contains("cards-reply") {
                    for id in 1..=cards {
                        tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                            Message::Card(crate::cards::Msg::Hover(id, true))
                        }));
                    }
                }
                if show.contains("cards-reply") {
                    tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                        Message::Card(crate::cards::Msg::Reply(cards))
                    }));
                }
                calendar = Task::batch(tasks);
            }
            if show.contains("nudges") {
                // Amy nudges you three times, Dana once: a card for each, kept until closed.
                let tasks = crate::demo::nudges()
                    .into_iter()
                    .enumerate()
                    .map(|(i, event)| {
                        let at = Duration::from_millis(2000 + 500 * i as u64);
                        Task::perform(crate::os::sleep(at), move |_| Message::Backend(event))
                    });
                calendar = Task::batch(std::iter::once(calendar).chain(tasks));
            }
            if crate::demo::tour() {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let backend = std::sync::Arc::downgrade(&self.backend);
                    std::thread::spawn(move || {
                        for step in 1.. {
                            std::thread::sleep(crate::demo::TOUR_STEP);
                            let Some(backend) = backend.upgrade() else {
                                break;
                            };
                            backend.demo_edit(|s| crate::demo::tour_step(s, step));
                        }
                    });
                }
                let mut tasks = vec![calendar];
                for (at, message) in crate::demo::tour_steps() {
                    tasks.push(Task::perform(crate::os::sleep(at), move |_| {
                        message.clone()
                    }));
                }
                calendar = Task::batch(tasks);
            }
            if let Some(y) = scroll {
                return Task::batch([
                    calendar,
                    iced::widget::operation::scroll_to(
                        ui::settings::SETTINGS_SCROLL,
                        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
                    ),
                ]);
            }
            if show.contains("pip") {
                return Task::batch([calendar, self.toggle_pip()]);
            }
            return calendar;
        }
        if self.backend.session().is_some_and(|s| s.is_anonymous()) {
            // A guest's session is for one visit through an invite link.
            self.settings.space = None;
            self.settings.save(&self.backend.data_dir);
            return Task::perform(self.backend.sign_out(), |_| Message::SignedOut);
        }
        if self.backend.session().is_none() {
            self.leave_main();
            self.screen = Screen::SignIn(SignIn {
                can_import: Backend::importable_session().is_some(),
                ..SignIn::default()
            });
            return Task::none();
        }
        if let Some(space) = self.settings.space.clone() {
            return self.enter(space);
        }
        self.leave_main();
        self.screen = Screen::Spaces(Spaces {
            loading: true,
            auto: true,
            ..Spaces::default()
        });
        Task::perform(self.backend.spaces(), Message::SpacesLoaded)
    }

    fn enter(&mut self, space: SpaceRef) -> Task<Message> {
        if let Err(e) = self.backend.start(&space) {
            self.leave_main();
            self.screen = Screen::Spaces(Spaces {
                error: Some(e),
                ..Spaces::default()
            });
            return Task::none();
        }
        let guest = space.guest.clone();
        if guest.is_none() {
            self.settings.space = Some(space.clone());
            self.settings.save(&self.backend.data_dir);
        }
        // Before the new space reads its drafts. After `start` is fine: `start` already reset the chat
        // engine, so the `close_also` calls in here have nothing left to close.
        self.leave_main();
        let mut main = Main::new(
            space.clone(),
            self.settings.zoom,
            // A guest's visit is not kept: its drafts stay in memory.
            self.backend
                .session()
                .filter(|s| !s.is_anonymous())
                .and_then(|s| crate::drafts::dir(&self.backend.data_dir, &s.uid, &space.uid)),
        );
        if let Some(g) = guest {
            main.last_floor = g.floor_id;
            main.invite_zone = g.zone_id;
        }
        main.self_id = self.backend.session().map(|s| s.uid).unwrap_or_default();
        main.inbox = crate::inbox::Inbox::load(
            self.backend
                .session()
                .filter(|s| !s.is_anonymous())
                .and_then(|s| crate::inbox::file(&self.backend.data_dir, &s.uid, &space.uid)),
        );
        main.channels = self
            .backend
            .with_chat(|c| c.channels().unwrap_or_default())
            .unwrap_or_default();
        #[cfg(not(target_arch = "wasm32"))]
        self.relay_pane.closed();
        self.screen = Screen::Main(Box::new(main));
        // A new install: the setup guide opens with its first space.
        let guide = if self.settings.guide_seen {
            Task::none()
        } else {
            Task::done(Message::OpenGuide)
        };
        if crate::bundled::better_kumo_running() {
            self.better_kumo_conflict = !self.settings.keep_better_kumo;
            self.relay_yielded = true;
        } else {
            self.relay_yielded = false;
            self.start_bundled();
        }
        Task::batch([self.want_chat_images(), guide])
    }

    fn sign_in(&mut self, f: impl FnOnce(&mut SignIn)) {
        if let Screen::SignIn(form) = &mut self.screen {
            f(form);
        }
    }

    pub(super) fn on_session_msg(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::InviteLink(s) => match &mut self.screen {
                Screen::SignIn(f) => f.invite = s,
                Screen::Spaces(f) => f.invite = s,
                _ => {}
            },
            Message::GuestName(s) => self.sign_in(|f| f.guest_name = s),
            Message::JoinInvite => {
                let (link, name) = match &mut self.screen {
                    Screen::SignIn(f) => {
                        f.busy = true;
                        f.error = None;
                        (f.invite.clone(), f.guest_name.clone())
                    }
                    Screen::Spaces(f) => {
                        f.loading = true;
                        f.error = None;
                        (f.invite.clone(), String::new())
                    }
                    _ => return Task::none(),
                };
                return Task::perform(
                    self.backend.resolve_invite(link, name),
                    Message::InviteResolved,
                );
            }
            Message::InviteResolved(Ok(space)) => return self.enter(space),
            Message::InviteResolved(Err(e)) => match &mut self.screen {
                Screen::SignIn(f) => {
                    f.busy = false;
                    f.error = Some(e);
                }
                Screen::Spaces(f) => {
                    f.loading = false;
                    f.error = Some(e);
                }
                _ => {}
            },
            Message::Email(s) => self.sign_in(|f| f.email = s),
            Message::Password(s) => self.sign_in(|f| f.password = s),
            Message::Link(s) => self.sign_in(|f| f.link = s),
            Message::SignInWithPassword => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    let fut = self
                        .backend
                        .sign_in_with_password(f.email.clone(), f.password.clone());
                    return Task::perform(fut, Message::SignedIn);
                }
            }
            Message::SignInWithLink => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    let fut = self.backend.sign_in_with_link(f.link.clone());
                    return Task::perform(fut, Message::SignedIn);
                }
            }
            Message::ImportSession => {
                if let Screen::SignIn(f) = &mut self.screen {
                    f.busy = true;
                    f.error = None;
                    return Task::perform(self.backend.import_session(), Message::SignedIn);
                }
            }
            Message::OpenBrowserSignIn => {
                crate::os::open_url(backend::BROWSER_LOGIN_URL);
            }
            Message::SignedIn(Ok(())) => return self.after_sign_in(),
            Message::SignedIn(Err(e)) => self.sign_in(|f| {
                f.busy = false;
                f.error = Some(e);
            }),
            Message::SpacesLoaded(result) => {
                let auto = matches!(&self.screen, Screen::Spaces(s) if s.auto);
                match result {
                    Ok((list, default)) => {
                        let saved = self.settings.space.clone();
                        let pick = saved
                            .and_then(|s| list.iter().find(|l| l.name == s.name).cloned())
                            .or_else(|| (list.len() == 1).then(|| list[0].clone()))
                            .or_else(|| {
                                default.and_then(|d| list.iter().find(|l| l.name == d).cloned())
                            });
                        if auto && let Some(space) = pick {
                            return self.enter(space);
                        }
                        self.leave_main();
                        self.screen = Screen::Spaces(Spaces {
                            list,
                            ..Spaces::default()
                        });
                    }
                    Err(e) => {
                        self.leave_main();
                        self.screen = Screen::Spaces(Spaces {
                            error: Some(e),
                            ..Spaces::default()
                        })
                    }
                }
            }
            Message::PickSpace(space) => return self.enter(space),
            Message::SwitchSpace => {
                self.backend.stop();
                self.forget_space_notices();
                self.leave_main();
                self.screen = Screen::Spaces(Spaces {
                    loading: true,
                    ..Spaces::default()
                });
                return Task::perform(self.backend.spaces(), Message::SpacesLoaded);
            }
            Message::SignOut => {
                // Later stashes (leaving the screen, autosaves) stay in memory, after the wipe.
                if let Screen::Main(m) = &mut self.screen {
                    m.drafts = crate::drafts::Drafts::default();
                    m.inbox = crate::inbox::Inbox::default();
                }
                crate::drafts::remove_all(&self.backend.data_dir);
                crate::inbox::remove_all(&self.backend.data_dir);
                self.settings.space = None;
                self.settings.save(&self.backend.data_dir);
                return Task::perform(self.backend.sign_out(), |_| Message::SignedOut);
            }
            Message::SignedOut => {
                self.forget_space_notices();
                self.leave_main();
                self.screen = Screen::SignIn(SignIn {
                    can_import: Backend::importable_session().is_some(),
                    ..SignIn::default()
                });
            }
            _ => {}
        }
        Task::none()
    }
}
