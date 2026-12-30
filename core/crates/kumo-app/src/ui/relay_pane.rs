//! Settings → Phones, → Recordings and → AI agents (MCP) (see `relay_pane`): the bundled
//! Relay's settings, drawn as the rest of Settings is.

use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, scrollable, svg, text, text_editor,
    text_input,
};
use iced::{Alignment, Element, Font, Length};

use crate::app::{App, Message};
use crate::relay_pane::{
    Choice, LANGUAGES, MODELS, MeetingsDraft, Msg, Note, Os, Pairing, PlaceChoice, RelayPane,
    Search, Snapshot, TITLE_PROVIDERS, TitleChoice, describe, kind_name, name_changed, shown_name,
    watch_prompt, who_name,
};
use crate::settings_page::Page;
use crate::theme::{self, t};
use crate::ui::motion;
use crate::ui::settings::{section, setting_row};
use crate::ui::widgets::{sel, selectable, tinted};
use kumo_core::events::EventKind;
use kumo_meetings::{MeetingState, ModuleState, TitleProvider};

fn msg(m: Msg) -> Message {
    m.into()
}

fn small_button<'a>(
    title: &'a str,
    style: fn(&iced::Theme, button::Status) -> button::Style,
) -> button::Button<'a, Message> {
    button(text(title).size(theme::TEXT).font(theme::MEDIUM))
        .padding([6, 12])
        .style(style)
}

fn note_line<'a>(note: &'a Note) -> Option<Element<'a, Message>> {
    let (s, error) = note.as_ref()?;
    Some(
        container(selectable(
            s.as_str(),
            theme::TEXT_SM,
            if *error { t().destructive } else { t().muted },
        ))
        .padding([8, 16])
        .into(),
    )
}

fn switch<'a>(title: &'a str, hint: &'a str, on: bool, m: fn(bool) -> Msg) -> Element<'a, Message> {
    setting_row(
        title,
        hint,
        motion::switch(on).on_toggle(move |v| msg(m(v))),
    )
}

fn number<'a>(
    title: &'a str,
    hint: &'a str,
    value: &'a str,
    unit: &'a str,
    on: fn(String) -> Msg,
) -> Element<'a, Message> {
    setting_row(
        title,
        hint,
        row![
            text_input("", value)
                .on_input(move |v| msg(on(v)))
                .on_submit(msg(Msg::SaveMeetings))
                .size(theme::TEXT)
                .padding([5, 8])
                .width(64)
                .style(theme::input),
            sel::muted(unit),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
}

fn command<'a>(p: &'a RelayPane, cmd: impl Into<String>) -> Element<'a, Message> {
    let cmd: String = cmd.into();
    let copied = p.copied.as_ref() == Some(&cmd);
    container(
        row![
            tinted(cmd.clone(), theme::TEXT_SM, None)
                .font(Font::MONOSPACE)
                .width(Length::Fill),
            small_button(if copied { "Copied" } else { "Copy" }, theme::outline)
                .on_press(msg(Msg::Copy(cmd))),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .style(theme::card)
    .into()
}

fn block<'a>(items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(column(items).spacing(8))
        .padding([12, 16])
        .width(Length::Fill)
        .into()
}

/// The Relay's status, for the Settings page `page` (Phones, Recordings or AI agents).
fn status(app: &App, page: Page) -> Element<'_, Message> {
    let agents_page = page == Page::Agents;
    let b = &app.backend.bundled;
    let running = b.status();
    let (state, detail) = match (&running, b.error()) {
        (Some(st), _) if agents_page => (
            "Running in Kumo".to_string(),
            if st.chat_online {
                "Chat online"
            } else {
                "Chat connecting"
            }
            .to_string(),
        ),
        (Some(st), _) => (
            "Running in Kumo".to_string(),
            format!(
                "{} phone{} paired · ntfy {} · chat {}",
                st.phones,
                if st.phones == 1 { "" } else { "s" },
                if st.ntfy { "on" } else { "off" },
                if st.chat_online {
                    "online"
                } else {
                    "connecting"
                }
            ),
        ),
        (None, Some(e)) => ("Not running".to_string(), e),
        (None, None) if app.better_kumo_conflict || app.better_kumo_running => (
            "Better Kumo is running".to_string(),
            "Quit Better Kumo to move phones, meetings and agents to Kumo.".to_string(),
        ),
        (None, None) => ("Starting…".to_string(), String::new()),
    };
    let mut rows = vec![setting_row(
        "Status",
        if detail.is_empty() {
            state
        } else {
            format!("{state}. {detail}")
        },
        Space::new().width(0),
    )];
    if app.better_kumo_running && running.is_none() {
        rows.push(setting_row(
            "Better Kumo",
            "The tray app is running and holds the phone connection.",
            small_button("Quit Better Kumo", theme::primary).on_press(Message::QuitBetterKumo),
        ));
    }
    if page == Page::Recordings {
        return section("Built-in Relay", "Meeting recording runs in it.", rows);
    }
    section(
        "Phones and AI agents",
        "Better Kumo is built in: no tray app needed.",
        rows,
    )
}

fn phones<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let title = if s.phone_seen {
        "A phone has reached Kumo"
    } else if s.phones > 0 {
        "A phone is registered"
    } else {
        "Waiting for a phone…"
    };
    let shown = p.pairing == Pairing::Shown && !s.codes.is_empty();
    let sub = match p.pairing {
        Pairing::Hidden if s.phones > 0 || s.phone_seen => {
            "The codes hold this computer's secret: show them only when no one else sees your \
             screen."
        }
        Pairing::Hidden => {
            "The codes hold this computer's secret: show them only when no one else sees your \
             screen. Until the first phone pairs, Kumo answers only this computer."
        }
        Pairing::Opening | Pairing::Reading => "Opening Kumo to your networks…",
        Pairing::Shown if shown => {
            if s.codes.iter().any(|c| c.label == "Tailscale") {
                "Tailscale works anywhere; Same Wi-Fi only on this network."
            } else {
                "Without Tailscale the phone reaches this computer only on this Wi-Fi."
            }
        }
        Pairing::Shown if s.addresses == 0 => {
            "This computer isn't on a network a phone can reach. Connect it to Wi-Fi or turn on \
             Tailscale, then try again."
        }
        Pairing::Shown => {
            "Kumo could not listen on this computer's network addresses; another program may use \
             its port. The log names the address."
        }
    };
    let control: Element<'a, Message> = match p.pairing {
        Pairing::Hidden => small_button("Show the pairing codes", theme::primary)
            .on_press(msg(Msg::StartPairing))
            .into(),
        Pairing::Opening | Pairing::Reading => {
            small_button("Show the pairing codes", theme::primary).into()
        }
        Pairing::Shown if !shown => small_button("Try again", theme::primary)
            .on_press(msg(Msg::StartPairing))
            .into(),
        Pairing::Shown => sel::muted(if s.phone_seen || s.phones > 0 {
            "✓"
        } else {
            ""
        })
        .into(),
    };
    let mut rows = vec![setting_row(title, sub, control)];
    if shown {
        let codes = row(s.codes.iter().map(|c| {
            let copied = p.copied.as_deref() == Some(c.link.as_str());
            column![
                container(svg(c.qr.clone()).width(180).height(180))
                    .padding(8)
                    .style(|_| container::Style {
                        background: Some(theme::faded(iced::Color::WHITE).into()),
                        border: iced::Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                sel::label(c.label).font(theme::MEDIUM),
                small_button(if copied { "Copied" } else { "Copy link" }, theme::outline)
                    .on_press(msg(Msg::Copy(c.link.clone()))),
            ]
            .spacing(6)
            .align_x(Alignment::Center)
            .into()
        }))
        .spacing(24);
        rows.push(block(vec![codes.into()]));
    }
    section(
        "Phones",
        "Scan one code: on iPhone in Better Kumo, Profile → Scan relay QR code; on Android, \
         with the camera app. Each code holds this computer's address and the secret: do not \
         share it.",
        rows,
    )
}

fn module_text(m: &ModuleState) -> String {
    match m {
        ModuleState::Missing => "Not installed".into(),
        ModuleState::Unsupported => "Not available for this computer".into(),
        ModuleState::Installing { step, percent } => format!("{step}… {percent}%"),
        ModuleState::Ready { version } => format!("Installed (version {version})"),
        ModuleState::Failed { error } => format!("Install failed: {error}"),
    }
}

fn meetings<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let Some(m) = &s.meetings else {
        return section(
            "Meetings",
            "Meetings need calls, which this copy of Kumo does not have.",
            vec![],
        );
    };
    let ready = matches!(m.status.module, ModuleState::Ready { .. });
    let busy = matches!(m.status.module, ModuleState::Installing { .. });
    let mut module = row![].spacing(8);
    if !matches!(m.status.module, ModuleState::Unsupported) {
        let title = match m.status.module {
            ModuleState::Ready { .. } => "Reinstall",
            ModuleState::Failed { .. } => "Try again",
            _ => "Install",
        };
        module = module.push(
            small_button(
                title,
                if ready {
                    theme::outline
                } else {
                    theme::primary
                },
            )
            .on_press_maybe((!busy).then(|| msg(Msg::InstallModule))),
        );
    }
    if ready {
        module = module.push(if p.confirm_remove {
            Element::from(
                row![
                    small_button(
                        "Remove: recording stops, transcripts stay",
                        theme::ghost_danger
                    )
                    .on_press(msg(Msg::RemoveModule)),
                    small_button("Cancel", theme::ghost).on_press(msg(Msg::ConfirmRemove(false))),
                ]
                .spacing(6),
            )
        } else {
            small_button("Remove", theme::ghost_danger)
                .on_press(msg(Msg::ConfirmRemove(true)))
                .into()
        });
    }
    let mut module_rows = vec![setting_row(
        "Meetings module",
        format!(
            "An optional download: the transcriber and a speech model. {}",
            module_text(&m.status.module)
        ),
        module,
    )];
    module_rows.extend(note_line(&p.module_note));

    let c = &m.config;
    let d = &p.draft;
    let record = if m.recording || m.paused {
        small_button("Stop recording", theme::ghost_danger)
    } else {
        small_button("Start recording now", theme::outline)
    }
    .on_press_maybe(ready.then(|| msg(Msg::Record)));
    let mut record_row = row![].spacing(6).align_y(Alignment::Center);
    if m.recording || m.paused {
        record_row = record_row.push(
            small_button(if m.paused { "Continue" } else { "Pause" }, theme::outline)
                .on_press_maybe(ready.then(|| msg(Msg::ToggleRecordingPause))),
        );
    }
    record_row = record_row.push(record);
    let mut rows = vec![setting_row("Recording", m.summary.as_str(), record_row)];
    if m.recording || m.paused {
        rows.push(setting_row(
            "Note",
            "Goes into the transcript at this moment of the meeting.",
            row![
                text_input("A note for the transcript", &p.meeting_note)
                    .on_input(|v| msg(Msg::MeetingNote(v)))
                    .on_submit(msg(Msg::AddMeetingNote))
                    .size(theme::TEXT)
                    .padding([5, 8])
                    .width(260)
                    .style(theme::input),
                small_button("Add", theme::outline).on_press(msg(Msg::AddMeetingNote)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ));
    }
    rows.push(setting_row(
        "Transcription",
        m.status.transcription.line(),
        transcription_controls(p, m, ready, "Stop all"),
    ));
    rows.extend([
        setting_row(
            "Start recording automatically",
            "When the same people stay in earshot. A recording started by hand runs until you \
             stop it.",
            if ready {
                motion::switch(c.auto_start).on_toggle(|v| msg(Msg::AutoStart(v)))
            } else {
                motion::switch(c.auto_start)
            },
        ),
        number(
            "Start when the same people stay for",
            "These four apply only to recordings that start automatically. Someone walking \
             past is never recorded.",
            &d.settle,
            "s",
            Msg::Settle,
        ),
        number("Stop after being alone for", "", &d.alone, "s", Msg::Alone),
        number("Stop after silence of", "", &d.quiet, "s", Msg::Quiet),
        number(
            "Throw away recordings with less speech than",
            "",
            &d.min_speech,
            "s",
            Msg::MinSpeech,
        ),
        setting_row(
            "Language",
            "A fixed language is more accurate than Automatic.",
            pick_list(
                LANGUAGES,
                LANGUAGES.iter().find(|l| l.0 == d.language).cloned(),
                |l: Choice| msg(Msg::Language(l)),
            )
            .text_size(theme::TEXT)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ),
        setting_row(
            "Speech model",
            "A larger model is more accurate and slower. Changing it downloads the new one.",
            pick_list(
                MODELS,
                MODELS.iter().find(|l| l.0 == d.model).cloned(),
                |l: Choice| msg(Msg::Model(l)),
            )
            .text_size(theme::TEXT)
            .width(230)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ),
        setting_row(
            "Name meetings with",
            "Once a meeting is transcribed, a language model writes a short title of what was \
             discussed and the meeting's folder is renamed after it.",
            pick_list(
                TITLE_PROVIDERS,
                Some(TitleChoice(d.title_provider)),
                |c: TitleChoice| msg(Msg::TitleProvider(c)),
            )
            .text_size(theme::TEXT)
            .width(230)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ),
    ]);
    rows.extend(title_rows(d));
    rows.extend([
        switch(
            "Tell the people nearby",
            "Posts a notice to Nearby Chat when a recording starts. Record people only with \
             their consent.",
            c.announce,
            Msg::Announce,
        ),
        switch(
            "Keep the audio",
            "Each person's recording stays next to the transcript. Off: a meeting's audio is \
             deleted once it is transcribed.",
            c.keep_audio,
            Msg::KeepAudio,
        ),
        switch(
            "Compress kept audio",
            "Stores newly transcribed meetings' audio as FLAC: the same sound, a fraction of \
             the size.",
            c.compress_audio,
            Msg::Compress,
        ),
        switch(
            "Transcribe gently",
            "Lower priority and half the processor: transcription takes longer, but the \
             computer stays responsive.",
            c.gentle_transcription,
            Msg::Gentle,
        ),
        number(
            "Delete kept audio after",
            "The transcript stays. 0 keeps the audio for good.",
            &d.audio_days,
            "days",
            Msg::AudioDays,
        ),
        setting_row(
            "Meetings folder",
            match &m.status.last_transcript {
                Some(t) => format!("Last transcript: {}", t.display()),
                None => m.folder.clone(),
            },
            row![
                small_button("Choose…", theme::outline).on_press(msg(Msg::ChooseFolder)),
                small_button("Default", theme::outline)
                    .on_press_maybe(c.folder.is_some().then(|| msg(Msg::DefaultFolder))),
                small_button("Open", theme::outline).on_press(msg(Msg::OpenFolder)),
            ]
            .spacing(6),
        ),
    ]);
    if p.draft_dirty {
        rows.push(
            container(
                row![
                    text("Unsaved changes")
                        .size(theme::TEXT_SM)
                        .color(t().muted)
                        .width(Length::Fill),
                    small_button("Discard", theme::ghost).on_press(msg(Msg::DiscardMeetings)),
                    small_button("Save", theme::primary).on_press(msg(Msg::SaveMeetings)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 16])
            .into(),
        );
    }
    rows.extend(note_line(&p.meetings_note));
    column![
        section(
            "Meetings",
            "Records conversations in Kumospace and transcribes them on this computer with \
             Whisper. Nothing is uploaded, unless a cloud model names the meetings.",
            module_rows,
        ),
        section("Meeting recording", "", rows),
    ]
    .spacing(24)
    .into()
}

fn title_rows(d: &MeetingsDraft) -> Vec<Element<'_, Message>> {
    let field = |placeholder: &'static str, value: &'_ str, on: fn(String) -> Msg| {
        text_input(placeholder, value)
            .on_input(move |v| msg(on(v)))
            .on_submit(msg(Msg::SaveMeetings))
            .size(theme::TEXT)
            .padding([5, 8])
            .width(230)
            .style(theme::input)
    };
    let mut rows = Vec::new();
    let (model_hint, model_example, command_hint, command_example) = match d.title_provider {
        TitleProvider::Off => return rows,
        TitleProvider::Claude => (
            "Empty: Claude Code's default.",
            "haiku",
            "Empty: claude on this computer's PATH. The transcript goes to Anthropic.",
            "claude",
        ),
        TitleProvider::Codex => (
            "Empty: Codex's default.",
            "",
            "Empty: codex on this computer's PATH. The transcript goes to OpenAI.",
            "codex",
        ),
        TitleProvider::Acp => (
            "Empty: the agent's default.",
            "",
            "The agent with its arguments. The transcript goes wherever the agent sends it.",
            "gemini --experimental-acp",
        ),
        TitleProvider::Openai => ("As the server names it.", "qwen2.5:7b", "", ""),
        TitleProvider::Command => (
            "",
            "",
            "Gets the prompt on its input and prints the title.",
            "ollama run qwen2.5:7b",
        ),
    };
    if d.title_provider != TitleProvider::Command {
        rows.push(setting_row(
            "Title model",
            model_hint,
            field(model_example, &d.title_model, Msg::TitleModel),
        ));
    }
    if d.title_provider == TitleProvider::Openai {
        rows.push(setting_row(
            "Server",
            "The API's address up to /v1. Empty: Ollama on this computer.",
            field(
                kumo_meetings::title::DEFAULT_OPENAI_URL,
                &d.title_url,
                Msg::TitleUrl,
            ),
        ));
        rows.push(setting_row(
            "API key",
            "Only for a server that asks for one.",
            field("", &d.title_key, Msg::TitleKey).secure(true),
        ));
    } else {
        rows.push(setting_row(
            "Command",
            command_hint,
            field(command_example, &d.title_command, Msg::TitleCommand),
        ));
    }
    rows
}

fn clock(ms: i64) -> String {
    let secs = (ms.max(0) + 500) / 1000;
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn when(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%-d %b %Y, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// `when` without the year, for the narrow list of meetings.
fn short_when(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%-d %b, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn recordings<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    if s.meetings.is_none() {
        return Space::new().into();
    }
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    if s.list.is_empty() {
        rows.push(block(vec![sel::muted("No recordings yet.").into()]));
    }
    let titles = s
        .meetings
        .as_ref()
        .is_some_and(|m| m.config.title.enabled());
    let picked = p
        .selected
        .as_ref()
        .and_then(|sel| s.list.iter().find(|m| m.started_ms == sel.started_ms))
        .or(s.list.first());
    // While the fold is closed, an older meeting that is busy, being named or shown stays in the
    // list (the same states as `UNSETTLED` in kumo-relay's settings.html); open, nothing moves.
    let (shown, older) = crate::ui::widgets::fold_recordings(&s.list, |m| {
        !p.older_recordings
            && (m.naming
                || picked.is_some_and(|x| x.started_ms == m.started_ms)
                || matches!(
                    m.state,
                    MeetingState::Recording
                        | MeetingState::Paused
                        | MeetingState::Transcribing
                        | MeetingState::Queued
                ))
    });
    let item = |m: &'a kumo_meetings::MeetingEntry| -> Element<'a, Message> {
        let on = picked.is_some_and(|x| x.started_ms == m.started_ms);
        let (state, color) = meeting_state(m);
        button(
            column![
                text(heading(m))
                    .size(theme::TEXT)
                    .font(theme::MEDIUM)
                    .wrapping(text::Wrapping::None),
                row![
                    // A text is not clipped to its own bounds: a long one would run under the state.
                    container(
                        text(format!(
                            "{} · {}",
                            short_when(m.started_ms),
                            clock(m.ended_ms - m.started_ms)
                        ))
                        .size(theme::TEXT_SM)
                        .color(t().muted)
                        .wrapping(text::Wrapping::None)
                    )
                    .width(Length::Fill)
                    .clip(true),
                    text(state).size(theme::TEXT_SM).color(color),
                ]
                .spacing(8),
            ]
            .spacing(2)
            .clip(true),
        )
        .padding([8, 12])
        .width(Length::Fill)
        .style(theme::row(on))
        .on_press(msg(Msg::SelectMeeting(m.started_ms)))
        .into()
    };
    let mut list: Vec<Element<'a, Message>> = shown.into_iter().map(item).collect();
    if !older.is_empty() {
        list.push(crate::ui::widgets::older_recordings(
            older.len(),
            p.older_recordings,
            msg(Msg::ToggleOlderRecordings),
        ));
        if p.older_recordings {
            list.extend(older.into_iter().map(item));
        }
    }
    if let Some(m) = picked {
        rows.push(
            row![
                container(scrollable(column(list).spacing(2).padding(8)).style(theme::scrollbar))
                    .max_height(LIST_MAX_HEIGHT)
                    .width(LIST_WIDTH),
                crate::ui::widgets::vline(),
                meeting_detail(p, m, titles),
            ]
            .height(Length::Shrink)
            .into(),
        );
    }
    let pending = s.list.iter().any(|m| {
        matches!(
            m.state,
            MeetingState::Failed { .. } | MeetingState::NotTranscribed
        )
    });
    let mut actions =
        row![small_button("Open folder", theme::outline).on_press(msg(Msg::OpenFolder))].spacing(8);
    if let Some(m) = &s.meetings
        && (m.status.transcription.busy() || m.transcription_paused)
    {
        actions = actions.push(transcription_controls(
            p,
            m,
            true,
            "Stop all transcriptions",
        ));
    }
    if pending {
        actions = actions.push(
            small_button("Transcribe the rest", theme::primary).on_press(msg(Msg::TranscribeRest)),
        );
    }
    rows.push(container(actions).padding([10, 16]).into());
    if let Some(m) = &s.meetings
        && m.status.transcription.busy()
    {
        rows.push(
            container(sel::muted(m.status.transcription.line()))
                .padding([0, 16])
                .into(),
        );
    }
    rows.extend(note_line(&p.list_note));
    section(
        "Meeting transcripts",
        "Every recording in the meetings folder and what is happening to it.",
        rows,
    )
}

const LIST_WIDTH: f32 = 280.0;
/// The same as `.meeting-items` in kumo-relay's settings.html: a long list scrolls on its own,
/// so the picked meeting's details stay in view.
const LIST_MAX_HEIGHT: f32 = 560.0;

/// Where and when a meeting was: its name until it has one.
fn place(m: &kumo_meetings::MeetingEntry) -> String {
    if m.zones.is_empty() {
        when(m.started_ms)
    } else {
        format!("{} · {}", when(m.started_ms), m.zones.join(", "))
    }
}

fn heading(m: &kumo_meetings::MeetingEntry) -> String {
    m.label
        .clone()
        .or_else(|| m.title.clone())
        .unwrap_or_else(|| place(m))
}

fn meeting_state(m: &kumo_meetings::MeetingEntry) -> (String, iced::Color) {
    let (state, color) = match &m.state {
        MeetingState::Recording => ("Recording", t().destructive),
        MeetingState::Paused => ("Paused", t().primary),
        MeetingState::Transcribing => ("Transcribing", t().primary),
        MeetingState::Queued => ("Waiting in line", t().muted),
        MeetingState::Failed { .. } => ("Failed", t().destructive),
        MeetingState::Stopped => ("Stopped", t().muted),
        MeetingState::NotTranscribed => ("Not transcribed", t().muted),
        MeetingState::Done => ("Transcribed", t().muted),
    };
    let state = match m.percent {
        Some(percent) => format!("{state} {percent}%"),
        None => state.to_string(),
    };
    (state, color)
}

fn meeting_detail<'a>(
    p: &'a RelayPane,
    m: &'a kumo_meetings::MeetingEntry,
    titles: bool,
) -> Element<'a, Message> {
    let typed = p
        .selected
        .as_ref()
        .filter(|sel| sel.started_ms == m.started_ms)
        .and_then(|sel| sel.typed.as_deref());
    let value = typed.unwrap_or_else(|| shown_name(m));
    let started_ms = m.started_ms;
    let name = text_input(&place(m), value)
        .on_input(move |v| msg(Msg::NameText(started_ms, v)))
        .on_submit(msg(Msg::SaveName))
        .size(18)
        .font(theme::SEMIBOLD)
        .padding([4, 8])
        .style(theme::heading_input);
    let mut detail = column![name].spacing(12);
    if typed.is_some_and(|typed| name_changed(m, typed)) {
        detail = detail.push(
            row![
                small_button("Save", theme::primary).on_press(msg(Msg::SaveName)),
                small_button("Cancel", theme::ghost).on_press(msg(Msg::RevertName)),
                sel::muted("Enter saves; an empty name takes yours away."),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    let (state, color) = meeting_state(m);
    let fact = |key: &'a str, value: Element<'a, Message>| -> Element<'a, Message> {
        row![
            text(key)
                .size(theme::TEXT)
                .color(t().muted)
                .width(Length::Fixed(64.0)),
            value,
        ]
        .spacing(12)
        .into()
    };
    let mut facts = column![].spacing(4);
    if m.label.is_some()
        && let Some(title) = &m.title
    {
        facts = facts.push(fact("AI title", sel::label(title.as_str()).into()));
    }
    facts = facts.push(fact("When", sel::label(place(m)).into()));
    facts = facts.push(fact(
        "Length",
        sel::label(clock(m.ended_ms - m.started_ms)).into(),
    ));
    if !m.people.is_empty() {
        facts = facts.push(fact("People", sel::label(m.people.join(", ")).into()));
    }
    facts = facts.push(fact("State", selectable(state, theme::TEXT, color).into()));
    detail = detail.push(facts);
    if let MeetingState::Failed { error } = &m.state {
        detail = detail.push(selectable(error, theme::TEXT_SM, t().destructive));
    }
    if m.naming {
        detail = detail.push(sel::muted("Writing a title…"));
    }
    detail = detail.push(meeting_actions(p, m, titles));
    container(detail)
        .padding([16, 20])
        .width(Length::Fill)
        .into()
}

fn meeting_actions<'a>(
    p: &'a RelayPane,
    m: &'a kumo_meetings::MeetingEntry,
    titles: bool,
) -> Element<'a, Message> {
    let mut side = row![].spacing(6);
    if m.transcript.is_some() {
        side = side.push(
            small_button("Open", theme::outline)
                .on_press(msg(Msg::OpenMeeting(m.name.clone(), false))),
        );
    }
    if titles && !m.naming && m.state == MeetingState::Done {
        side = side.push(
            small_button(
                if m.title.is_some() {
                    "New title"
                } else {
                    "Add title"
                },
                theme::outline,
            )
            .on_press(msg(Msg::NameMeeting(m.name.clone()))),
        );
    }
    let name = || m.name.clone();
    match &m.state {
        MeetingState::Transcribing | MeetingState::Queued => {
            side = side.push(
                small_button("Stop transcribing", theme::outline)
                    .on_press(msg(Msg::StopTranscribing(name()))),
            );
        }
        MeetingState::Stopped => {
            side = side.push(
                small_button("Transcribe", theme::outline).on_press(msg(Msg::Transcribe(name()))),
            );
        }
        MeetingState::Paused => {
            side = side.push(
                small_button("Continue", theme::outline).on_press(msg(Msg::ToggleRecordingPause)),
            );
        }
        _ => {}
    }
    if m.can_continue && !m.naming && m.state != MeetingState::Paused {
        side = side.push(
            small_button("Continue recording", theme::outline)
                .on_press(msg(Msg::ContinueMeeting(name()))),
        );
    }
    side = side.push(
        small_button("Folder", theme::outline)
            .on_press(msg(Msg::OpenMeeting(m.name.clone(), true))),
    );
    if matches!(
        m.state,
        MeetingState::Stopped | MeetingState::Failed { .. } | MeetingState::NotTranscribed
    ) {
        side = side.push(
            if p.confirm_delete_meeting.as_deref() == Some(m.name.as_str()) {
                Element::from(
                    row![
                        small_button("Delete: its audio is gone for good", theme::ghost_danger)
                            .on_press(msg(Msg::DeleteMeeting(name()))),
                        small_button("Cancel", theme::ghost)
                            .on_press(msg(Msg::ConfirmDeleteMeeting(None))),
                    ]
                    .spacing(6),
                )
            } else {
                small_button("Delete", theme::ghost_danger)
                    .on_press(msg(Msg::ConfirmDeleteMeeting(Some(name()))))
                    .into()
            },
        );
    }
    side.wrap().vertical_spacing(6).into()
}

fn transcription_controls<'a>(
    p: &'a RelayPane,
    m: &'a crate::relay_pane::Meetings,
    ready: bool,
    stop_all: &'a str,
) -> Element<'a, Message> {
    let mut controls = row![].spacing(6).align_y(Alignment::Center);
    let pause: Element<'a, Message> = if m.transcription_paused {
        small_button("Resume transcription", theme::outline)
            .on_press_maybe(ready.then(|| msg(Msg::ToggleTranscriptionPause)))
            .into()
    } else if ready {
        pick_list(
            &kumo_meetings::PauseFor::ALL[..],
            None::<kumo_meetings::PauseFor>,
            |l| msg(Msg::PauseTranscriptionFor(l)),
        )
        .placeholder("Pause transcription")
        .text_size(theme::TEXT)
        .style(theme::pick)
        .menu_style(theme::pick_menu)
        .into()
    } else {
        small_button("Pause transcription", theme::outline).into()
    };
    controls = controls.push(pause);
    if m.status.transcribing > 0 {
        let stop: Element<'a, Message> = if p.confirm_stop_all {
            row![
                small_button("Stop them all", theme::ghost_danger)
                    .on_press(msg(Msg::StopAllTranscriptions)),
                small_button("Cancel", theme::ghost).on_press(msg(Msg::ConfirmStopAll(false))),
            ]
            .spacing(6)
            .into()
        } else {
            small_button(stop_all, theme::ghost_danger)
                .on_press(msg(Msg::ConfirmStopAll(true)))
                .into()
        };
        controls = controls.push(stop);
    }
    controls.into()
}

fn agents<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let mut rows = vec![switch(
        "Let AI agents use my chat",
        "Claude Code, Codex and other agents read your Kumospace chat and write as you through \
         kumo-mcp. Off: kumo-mcp refuses their new requests.",
        s.agents_on,
        Msg::Agents,
    )];
    if let Some(o) = &s.outdated {
        rows.push(block(vec![
            selectable(o, theme::TEXT_SM, t().destructive).into(),
        ]));
    }
    let local = p.local_mcp.as_ref().filter(|l| l.managed);
    if let Some(l) = local {
        rows.push(switch(
            "Keep kumo-mcp running after you quit",
            "Off: agents can use your chat only while Better Kumo Desktop is open; kumo-mcp \
             starts and stops with it. On: it keeps running after you quit and starts when you \
             log in.",
            l.keep_running,
            Msg::KeepMcp,
        ));
        let state = match &l.server {
            Some(server) if server.with_app => format!(
                "kumo-mcp {} is running for the agents on this computer and stops when you quit.",
                server.version
            ),
            Some(server) => format!(
                "kumo-mcp {} is running on its own for the agents on this computer.",
                server.version
            ),
            None => "kumo-mcp is not running yet.".to_string(),
        };
        let mut items: Vec<Element<'a, Message>> = vec![sel::muted(state).into()];
        if let Some(e) = &l.error {
            items.push(selectable(e, theme::TEXT_SM, t().destructive).into());
        }
        rows.push(block(items));
    }
    match &p.mcp {
        None => rows.push(block(vec![
            sel::muted("Checking the agents on this computer…").into(),
        ])),
        Some(setup) => {
            for a in &setup.agents {
                let ready = a.added && a.how != Some("missing");
                let mut items: Vec<Element<'a, Message>> = vec![
                    row![
                        sel::label(a.agent).font(theme::SEMIBOLD),
                        selectable(
                            if ready {
                                "✓ Added"
                            } else if a.added {
                                "Needs fixing"
                            } else {
                                "Not added"
                            },
                            theme::TEXT_SM,
                            if ready { t().muted } else { t().destructive },
                        ),
                    ]
                    .spacing(8)
                    .into(),
                ];
                let runs = a.runs.as_deref().unwrap_or("");
                if ready {
                    items.push(
                        sel::muted(if a.how == Some("url") {
                            format!("Connects to the kumo-mcp server at {runs}.")
                        } else {
                            if local.is_some() {
                                format!(
                                    "Starts kumo-mcp when a session begins ({runs}); it passes \
                                     the calls on to Better Kumo Desktop's kumo-mcp."
                                )
                            } else {
                                format!("Starts kumo-mcp by itself when a session begins ({runs}).")
                            }
                        })
                        .into(),
                    );
                } else if a.added && a.again.is_none() {
                    items.push(
                        sel::muted(format!(
                            "It starts a program that is no longer there ({runs}). Fix that \
                             path in {}'s MCP settings.",
                            a.agent
                        ))
                        .into(),
                    );
                } else {
                    items.push(
                        sel::muted(format!(
                            "Run this in a terminal, then start a new {} session:",
                            a.agent
                        ))
                        .into(),
                    );
                    let cmd = if a.added {
                        a.again.as_deref().unwrap_or(&a.add)
                    } else {
                        &a.add
                    };
                    items.push(command(p, cmd));
                }
                rows.push(block(items));
            }
        }
    }
    rows.extend(note_line(&p.agents_note));
    section("AI agents (MCP)", "Agents on this computer.", rows)
}

fn ai_note<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let n = &s.ai_note;
    let mut exclude = row![].spacing(6);
    for w in &n.exclude {
        exclude = exclude.push(
            button(text(format!("{}  ×", who_name(w))).size(theme::TEXT_SM))
                .padding([3, 10])
                .style(theme::outline)
                .on_press(msg(Msg::Unexclude(w.user_id.clone()))),
        );
    }
    let found = column(p.note_found.iter().take(6).map(|w| {
        button(text(&w.name).size(theme::TEXT))
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::ghost)
            .on_press(msg(Msg::Exclude(w.clone())))
            .into()
    }));
    section(
        "Messages sent by agents",
        "",
        vec![
            switch(
                "Mark messages as sent by AI",
                "Adds a note at the end of every message an agent sends or edits, so colleagues \
                 know you did not type it yourself.",
                n.enabled,
                Msg::NoteOn,
            ),
            block(vec![
                sel::label("Note").font(theme::MEDIUM).into(),
                sel::muted("Markdown works: _italic_, *bold*, links. Enter saves it.").into(),
                row![
                    text_input("", &p.note_text)
                        .on_input(|v| msg(Msg::NoteText(v)))
                        .on_submit(msg(Msg::SaveNoteText))
                        .size(theme::TEXT)
                        .padding([5, 8])
                        .style(theme::input),
                    small_button("Default", theme::outline).on_press(msg(Msg::DefaultNoteText)),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            ]),
            block(vec![
                sel::label("Except for").font(theme::MEDIUM).into(),
                sel::muted(
                    "Direct messages to these people go without the note, and group messages \
                     when everyone else in the group is listed. Channels always get it.",
                )
                .into(),
                exclude.wrap().into(),
                text_input("Add a person: type a name", &p.note_query)
                    .on_input(|v| msg(Msg::Query(Search::Note, v)))
                    .size(theme::TEXT)
                    .padding([5, 8])
                    .style(theme::input)
                    .into(),
                found.into(),
            ]),
        ],
    )
}

fn remote<'a>(p: &'a RelayPane) -> Element<'a, Message> {
    let Some(setup) = &p.mcp else {
        return Space::new().into();
    };
    let r = &setup.remote;
    let os_button = |title: &'a str, os: Os| {
        small_button(
            title,
            if p.remote_os == os {
                theme::primary
            } else {
                theme::outline
            },
        )
        .on_press(msg(Msg::RemoteOs(os)))
    };
    let agent_button = |title: &'a str, codex: bool| {
        small_button(
            title,
            if p.remote_codex == codex {
                theme::primary
            } else {
                theme::outline
            },
        )
        .on_press(msg(Msg::RemoteCodex(codex)))
    };
    let where_ = match r.network {
        Some("Tailscale") => format!(
            "Address: {} (Tailscale). The other computer must be on the same tailnet.",
            r.url
        ),
        Some("Same Wi-Fi") => format!(
            "Address: {} (Wi-Fi). Only the same network reaches it; turn on Tailscale here to \
             reach it from anywhere.",
            r.url
        ),
        Some(_) => format!("Address: {}.", r.url),
        None => "This computer has no Wi-Fi or Tailscale address. Connect it, or replace \
                 <this-computer> with its address in the commands."
            .into(),
    };
    let step = |n: &'a str, title: &'a str, items: Vec<Element<'a, Message>>| {
        let mut all = vec![
            sel::label(format!("{n}. {title}"))
                .font(theme::SEMIBOLD)
                .into(),
        ];
        all.extend(items);
        block(all)
    };
    let save = match p.remote_os {
        Os::Macos => &r.save.macos,
        Os::Windows => &r.save.windows,
        Os::Linux => &r.save.linux,
    };
    let codex_token = match p.remote_os {
        Os::Windows => "setx KUMO_MCP_TOKEN \"<token>\"",
        _ => "export KUMO_MCP_TOKEN='<token>'",
    };
    let mut connect: Vec<Element<'a, Message>> = vec![
        sel::muted(
            "Paste the token in place of <token>, run it there, then start a new agent session.",
        )
        .into(),
        row![
            agent_button("Claude Code", false),
            agent_button("Codex", true)
        ]
        .spacing(6)
        .into(),
    ];
    if p.remote_codex {
        connect
            .push(sel::muted("First save the token for Codex, then open a new terminal:").into());
        connect.push(command(p, codex_token));
        connect.push(sel::muted("Then add the server:").into());
        connect.push(command(p, &r.codex));
    } else {
        connect.push(command(p, &r.claude));
    }
    let mut steps = vec![
        block(vec![
            sel::muted(
                "For an agent on another machine: it uses this computer's chat over Tailscale. \
                 Chat and token travel as plain HTTP, so use Tailscale or a network you trust.",
            )
            .into(),
            tinted(where_, theme::TEXT_SM, None).into(),
            row![
                sel::muted("The other computer runs"),
                os_button("macOS", Os::Macos),
                os_button("Windows", Os::Windows),
                os_button("Linux", Os::Linux),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        ]),
        step(
            "1",
            if r.serving {
                "Start the server (here) · ✓ running"
            } else {
                "Start the server (here)"
            },
            serve_step(p, r.serving, &r.serve),
        ),
        step(
            "2",
            "Copy the token (here)",
            vec![
                sel::muted("Prints the password the other computer needs. Keep it private.").into(),
                command(p, &r.token),
            ],
        ),
        step("3", "Connect the agent (there)", connect),
        step(
            "4",
            "Live events and files (there)",
            vec![
                sel::muted(
                    "Lets agents there react to new messages and office events and send and \
                     save files. Paste the token when it asks.",
                )
                .into(),
                command(p, save),
            ],
        ),
        step(
            "",
            "Change the token",
            vec![
                sel::muted("Run here, then restart the server and repeat steps 3 and 4 there.")
                    .into(),
                command(p, &r.rotate),
            ],
        ),
    ];
    if p.remote_os == Os::Linux {
        steps.push(step(
            "",
            "No kumo-mcp there? Install it with step 4",
            vec![command(p, &r.save.linux_install)],
        ));
    }
    section("Agents on another computer", "Optional.", steps)
}

fn serve_step<'a>(p: &'a RelayPane, serving: bool, serve: &'a str) -> Vec<Element<'a, Message>> {
    let Some(l) = p.local_mcp.as_ref().filter(|l| l.managed) else {
        return vec![
            sel::muted(if serving {
                "kumo-mcp answers on the address above. Keep its terminal open."
            } else {
                "Run this in a terminal and leave it open: it makes this computer's chat \
                 reachable on the address above."
            })
            .into(),
            command(p, serve),
        ];
    };
    let on = l.remote_listen.is_some();
    let mut items = vec![
        switch(
            "Serve other computers from Better Kumo Desktop",
            "Its kumo-mcp also answers agents on other computers, on the address below, for as \
             long as it runs (see \u{201c}Keep kumo-mcp running after you quit\u{201d}). \
             0.0.0.0 means every network this computer is on.",
            on,
            Msg::ServeOthers,
        ),
        row![
            sel::muted("Address and port"),
            text_input(crate::relay_pane::DEFAULT_REMOTE_LISTEN, &p.remote_listen)
                .on_input(|v| msg(Msg::RemoteListen(v)))
                .on_submit(msg(Msg::ApplyRemoteListen))
                .size(theme::TEXT)
                .padding([5, 8])
                .width(200)
                .style(theme::input),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        sel::muted(if on {
            "Enter applies a new address."
        } else {
            "Or leave this off and run kumo-mcp in a terminal:"
        })
        .into(),
    ];
    if !on {
        items.push(command(p, serve));
    }
    items.extend(note_line(&p.remote_note));
    items
}

fn watch<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    for rule in &s.watch.rules {
        rows.push(setting_row(
            if rule.label.trim().is_empty() {
                "Rule"
            } else {
                rule.label.as_str()
            },
            describe(rule),
            small_button("Remove", theme::ghost_danger)
                .on_press(msg(Msg::RemoveRule(rule.clone()))),
        ));
    }
    let d = &p.rule;
    let kinds = row(EventKind::ALL.into_iter().map(|k| {
        checkbox(d.kinds.contains(&k))
            .label(kind_name(k))
            .on_toggle(move |on| msg(Msg::RuleKind(k, on)))
            .text_size(theme::TEXT_SM)
            .size(14)
            .into()
    }))
    .spacing(12)
    .wrap();
    let chip = |name: String, remove: Msg| -> Element<'a, Message> {
        button(text(format!("{name}  ×")).size(theme::TEXT_SM))
            .padding([3, 10])
            .style(theme::outline)
            .on_press(msg(remove))
            .into()
    };
    let people = row(d.people.iter().map(|w| {
        chip(
            who_name(w).to_string(),
            Msg::RuleUnperson(w.user_id.clone()),
        )
    }))
    .spacing(6)
    .wrap();
    let places = row(d
        .places
        .iter()
        .map(|pl| chip(pl.to_string(), Msg::RuleUnplace(pl.clone()))))
    .spacing(6)
    .wrap();
    let found = column(p.rule_found.iter().take(6).map(|w| {
        button(text(&w.name).size(theme::TEXT))
            .width(Length::Fill)
            .padding([5, 8])
            .style(theme::ghost)
            .on_press(msg(Msg::RulePerson(w.clone())))
            .into()
    }));
    let place_pick: Element<'a, Message> = if s.places.is_empty() {
        sel::muted("Floors and rooms show here once Kumo is in the office.").into()
    } else {
        pick_list(s.places.as_slice(), None::<PlaceChoice>, |pl| {
            msg(Msg::RulePlace(pl))
        })
        .placeholder("Add a floor or room")
        .text_size(theme::TEXT)
        .style(theme::pick)
        .menu_style(theme::pick_menu)
        .into()
    };
    rows.push(block(vec![
        sel::label("New rule").font(theme::SEMIBOLD).into(),
        text_input("Name, e.g. \u{201c}Amy writes\u{201d}", &d.label)
            .on_input(|v| msg(Msg::RuleLabel(v)))
            .size(theme::TEXT)
            .padding([5, 8])
            .style(theme::input)
            .into(),
        sel::muted("What (none ticked: anything)").into(),
        kinds.into(),
        sel::muted("From (nobody: anyone)").into(),
        people.into(),
        text_input("Add a person: type a name", &d.query)
            .on_input(|v| msg(Msg::Query(Search::Rule, v)))
            .size(theme::TEXT)
            .padding([5, 8])
            .style(theme::input)
            .into(),
        found.into(),
        sel::muted("Where (none: anywhere)").into(),
        places.into(),
        place_pick,
        row![
            Space::new().width(Length::Fill),
            small_button("Add rule", theme::primary)
                .on_press_maybe((!p.adding_rule).then(|| msg(Msg::AddRule))),
        ]
        .into(),
    ]));
    if let Some(setup) = &p.mcp {
        rows.push(block(vec![
            sel::label("Tell your agent").font(theme::SEMIBOLD).into(),
            sel::muted("Paste this to an agent so it watches with these rules:").into(),
            command(p, watch_prompt(&setup.watch)),
        ]));
    }
    rows.extend(note_line(&p.watch_note));
    section(
        "Saved watch rules",
        "An agent usually tells kumo-mcp watch what to watch for itself. These rules are used \
         only when it passes none.",
        rows,
    )
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 0.1 {
        format!("{mb:.1} MB")
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

fn storage<'a>(p: &'a RelayPane, s: &'a Snapshot) -> Element<'a, Message> {
    let field = |value: &'a str, unit: &'a str, on: fn(String) -> Msg| {
        row![
            text_input("", value)
                .on_input(move |v| msg(on(v)))
                .on_submit(msg(Msg::SaveLogs))
                .size(theme::TEXT)
                .padding([5, 8])
                .width(64)
                .style(theme::input),
            sel::muted(unit),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    };
    let mut rows = vec![
        setting_row(
            "Keep the log for",
            format!("The log takes {} now.", size(s.sizes.log_bytes)),
            field(&p.log_days, "days", Msg::LogDays),
        ),
        setting_row(
            "Log size limit",
            "All log files together. The oldest days go first.",
            field(&p.log_mb, "MB", Msg::LogMb),
        ),
    ];
    if p.logs_dirty {
        rows.push(
            container(row![
                Space::new().width(Length::Fill),
                small_button("Save", theme::primary).on_press(msg(Msg::SaveLogs)),
            ])
            .padding([10, 16])
            .into(),
        );
    }
    if let Some(a) = &s.sizes.audio {
        let folder = s.sizes.audio_folder.as_deref().unwrap_or("");
        let control: Element<'a, Message> = if p.confirm_delete_audio {
            row![
                small_button("Cancel", theme::ghost).on_press(msg(Msg::ConfirmDeleteAudio(false))),
                small_button("Delete", theme::ghost_danger).on_press(msg(Msg::DeleteAudio)),
            ]
            .spacing(6)
            .into()
        } else {
            small_button("Delete audio", theme::ghost_danger)
                .on_press_maybe((a.meetings > 0).then(|| msg(Msg::ConfirmDeleteAudio(true))))
                .into()
        };
        rows.push(setting_row(
            "Meeting audio",
            if p.confirm_delete_audio {
                format!(
                    "Delete the audio of every transcribed meeting in {folder}? The transcripts \
                     stay. This cannot be undone."
                )
            } else {
                format!(
                    "{} in {} meeting{}.",
                    size(a.bytes),
                    a.meetings,
                    if a.meetings == 1 { "" } else { "s" }
                )
            },
            control,
        ));
    }
    rows.extend(note_line(&p.storage_note));
    section(
        "Storage",
        "How much room the log and kept meeting audio take.",
        rows,
    )
}

fn report(p: &RelayPane) -> Element<'_, Message> {
    let items: Vec<Element<'_, Message>> = vec![
        text_input("Title: a short summary", &p.report_title)
            .on_input(|v| msg(Msg::ReportTitle(v)))
            .size(theme::TEXT)
            .padding([6, 8])
            .style(theme::input)
            .into(),
        text_editor(&p.report_body)
            .placeholder("What did you do, what did you expect, what happened instead?")
            .on_action(|a| msg(Msg::ReportBody(a)))
            .style(theme::editor)
            .size(theme::TEXT)
            .height(110)
            .padding(8)
            .into(),
    ];
    let mut rows = vec![
        block(items),
        switch(
            "Include the recent log",
            "The last lines of this computer's log, with the names, ids and paths Kumo \
             recognizes removed. Read it below first: anything left in it goes to GitHub.",
            p.report_include,
            Msg::ReportInclude,
        ),
    ];
    if p.report_include {
        rows.push(block(vec![match &p.report_log {
            Some(log) => scrollable(text(log).size(theme::TEXT_XS).font(Font::MONOSPACE))
                .height(160)
                .style(theme::scrollbar)
                .into(),
            None => sel::muted("Reading the log…").into(),
        }]));
    }
    rows.push(
        container(row![
            Space::new().width(Length::Fill),
            small_button("Open GitHub…", theme::primary).on_press_maybe(
                (!p.report_title.trim().is_empty()
                    && (!p.report_include || p.report_log.is_some()))
                .then(|| msg(Msg::Report))
            ),
        ])
        .padding([10, 16])
        .into(),
    );
    rows.extend(note_line(&p.report_note));
    section(
        "Report a problem",
        "GitHub opens with it filled in: add screenshots there and press Submit. GitHub \
         receives the draft as soon as it opens.",
        rows,
    )
}

/// The Relay's sections on the Settings page `page` (Phones or AI agents).
pub fn sections(app: &App, page: Page) -> Vec<Element<'_, Message>> {
    let agents_page = page == Page::Agents;
    let p = &app.relay_pane;
    let mut out = vec![status(app, page)];
    let Some(s) = &p.snapshot else {
        if let Some(e) = &p.load_error {
            out.push(sel::muted(e.as_str()).into());
        } else {
            out.push(sel::muted("Reading…").into());
        }
        return out;
    };
    if agents_page {
        out.extend([agents(p, s), ai_note(p, s), remote(p), watch(p, s)]);
    } else {
        out.extend([phones(p, s), storage(p, s), report(p)]);
    }
    out
}

/// The Relay's sections on Settings → Recordings.
pub fn recording_sections(app: &App) -> Vec<Element<'_, Message>> {
    let mut out = guide_sections(app, crate::onboarding::Step::Meetings);
    if let Some(s) = &app.relay_pane.snapshot {
        out.push(recordings(&app.relay_pane, s));
    }
    out
}

/// The setup guide's steps that show the Relay's settings: Phones, Meetings or AI agents, after
/// the Relay's status while it is not running.
pub fn guide_sections(app: &App, step: crate::onboarding::Step) -> Vec<Element<'_, Message>> {
    use crate::onboarding::Step;
    let p = &app.relay_pane;
    let mut out = Vec::new();
    if app.backend.bundled.status().is_none() {
        out.push(status(
            app,
            match step {
                Step::Agents => Page::Agents,
                Step::Meetings => Page::Recordings,
                _ => Page::Phones,
            },
        ));
    }
    let Some(s) = &p.snapshot else {
        out.push(match &p.load_error {
            Some(e) => sel::muted(e.as_str()).into(),
            None => sel::muted("Reading…").into(),
        });
        return out;
    };
    out.push(match step {
        Step::Phone => phones(p, s),
        Step::Meetings => meetings(p, s),
        Step::Agents => agents(p, s),
        _ => return out,
    });
    out
}

/// Whether a guide step's thing is set up, as far as the last read of the Relay knows: a phone
/// paired, the meetings module installed, an agent let in.
pub fn guide_done(app: &App, step: crate::onboarding::Step) -> bool {
    use crate::onboarding::Step;
    let Some(s) = &app.relay_pane.snapshot else {
        return false;
    };
    match step {
        Step::Phone => s.phone_seen || s.phones > 0,
        Step::Meetings => s
            .meetings
            .as_ref()
            .is_some_and(|m| matches!(m.status.module, ModuleState::Ready { .. })),
        Step::Agents => {
            s.agents_on
                && app
                    .relay_pane
                    .mcp
                    .as_ref()
                    .is_some_and(|setup| setup.agents.iter().any(|a| a.added))
        }
        _ => false,
    }
}
