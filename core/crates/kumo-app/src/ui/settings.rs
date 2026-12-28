//! Settings, in a dialog over the office, after T3 Code's settings page: sections, each a card
//! of rows separated by hairlines, with a label, a hint and a control on the right.

use iced::mouse::Interaction;
use iced::widget::{
    Canvas, Space, button, canvas, column, container, pick_list, row, scrollable, slider, stack,
    text, text_input, tooltip,
};
use iced::{Alignment, Border, Color, Element, Length, color};

use crate::app::{App, Main, Message, SettingKey, ThemeDraft};
use crate::icons::{Icon, icon};
use crate::look::{Edit, NameFont, NameWeight, Preset};
use crate::settings_page::{Grip, Page};
use crate::sound::{OutputDevice, Sound, SoundChoice};
use crate::theme::{self, DARK, LIGHT, Tokens, t};
use crate::themes;
use crate::ui::grab::{grab, resize_grips};
use crate::ui::motion::{self, reveal};
#[cfg(not(target_arch = "wasm32"))]
use crate::ui::popup::popup;
use crate::ui::widgets::{hline, icon_button, icon_label, sel, selectable, tip};

pub const SETTINGS_SCROLL: iced::widget::Id = iced::widget::Id::new("settings");
/// The sidebar's search (`/` puts the cursor in it).
pub const SETTINGS_SEARCH: iced::widget::Id = iced::widget::Id::new("settings-search");
/// The quick reaction picker's search (focused when it opens).
pub const QUICK_REACTION_SEARCH: iced::widget::Id = iced::widget::Id::new("quick-reaction-search");
const SIDEBAR_WIDTH: f32 = 220.0;
const EDGE: f32 = crate::settings_page::GRIP;
const CORNER: f32 = 14.0;

pub(crate) fn setting_row<'a>(
    title: &'a str,
    hint: impl text::IntoFragment<'a>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(
        row![
            column![
                selectable(title, theme::TEXT, t().foreground).font(theme::MEDIUM),
                selectable(hint, theme::TEXT_SM, t().muted),
            ]
            .spacing(2)
            .width(Length::Fill),
            control.into(),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .into()
}

/// A row with more rows under it that grow open while `open` and shrink away when not.
pub(crate) fn expanding<'a>(
    head: Element<'a, Message>,
    open: bool,
    more: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut list = column![];
    for r in more {
        list = list.push(hline()).push(r);
    }
    column![head, reveal(open, list)].into()
}

fn section_heading<'a>(title: &'a str) -> iced_selection::Text<'a> {
    selectable(title, theme::TITLE, t().foreground).font(theme::SEMIBOLD)
}

pub(crate) fn section<'a>(
    title: &'a str,
    hint: &'a str,
    rows: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut list = column![];
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        list = list.push(r);
        if i + 1 < n {
            list = list.push(hline());
        }
    }
    column![
        if hint.is_empty() {
            column![section_heading(title)]
        } else {
            column![
                section_heading(title),
                selectable(hint, theme::TEXT_SM, t().muted)
            ]
            .spacing(2)
        },
        container(list).width(Length::Fill).style(theme::card),
    ]
    .spacing(10)
    .into()
}

/// A miniature of a palette: background, a panel strip, two lines of text and the accent.
fn swatch<'a>(tk: Tokens, split: Option<Tokens>) -> Element<'a, Message> {
    let mini = move |tk: Tokens, w: f32| -> Element<'a, Message> {
        let line = move |c: Color, w: f32| {
            container(Space::new().width(w).height(5)).style(move |_| container::Style {
                background: Some(c.into()),
                border: Border {
                    radius: 3.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
        };
        container(
            row![
                container(column![line(tk.subtle, 14.0), line(tk.subtle, 10.0)].spacing(4))
                    .padding([8, 6])
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(tk.card.into()),
                        ..container::Style::default()
                    }),
                column![
                    line(tk.foreground, (w - 40.0).max(20.0)),
                    line(tk.muted, (w - 56.0).max(14.0)),
                    Space::new().height(Length::Fill),
                    container(Space::new().width(22).height(8)).style(move |_| {
                        container::Style {
                            background: Some(tk.primary.into()),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }
                    }),
                ]
                .spacing(4)
                .padding([8, 6]),
            ]
            .height(Length::Fill),
        )
        .width(w)
        .height(64)
        .style(move |_| container::Style {
            background: Some(tk.background.into()),
            ..container::Style::default()
        })
        .into()
    };
    let inner: Element<_> = match split {
        Some(other) => row![mini(tk, 60.0), mini(other, 60.0)].into(),
        None => mini(tk, 120.0),
    };
    container(inner)
        .clip(true)
        .style(|_| container::Style {
            border: Border {
                color: t().border,
                width: 1.0,
                radius: theme::RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn theme_card<'a>(
    name: String,
    preview: Element<'a, Message>,
    selected: bool,
    on_press: Message,
    actions: Option<(String, String)>,
) -> Element<'a, Message> {
    let mut title_row = row![
        text(name)
            .size(theme::TEXT_SM)
            .font(theme::MEDIUM)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None)
    ]
    .align_y(Alignment::Center);
    if let Some((edit, delete)) = actions {
        title_row = title_row
            .push(small_icon(Icon::Pencil, Message::EditTheme(edit), "Edit"))
            .push(small_icon(
                Icon::TrashTwo,
                Message::DeleteTheme(delete),
                "Delete",
            ));
    }
    button(column![preview, title_row].spacing(6))
        .padding(6)
        .width(134)
        .style(move |th, status| {
            let mut st = theme::row(selected)(th, status);
            st.border = Border {
                color: if selected {
                    t().primary
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 2.0 } else { 0.0 },
                radius: (theme::RADIUS + 2.0).into(),
            };
            st
        })
        .on_press(on_press)
        .into()
}

fn small_icon<'a>(glyph: Icon, msg: Message, hint: &'a str) -> Element<'a, Message> {
    tip(
        button(
            container(icon(glyph, 12.0, t().muted))
                .center_x(20)
                .center_y(20),
        )
        .padding(0)
        .style(theme::ghost)
        .on_press(msg),
        hint,
        tooltip::Position::Top,
    )
}

/// Every theme as a card: System, the built-in ones, yours, and "New theme".
fn theme_grid(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let mut cards: Vec<Element<_>> = vec![theme_card(
        "System".into(),
        swatch(LIGHT, Some(DARK)),
        s.theme == themes::SYSTEM,
        Message::SelectTheme(themes::SYSTEM.into()),
        None,
    )];
    for p in themes::PRESETS.iter() {
        cards.push(theme_card(
            p.name.into(),
            swatch(p.tokens(), None),
            s.theme == p.id,
            Message::SelectTheme(p.id.into()),
            None,
        ));
    }
    for c in &s.custom_themes {
        let Some(base) = c.base() else { continue };
        cards.push(theme_card(
            c.name.clone(),
            swatch(Tokens::derive(base), None),
            s.theme == c.id,
            Message::SelectTheme(c.id.clone()),
            Some((c.id.clone(), c.id.clone())),
        ));
    }
    cards.push(
        button(
            container(
                column![
                    icon(Icon::Plus, 18.0, t().muted),
                    text("New theme").size(theme::TEXT_SM).color(t().muted)
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .center_x(122)
            .center_y(88),
        )
        .padding(6)
        .width(134)
        .style(|th, status| {
            let mut st = theme::outline(th, status);
            st.border.radius = (theme::RADIUS + 2.0).into();
            st
        })
        .on_press(Message::NewTheme)
        .into(),
    );
    row(cards).spacing(8).wrap().vertical_spacing(8).into()
}

/// Quick picks per colour, light or dark.
fn suggestions(slot: usize, dark: bool) -> &'static [&'static str] {
    match (slot, dark) {
        (0, true) => &[
            "#000000", "#0a0f1e", "#0e1716", "#17141f", "#1c1c1f", "#2b303b",
        ],
        (0, false) => &[
            "#ffffff", "#fcfcfd", "#f6f5f1", "#fbf8f1", "#f4f6fb", "#f3f0ff",
        ],
        (1, true) => &[
            "#111111", "#10172a", "#152220", "#1e1a29", "#26262b", "#323844",
        ],
        (1, false) => &[
            "#f7f7f8", "#edebe4", "#f2ecdf", "#eaeef7", "#f1f5f9", "#ebe5ff",
        ],
        (2, true) => &[
            "#f5f5f5", "#e4e8f3", "#e7efed", "#e6e1f2", "#eceff4", "#fafaf9",
        ],
        (2, false) => &[
            "#18181b", "#1f2a29", "#2b2925", "#111827", "#1e1b4b", "#3f3f46",
        ],
        _ => &[
            "#346bf1", "#7c9cff", "#2f7a55", "#7fd18f", "#eb6f92", "#c2410c", "#f59e0b", "#8b5cf6",
            "#06b6d4", "#ef4444",
        ],
    }
}

fn color_row<'a>(slot: usize, value: &'a str, dark: bool) -> Element<'a, Message> {
    let current = themes::parse_hex(value);
    let chip = move |c: Color, size: f32, ring: bool| {
        container(Space::new().width(size).height(size)).style(move |_| container::Style {
            background: Some(c.into()),
            border: Border {
                color: if ring { t().primary } else { t().input },
                width: if ring { 2.0 } else { 1.0 },
                radius: 6.0.into(),
            },
            ..container::Style::default()
        })
    };
    let picks = row(suggestions(slot, dark).iter().filter_map(|hex| {
        let c = themes::parse_hex(hex)?;
        Some(
            button(chip(c, 18.0, current == Some(c)))
                .padding(1)
                .style(theme::plain)
                .on_press(Message::DraftColor(slot, (*hex).to_string()))
                .into(),
        )
    }))
    .spacing(4);
    row![
        text(ThemeDraft::SLOTS[slot])
            .size(theme::TEXT)
            .font(theme::MEDIUM)
            .width(92),
        chip(current.unwrap_or(Color::TRANSPARENT), 24.0, false),
        text_input("#rrggbb", value)
            .on_input(move |v| Message::DraftColor(slot, v))
            .size(theme::TEXT)
            .padding([5, 8])
            .width(92)
            .style(move |th, st| {
                let mut s = theme::input(th, st);
                if current.is_none() {
                    s.border.color = t().destructive;
                }
                s
            }),
        picks,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// The theme editor: a name, light or dark, four colours. The app wears the draft live.
fn editor(d: &ThemeDraft) -> Element<'_, Message> {
    let seg = |label: &'static str, dark: bool| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([5, 12])
            .style(theme::segment(d.dark == dark))
            .on_press(Message::DraftDark(dark))
    };
    let valid = d.base().is_some();
    column![
        row![
            text_input("Theme name", &d.name)
                .on_input(Message::DraftName)
                .size(theme::TEXT)
                .padding([7, 10])
                .style(theme::input),
            container(row![seg("Light", false), seg("Dark", true)].spacing(2))
                .padding(2)
                .style(theme::track),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        color_row(0, &d.colors[0], d.dark),
        color_row(1, &d.colors[1], d.dark),
        color_row(2, &d.colors[2], d.dark),
        color_row(3, &d.colors[3], d.dark),
        sel::muted("Borders, secondary text and hover colours follow from these four. Kumo shows the theme while you edit it."),
        row![
            Space::new().width(Length::Fill),
            button(text("Cancel").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::outline)
                .on_press(Message::CancelTheme),
            button(text("Save theme").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::primary)
                .on_press_maybe(valid.then_some(Message::SaveTheme)),
        ]
        .spacing(8),
    ]
    .spacing(12)
    .padding(16)
    .into()
}

/// A live sample of the avatar look: two made-up people without photos, one of them away.
/// Never real people: Settings may be on a shared screen.
struct AvatarPreview<'a> {
    images: &'a crate::images::Images,
}

const SAMPLE_PEOPLE: [&str; 2] = ["John Doe", "Jane Doe"];

impl canvas::Program<Message> for AvatarPreview<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        use crate::ui::map::{AVATAR_SIZE, draw_avatar, name_plate, status_badge};
        let look = crate::look::get();
        // Avatars first, then plates and badges in a second geometry: iced draws a
        // geometry's meshes before its images.
        let mut floor = canvas::Frame::new(renderer, bounds.size());
        floor.fill_rectangle(
            iced::Point::ORIGIN,
            bounds.size(),
            theme::faded(color!(0xd8c3a0)),
        );
        let d = (AVATAR_SIZE * 0.62 * look.scale).max(16.0);
        let me = iced::Point::new(bounds.width * 0.32, bounds.height * 0.46);
        let other = iced::Point::new(bounds.width * 0.68, bounds.height * 0.46);
        let [john, jane] = SAMPLE_PEOPLE;
        draw_avatar(&mut floor, self.images, "", john, me, d);
        draw_avatar(&mut floor, self.images, "", jane, other, d);
        let mut labels = canvas::Frame::new(renderer, bounds.size());
        name_plate(&mut labels, john, me, d, &look);
        name_plate(&mut labels, jane, other, d, &look);
        if look.badges {
            status_badge(
                &mut labels,
                other,
                d,
                theme::faded(theme::AWAY),
                theme::faded(Color::WHITE),
                Icon::Coffee,
            );
        }
        vec![floor.into_geometry(), labels.into_geometry()]
    }
}

fn slider_row<'a>(
    title: &'a str,
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    step: f32,
    shown: String,
    on_change: fn(f32) -> Edit,
) -> Element<'a, Message> {
    row![
        text(title).size(theme::TEXT).font(theme::MEDIUM).width(130),
        slider(range, value, move |v| Message::Look(on_change(v)))
            .on_release(Message::LookSettled(None))
            .step(step)
            .width(Length::Fill),
        text(shown)
            .size(theme::TEXT_SM)
            .color(t().muted)
            .width(48)
            .align_x(iced::alignment::Horizontal::Right),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn choice_row<'a, T: Copy + PartialEq + 'a>(
    title: &'a str,
    options: &'a [T],
    current: T,
    label: fn(T) -> &'static str,
    on_pick: fn(T) -> Edit,
) -> Element<'a, Message> {
    let items = row(options.iter().map(|o| {
        button(text(label(*o)).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([5, 12])
            .style(theme::segment(*o == current))
            .on_press(Message::Look(on_pick(*o)))
            .into()
    }))
    .spacing(2);
    row![
        text(title).size(theme::TEXT).font(theme::MEDIUM).width(130),
        container(items).padding(2).style(theme::track),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn hex_row<'a>(
    title: &'a str,
    value: &'a str,
    picks: &'static [&'static str],
    on_change: fn(String) -> Edit,
) -> Element<'a, Message> {
    let current = themes::parse_hex(value);
    let chip = move |c: Color, size: f32, ring: bool| {
        container(Space::new().width(size).height(size)).style(move |_| container::Style {
            background: Some(c.into()),
            border: Border {
                color: if ring { t().primary } else { t().input },
                width: if ring { 2.0 } else { 1.0 },
                radius: 6.0.into(),
            },
            ..container::Style::default()
        })
    };
    let quick = row(picks.iter().filter_map(|hex| {
        let c = themes::parse_hex(hex)?;
        Some(
            button(chip(c, 18.0, current == Some(c)))
                .padding(1)
                .style(theme::plain)
                .on_press(Message::Look(on_change((*hex).to_string())))
                .into(),
        )
    }))
    .spacing(4);
    row![
        text(title).size(theme::TEXT).font(theme::MEDIUM).width(130),
        chip(current.unwrap_or(Color::TRANSPARENT), 24.0, false),
        text_input("#rrggbb", value)
            .on_input(move |v| Message::Look(on_change(v)))
            .size(theme::TEXT)
            .padding([5, 8])
            .width(92)
            .style(move |th, st| {
                let mut s = theme::input(th, st);
                if current.is_none() {
                    s.border.color = t().destructive;
                }
                s
            }),
        quick,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// Settings → This computer: start at login, the tray, idle, updates.
pub(crate) fn desktop_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let switch = |title: &'static str, hint: &'static str, on: bool, msg: Message| {
        setting_row(
            title,
            hint,
            motion::switch(on).on_toggle(move |_| msg.clone()),
        )
    };
    let mut rows = vec![
        switch(
            "Start at login",
            "Open Kumo when you sign in to this computer.",
            app.start_at_login,
            Message::ToggleStartAtLogin,
        ),
        switch(
            if cfg!(target_os = "macos") {
                "Keep running in the menu bar"
            } else {
                "Keep running in the tray"
            },
            "Closing the window hides Kumo; the tray icon brings it back. Off: closing quits.",
            s.close_to_tray,
            Message::ToggleSetting(SettingKey::CloseToTray),
        ),
    ];
    if cfg!(target_os = "macos") {
        rows.push(switch(
            "Black-and-white menu bar icon",
            "Kumo's icon in the menu bar looks like the icons next to it; a dot shows something \
             unread. Off: the coloured app icon.",
            s.monochrome_tray_icon,
            Message::ToggleSetting(SettingKey::MonochromeTrayIcon),
        ));
    }
    rows.extend([
        setting_row(
            "Away when idle",
            "After this many minutes without keyboard or mouse input, your status turns Away; \
             it turns back to Available when you return.",
            segments(
                &crate::idle::MINUTES,
                s.away_when_idle_minutes,
                |n| {
                    if n == 0 {
                        "Off".into()
                    } else {
                        format!("{n} min")
                    }
                },
                Message::IdleMinutes,
            ),
        ),
        update_row(app),
    ]);
    section("This computer", "", rows)
}

/// The update button the Updates row and the update bar share; None while nothing can be pressed.
fn update_button<'a>(
    app: &App,
    check: &str,
    install: impl FnOnce(&str) -> String,
    small: bool,
) -> Option<Element<'a, Message>> {
    use crate::updater::{RELEASES, UpdateState as U, Way};
    let (label, msg, primary) = match (&app.update, &app.update_way) {
        (_, Way::Never) | (U::Restarting(_), _) => return None,
        (U::Available(v), Way::InApp) => (install(v), Some(Message::UpdateInstall), true),
        (U::Available(_), Way::Command(cmd)) => (
            "Copy command".into(),
            Some(Message::CopyText(cmd.to_string())),
            true,
        ),
        (U::Available(_), Way::Download) => (
            "Download".into(),
            Some(Message::OpenUrl(RELEASES.to_string())),
            true,
        ),
        (U::Checking, _) => ("Checking…".into(), None, false),
        (U::Downloading { .. }, _) => ("Updating…".into(), None, true),
        (U::Failed(_) | U::UpToDate | U::Unknown, _) => {
            (check.to_string(), Some(Message::UpdateCheck(true)), false)
        }
    };
    let (size, padding) = if small {
        (theme::TEXT_SM, [5, 10])
    } else {
        (theme::TEXT, [6, 12])
    };
    Some(
        button(text(label).size(size).font(theme::MEDIUM))
            .padding(padding)
            .style(if primary {
                theme::primary
            } else {
                theme::outline
            })
            .on_press_maybe(msg)
            .into(),
    )
}

/// Kumo's version, what the updater knows and the one thing to do about it.
fn update_row(app: &App) -> Element<'_, Message> {
    use crate::updater::{UpdateState as U, VERSION, Way};
    const APP: &str = crate::APP_SHORT;
    let hint = match (&app.update, &app.update_way) {
        (_, Way::Never) => format!("{APP} {VERSION}, built from source: update with git pull."),
        (U::Available(v), Way::InApp) => format!(
            "{APP} {v} is available (you have {VERSION}). It checks its signature, installs it and restarts."
        ),
        (U::Available(v), Way::Command(cmd)) => {
            format!("{APP} {v} is available (you have {VERSION}). Update it in a terminal: {cmd}")
        }
        (U::Available(v), Way::Download) => format!("{APP} {v} is available (you have {VERSION})."),
        (U::Checking, _) => format!("{APP} {VERSION}. Checking for updates…"),
        (U::Downloading { version, percent }, _) => {
            format!("Downloading {APP} {version}… {percent}%")
        }
        (U::Restarting(v), _) => format!("{APP} {v} is installed; restarting…"),
        (U::Failed(e), _) => format!("{APP} {VERSION}. The update failed: {e}."),
        (U::UpToDate, _) => format!("{APP} {VERSION} is the latest version."),
        (U::Unknown, _) => format!("{APP} {VERSION}."),
    };
    let control = update_button(app, "Check now", |v| format!("Update to {v}"), false)
        .unwrap_or_else(|| Space::new().width(0).into());
    setting_row("Updates", hint, control)
}

/// Every Settings page's update corner; none where Kumo cannot update itself (built from
/// source, the browser).
fn update_bar(app: &App) -> Option<Element<'_, Message>> {
    use crate::updater::{UpdateState as U, VERSION, Way};
    if app.update_way == Way::Never {
        return None;
    }
    let control = update_button(app, "Check for updates", |_| "Update now".into(), true)
        .unwrap_or_else(|| Space::new().width(0).into());
    let status = match &app.update {
        U::Available(v) => format!("{v} is available (you have {VERSION})"),
        U::Checking => format!("{VERSION} · checking…"),
        U::Downloading { version, percent } => format!("Downloading {version}… {percent}%"),
        U::Restarting(v) => format!("{v} is installed; restarting…"),
        U::Failed(_) => format!("{VERSION} · the update failed"),
        U::UpToDate => format!("{VERSION} is the latest version"),
        U::Unknown => VERSION.to_string(),
    };
    Some(
        container(
            row![
                // Pushed right by a space: the selection ignores a text's own alignment.
                Space::new().width(Length::Fill),
                sel::muted(format!("{} {status}", crate::APP_SHORT)),
                control,
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([12, 20])
        .into(),
    )
}

/// The browser cannot list its fonts: the built-in ones only.
#[cfg(target_arch = "wasm32")]
fn name_font_row(app: &App) -> Element<'_, Message> {
    choice_row(
        "Name font",
        &NameFont::ALL,
        app.settings.avatar.font,
        NameFont::label,
        Edit::Font,
    )
}

/// The most families the list shows at once: each is drawn in its own font, and the first
/// look at a font reads its file. Searching narrows it.
#[cfg(not(target_arch = "wasm32"))]
const FONTS_SHOWN: usize = 80;

/// The name font: a button showing it in itself, opening a searchable list of the built-in
/// fonts and every family installed, each drawn in its own font.
#[cfg(not(target_arch = "wasm32"))]
fn name_font_row(app: &App) -> Element<'_, Message> {
    let l = &app.settings.avatar;
    let family = l.font_family.as_deref().and_then(crate::fonts::installed);
    let (current, current_font) = match family {
        Some(f) if crate::fonts::shows_own_name(f) => (f, iced::Font::with_name(f)),
        Some(f) => (f, theme::FONT),
        None => (l.font.label(), l.font.font()),
    };
    let open = app.font_picker.is_some();
    let toggle = button(
        row![
            text(current)
                .size(theme::TEXT)
                .font(current_font)
                .width(Length::Fill)
                .wrapping(text::Wrapping::None),
            icon(Icon::ChevronDown, 14.0, t().muted),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([5, 10])
    .width(220)
    .style(theme::outline)
    .on_press(Message::FontPicker(!open));
    // Built only while open: drawing the families loads their fonts.
    let panel = app.font_picker.as_ref().map(|query| {
        let item = |label: &'static str, font: iced::Font, on: bool, edit: Edit| {
            button(text(label).size(theme::TEXT).font(font))
                .padding([5, 10])
                .width(Length::Fill)
                .style(theme::row(on))
                .on_press(Message::Look(edit))
                .into()
        };
        let mut items: Vec<Element<_>> = NameFont::ALL
            .iter()
            .filter(|f| !crate::fonts::matching(&[f.label()], query).is_empty())
            .map(|f| {
                item(
                    f.label(),
                    f.font(),
                    family.is_none() && *f == l.font,
                    Edit::Font(*f),
                )
            })
            .collect();
        let found = crate::fonts::matching(crate::fonts::families(), query);
        let more = found.len().saturating_sub(FONTS_SHOWN);
        items.extend(found.into_iter().take(FONTS_SHOWN).map(|f| {
            item(
                f,
                if crate::fonts::shows_own_name(f) {
                    iced::Font::with_name(f)
                } else {
                    theme::FONT
                },
                family == Some(f),
                Edit::Family(f.to_string()),
            )
        }));
        let mut list = column(items).spacing(1);
        if more > 0 {
            list = list.push(
                container(sel::muted(format!("{more} more: type to narrow the list")))
                    .padding([6, 10]),
            );
        }
        container(
            column![
                text_input("Search fonts", query)
                    .id(FONT_SEARCH)
                    .on_input(Message::FontQuery)
                    .size(theme::TEXT)
                    .padding([6, 10])
                    .style(theme::input),
                scrollable(container(list).padding([0, 4]))
                    .height(Length::Fixed(240.0))
                    .style(theme::scrollbar),
            ]
            .spacing(6),
        )
        .padding(6)
        .style(theme::popover(1.0))
        .into()
    });
    row![
        text("Name font")
            .size(theme::TEXT)
            .font(theme::MEDIUM)
            .width(130),
        popup(toggle, panel, Message::FontPicker(false))
            .width(280.0)
            .max_height(300.0),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

/// The name font list's search field, focused when the list opens.
pub const FONT_SEARCH: iced::widget::Id = iced::widget::Id::new("font-search");

/// Settings → Avatars and names: everything about how people look on the map.
fn avatar_section(app: &App) -> Element<'_, Message> {
    let l = &app.settings.avatar;
    let preview = Canvas::new(AvatarPreview {
        images: &app.images,
    })
    .width(Length::Fill)
    .height(190);
    let presets = row(Preset::ALL.map(|p| {
        let on = p.look() == *l;
        button(text(p.label()).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([5, 12])
            .style(theme::segment(on))
            .on_press(Message::Look(Edit::Preset(p)))
            .into()
    }))
    .spacing(2);
    let body = column![
        container(preview).clip(true).style(|_| container::Style {
            border: Border {
                color: t().border,
                width: 1.0,
                radius: theme::RADIUS.into(),
            },
            ..container::Style::default()
        }),
        row![
            text("Preset")
                .size(theme::TEXT)
                .font(theme::MEDIUM)
                .width(130),
            container(presets).padding(2).style(theme::track),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        slider_row(
            "Corners",
            0.0..=0.5,
            l.corner,
            0.01,
            match (l.corner * 100.0).round() as u8 {
                0 => "Square".into(),
                50 => "Round".into(),
                n => format!("{n}%"),
            },
            Edit::Corner
        ),
        slider_row(
            "Avatar size",
            0.6..=1.4,
            l.scale,
            0.05,
            format!("{}%", (l.scale * 100.0).round()),
            Edit::Scale
        ),
        name_font_row(app),
        choice_row(
            "Name weight",
            &NameWeight::ALL,
            l.weight,
            NameWeight::label,
            Edit::Weight
        ),
        slider_row(
            "Name size",
            10.0..=22.0,
            l.size,
            0.5,
            format!("{}", l.size),
            Edit::Size
        ),
        hex_row(
            "Name colour",
            &l.text,
            &[
                "#faf9f5", "#ffffff", "#e5e7eb", "#fde68a", "#bbf7d0", "#111111"
            ],
            Edit::Text
        ),
        hex_row(
            "Plate colour",
            &l.plate,
            &[
                "#000000", "#18181b", "#1e3a8a", "#14532d", "#7c2d12", "#ffffff"
            ],
            Edit::Plate
        ),
        slider_row(
            "Plate opacity",
            0.0..=1.0,
            l.plate_opacity,
            0.05,
            format!("{}%", (l.plate_opacity * 100.0).round()),
            Edit::PlateOpacity
        ),
        slider_row(
            "Plate corners",
            0.0..=16.0,
            l.plate_radius,
            1.0,
            format!("{}", l.plate_radius),
            Edit::PlateRadius
        ),
        row![
            column![
                sel::label("Status badges").font(theme::MEDIUM),
                sel::muted("Away and raised hand, on the avatar's corner"),
            ]
            .spacing(2)
            .width(Length::Fill),
            motion::switch(l.badges).on_toggle(|on| Message::Look(Edit::Badges(on))),
        ]
        .align_y(Alignment::Center),
        row![
            column![
                sel::label("Readable names far out").font(theme::MEDIUM),
                sel::muted(
                    "Names keep a readable size when you zoom out; off, they shrink with the map"
                ),
            ]
            .spacing(2)
            .width(Length::Fill),
            motion::switch(l.far_names).on_toggle(|on| Message::Look(Edit::FarNames(on))),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(14)
    .padding(16);
    column![
        column![
            section_heading("Avatars and names"),
            selectable(
                "How people look on the map. Kumospace is the official app's look.",
                theme::TEXT_SM,
                t().muted
            ),
        ]
        .spacing(2),
        container(body).width(Length::Fill).style(theme::card),
    ]
    .spacing(10)
    .into()
}

fn appearance_section(app: &App) -> Element<'_, Message> {
    let body: Element<_> = match &app.theme_editor {
        Some(d) => container(editor(d))
            .width(Length::Fill)
            .style(theme::card)
            .into(),
        None => theme_grid(app),
    };
    column![
        column![
            section_heading(match &app.theme_editor {
                Some(d) if d.id.is_some() => "Edit theme",
                Some(_) => "New theme",
                None => "Theme",
            }),
            selectable(
                if app.theme_editor.is_some() {
                    "Pick four colours, or type them as hex."
                } else {
                    "System follows your computer between Kumo Light and Kumo Dark."
                },
                theme::TEXT_SM,
                t().muted
            ),
        ]
        .spacing(2),
        body,
    ]
    .spacing(10)
    .into()
}

/// The settings dialog: a sidebar of pages with a search, and the page. With a `size` (its
/// outer edge) its title moves it and a margin of grips around it resizes it.
pub fn dialog<'a>(app: &'a App, m: &'a Main, size: Option<(f32, f32)>) -> Element<'a, Message> {
    let title = container(
        row![
            // Plain: the title is the dialog's grab handle, and a selectable text takes the press.
            text(if m.guide.is_some() {
                "Set up Kumo"
            } else {
                "Settings"
            })
            .size(18.0)
            .font(theme::SEMIBOLD),
            Space::new().width(Length::Fill),
            icon_button(Icon::X, Some(Message::CloseSettings), "Close"),
        ]
        .align_y(Alignment::Center),
    )
    .padding([12, 16]);
    let body = |title: Element<'a, Message>, (w, h): (f32, f32)| {
        let page = match m.guide {
            Some(guide) => crate::ui::guide::view(app, m, guide),
            None => view(app, m),
        };
        container(column![title, hline(), page])
            .width(Length::Fixed(w))
            .height(Length::Fixed(h))
            .style(theme::popover(1.0))
    };
    let Some((w, h)) = size else {
        let (w, h) = crate::settings_page::DEFAULT_SIZE;
        return body(title.into(), (w - 2.0 * EDGE, h - 2.0 * EDGE)).into();
    };
    let title = grab(
        title,
        |p| Message::SettingsGrab(Grip::Move, p),
        Message::SettingsRelease,
        Interaction::Grab,
    )
    .on_double_click(Message::SettingsResetFrame);
    let inner = ((w - 2.0 * EDGE).max(0.0), (h - 2.0 * EDGE).max(0.0));
    stack![container(body(title.into(), inner)).padding(EDGE), grips()].into()
}

/// The cursor over a grip of the dialog, and while it is dragged.
pub fn grip_cursor(grip: Grip) -> Interaction {
    match grip {
        Grip::Move => Interaction::Grabbing,
        Grip::Resize(edges) => edges.cursor(),
    }
}

/// The margin around the dialog, outside its border so it never covers the page's scrollbar.
fn grips<'a>() -> Element<'a, Message> {
    resize_grips(
        EDGE,
        CORNER,
        |e, p| Message::SettingsGrab(Grip::Resize(e), p),
        Message::SettingsRelease,
    )
}

/// Where a sound comes from, as the Sounds section offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundSource {
    Kumospace,
    Kumo,
    File,
}

impl SoundSource {
    #[cfg(not(target_arch = "wasm32"))]
    const ALL: [SoundSource; 3] = [SoundSource::Kumospace, SoundSource::Kumo, SoundSource::File];
    /// The browser cannot keep a file from this computer.
    #[cfg(target_arch = "wasm32")]
    const ALL: [SoundSource; 2] = [SoundSource::Kumospace, SoundSource::Kumo];

    fn of(choice: &SoundChoice) -> Self {
        match choice {
            SoundChoice::Kumospace => SoundSource::Kumospace,
            SoundChoice::Kumo => SoundSource::Kumo,
            SoundChoice::File(_) => SoundSource::File,
        }
    }
}

impl std::fmt::Display for SoundSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SoundSource::Kumospace => "Kumospace",
            SoundSource::Kumo => "Kumo tone",
            SoundSource::File => "My file…",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Speakers {
    System,
    Device(OutputDevice),
    Absent(OutputDevice),
}

impl Speakers {
    pub fn device(self) -> Option<OutputDevice> {
        match self {
            Speakers::System => None,
            Speakers::Device(d) | Speakers::Absent(d) => Some(d),
        }
    }
}

impl std::fmt::Display for Speakers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Speakers::System => f.write_str("System default"),
            Speakers::Device(d) => f.write_str(&d.name),
            Speakers::Absent(d) => write!(f, "{} (not connected: system default)", d.name),
        }
    }
}

/// The official app's Settings → Alerts sounds and the other sounds it plays, plus one for
/// mentions. Each plays the official sound by default, Kumo's tone or a file of your own.
fn sounds_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let switch = |on: bool, key: SettingKey| {
        motion::switch(on).on_toggle(move |_| Message::ToggleSetting(key))
    };
    let play = setting_row(
        "Play sounds",
        "Off silences every sound below",
        switch(s.sounds, SettingKey::Sounds),
    );
    let mut rows = Vec::new();
    rows.push(setting_row(
        "Volume",
        "The Kumospace app plays its sounds at 20 %",
        row![
            slider(0..=100u8, s.sound_volume, Message::SoundVolume).width(160),
            text(format!("{} %", s.sound_volume))
                .size(theme::TEXT_SM)
                .width(44),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ));
    if cfg!(not(target_arch = "wasm32")) {
        let mut options = vec![Speakers::System];
        options.extend(app.sound_devices.iter().cloned().map(Speakers::Device));
        let live = |d: &OutputDevice| app.sound_devices.iter().find(|x| x.id == d.id);
        let chosen = match &s.sound_device {
            None => Speakers::System,
            Some(d) if let Some(live) = live(d) => Speakers::Device(live.clone()),
            // Not read yet: not "not connected" for the moment before the list arrives.
            Some(d) if app.sound_devices.is_empty() => Speakers::Device(d.clone()),
            Some(d) => {
                options.push(Speakers::Absent(d.clone()));
                Speakers::Absent(d.clone())
            }
        };
        rows.push(setting_row(
            "Speakers for sounds",
            "System default follows the system: headphones while you wear them",
            pick_list(options, Some(chosen), Message::SoundDevice)
                .on_open(Message::ReadSoundDevices)
                .text_size(theme::TEXT)
                .width(220)
                .style(theme::pick)
                .menu_style(theme::pick_menu),
        ));
    }
    let kinds: [(&str, &str, bool, SettingKey, Sound); 11] = [
        (
            "Direct messages",
            "A new DM or group DM",
            s.sound_direct,
            SettingKey::SoundDirect,
            Sound::Message,
        ),
        (
            "Mentions",
            "@you, @here and @channel in channels",
            s.sound_mentions,
            SettingKey::SoundMentions,
            Sound::Mention,
        ),
        (
            "Floor messages",
            "Nearby and Public Chat",
            s.sound_floor_chat,
            SettingKey::SoundFloorChat,
            Sound::Message,
        ),
        (
            "Someone nudges me",
            "",
            s.sound_nudges,
            SettingKey::SoundNudges,
            Sound::Nudge,
        ),
        (
            "Someone knocks on a Door",
            "",
            s.sound_knocks,
            SettingKey::SoundKnocks,
            Sound::Knock,
        ),
        (
            "A Door opens",
            "Your Room's",
            s.sound_doors,
            SettingKey::SoundDoors,
            Sound::DoorOpen,
        ),
        (
            "A Door closes",
            "Your Room's",
            s.sound_doors,
            SettingKey::SoundDoors,
            Sound::DoorClose,
        ),
        (
            "Someone enters",
            "Only while fewer than 30 people are on the Floor",
            s.sound_enter,
            SettingKey::SoundEnter,
            Sound::Enter,
        ),
        (
            "Someone enters or leaves earshot",
            "In a call, while Kumo is in the background",
            s.sound_range,
            SettingKey::SoundRange,
            Sound::RangeEnter,
        ),
        (
            "You enter someone's earshot",
            "In a call: you walk up to people or join where they are, also while Kumo is in front",
            s.sound_range_mine,
            SettingKey::SoundRangeMine,
            Sound::RangeEnter,
        ),
        (
            "A recording starts",
            "Of a call you are in",
            s.sound_recording,
            SettingKey::SoundRecording,
            Sound::Recording,
        ),
    ];
    // Direct messages and floor messages share the message sound; the second row only
    // switches its kind.
    let mut shown_choice: Vec<Sound> = Vec::new();
    for (title, hint, on, key, sound) in kinds {
        let mut controls = row![].spacing(10).align_y(Alignment::Center);
        if !shown_choice.contains(&sound) {
            shown_choice.push(sound);
            controls = controls.push(sound_source(app, sound));
            if sound == Sound::RangeEnter {
                // Entering and leaving earshot are two sounds under one switch.
                controls = controls.push(sound_source(app, Sound::RangeLeave));
            }
        }
        controls = controls
            .push(icon_button(
                Icon::Play,
                Some(Message::PreviewSound(sound)),
                "Play",
            ))
            .push(switch(on, key));
        rows.push(setting_row(title, hint, controls));
    }
    rows.push(setting_row(
        "Sound effects",
        "Pets, cars, gongs and other furniture you or people near you click, a drink poured",
        switch(s.sound_effects, SettingKey::SoundEffects),
    ));
    rows.push(setting_row(
        "Ambient sounds",
        "Music and ambience of furniture near you, like a campfire",
        switch(s.ambient_sounds, SettingKey::AmbientSounds),
    ));
    let rows = vec![expanding(play, s.sounds, rows)];
    section(
        "Sounds",
        "As in the Kumospace app, or your own: Kumo's tones or sound files (MP3, WAV, Ogg, FLAC).",
        rows,
    )
}

/// Around the Floor: the theme's gradient or a picture, which may drift with the view.
fn backdrop_row(app: &App) -> Element<'_, Message> {
    use crate::backdrop::Msg;
    let b = &app.settings.backdrop;
    let small = |label: &'static str, msg: Msg| {
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([4, 10])
            .style(theme::outline)
            .on_press(Message::Backdrop(msg))
    };
    let mut controls = row![].spacing(8).align_y(Alignment::Center);
    if b.picture.is_some() {
        controls = controls.push(small("Remove", Msg::Clear));
    }
    if cfg!(not(target_arch = "wasm32")) {
        controls = controls.push(small(
            if b.picture.is_some() {
                "Change…"
            } else {
                "Choose a picture…"
            },
            Msg::Choose,
        ));
    }
    let head = setting_row(
        "Backdrop",
        if b.picture.is_some() {
            "Your picture, behind the Floor"
        } else {
            "Around the Floor: the theme's colours, or a picture of your own"
        },
        controls,
    );
    let parallax = setting_row(
        "Drift with the view",
        "The picture moves a little as you look around, as if far below the Floor",
        motion::switch(b.parallax).on_toggle(|on| Message::Backdrop(Msg::Parallax(on))),
    );
    expanding(head, b.picture.is_some(), vec![parallax])
}

fn camera_background_row(app: &App) -> Element<'_, Message> {
    use crate::camera_background::Msg;
    use crate::settings::CameraBackground;
    let kind = app.settings.camera_background;
    let mut controls = row![
        pick_list(CameraBackground::ALL, Some(kind), |k| {
            Message::CameraBackground(Msg::Set(k))
        })
        .text_size(theme::TEXT)
        .width(220)
        .style(theme::pick)
        .menu_style(theme::pick_menu)
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if kind == CameraBackground::Picture {
        controls = controls.push(
            button(text("Change…").size(theme::TEXT_SM).font(theme::MEDIUM))
                .padding([4, 10])
                .style(theme::outline)
                .on_press(Message::CameraBackground(Msg::Choose)),
        );
    }
    setting_row(
        "Camera background",
        "What is behind you on your camera, for others and for you: as it is, blurred, \
         or a picture of your own. Worked out on this computer; it takes more processor \
         while your camera is on.",
        controls,
    )
}

/// Where one sound comes from: a list, and the file's name (as a hint) when it is one.
fn sound_source(app: &App, sound: Sound) -> Element<'_, Message> {
    let chosen = app.settings.sound_choices.get(sound.id());
    let source = chosen.map_or(SoundSource::Kumospace, SoundSource::of);
    let list = pick_list(SoundSource::ALL, Some(source), move |src| {
        Message::ChooseSound(sound, src)
    })
    .text_size(theme::TEXT_SM)
    .padding([4, 8])
    .width(120);
    match chosen {
        Some(SoundChoice::File(path)) => tip(
            list,
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("A file"),
            iced::widget::tooltip::Position::Top,
        ),
        _ => list.into(),
    }
}

/// A setting that is on or off.
fn switch<'a>(title: &'a str, hint: &'a str, on: bool, key: SettingKey) -> Element<'a, Message> {
    setting_row(
        title,
        hint,
        motion::switch(on).on_toggle(move |_| Message::ToggleSetting(key)),
    )
}

/// Whether Settings offers `page` to you (inviting and the space's own settings take a role;
/// the browser has no Relay; Others Privacy waits for its secret).
fn offered(page: Page, app: &App, m: &Main) -> bool {
    let role = m.office.my_role();
    match page {
        Page::Invite => kumo_core::admin::can_invite(role),
        Page::Space => kumo_core::admin::is_admin(role),
        Page::Phones | Page::Agents => cfg!(not(target_arch = "wasm32")),
        Page::OthersPrivacy => app.settings.others_privacy_unlocked,
        _ => true,
    }
}

/// The page shown: while the Relay's tab is open, the Relay page picked (else Phones); otherwise
/// the one picked.
fn current(app: &App, m: &Main) -> Page {
    #[cfg(not(target_arch = "wasm32"))]
    if app.relay_pane.tab == crate::relay_pane::Tab::Relay {
        return if m.settings_page.relay() {
            m.settings_page
        } else {
            Page::Phones
        };
    }
    let _ = app;
    m.settings_page
}

/// The sidebar: the search, then the pages in their groups (after T3 Code's settings).
fn sidebar<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let query = m.settings_query.as_str();
    let searching = !query.trim().is_empty();
    let on = current(app, m);
    let search = container(
        row![
            icon(Icon::Search, 14.0, t().subtle),
            text_input("Search", query)
                .id(SETTINGS_SEARCH)
                .on_input(Message::SettingsQuery)
                .size(theme::TEXT)
                .padding([7, 0])
                .style(theme::bare_input),
            container(text("/").size(theme::TEXT_XS).color(t().subtle))
                .padding([1, 6])
                .style(|_| container::Style {
                    background: Some(theme::tint(0.06).into()),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .style(|_| container::Style {
        background: Some(theme::tint(0.03).into()),
        border: Border {
            color: t().input,
            width: 1.0,
            radius: theme::RADIUS.into(),
        },
        ..container::Style::default()
    });
    let mut list = column![search, Space::new().height(8)].spacing(2);
    let mut found = 0;
    for (heading_text, pages) in crate::settings_page::GROUPS {
        let pages: Vec<Page> = pages
            .iter()
            .copied()
            .filter(|p| offered(*p, app, m) && p.matches(query))
            .collect();
        if pages.is_empty() {
            continue;
        }
        if found > 0 {
            list = list.push(Space::new().height(10));
        }
        if !heading_text.is_empty() && !searching {
            list = list.push(
                container(selectable(heading_text, theme::TEXT_XS, t().subtle)).padding([2, 10]),
            );
        }
        for page in pages {
            found += 1;
            let selected = !searching && page == on;
            let color = if selected { t().foreground } else { t().muted };
            list = list.push(
                button(
                    row![
                        icon(page.icon(), 16.0, color),
                        text(page.title())
                            .size(theme::TEXT)
                            .color(color)
                            .font(if selected { theme::MEDIUM } else { theme::FONT }),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::row(selected))
                .on_press(Message::SettingsPage(page)),
            );
        }
    }
    if found == 0 {
        list = list.push(container(sel::muted("No settings match")).padding([6, 10]));
    }
    scrollable(container(list).padding([14, 12]))
        .width(Length::Fixed(SIDEBAR_WIDTH))
        .height(Length::Fill)
        .style(theme::scrollbar)
        .into()
}

/// Kumospace's cloud recordings (not the Relay's local ones).
fn kumospace_recordings(m: &Main) -> Element<'_, Message> {
    section(
        "Recordings",
        "What you and others recorded in this space's calls",
        vec![
            container(crate::ui::present::recordings_section(m))
                .padding([10, 12])
                .into(),
        ],
    )
}

/// The sections on a page.
fn page_sections<'a>(app: &'a App, m: &'a Main, page: Page) -> Vec<Element<'a, Message>> {
    use crate::ui::account;
    match page {
        Page::Profile => vec![
            account::profile_section(app, m),
            account::calendar_section(m),
        ],
        Page::Invite => vec![account::invite_section(m)],
        Page::Space => vec![account::space_section(app, m)],
        Page::Appearance => vec![appearance_section(app)],
        Page::Avatars => vec![avatar_section(app)],
        Page::Office => vec![office_section(app)],
        Page::Chat => vec![chat_section(app)],
        Page::Notifications => vec![notifications_section(app)],
        Page::Sounds => vec![sounds_section(app)],
        Page::Calls => vec![calls_section(app)],
        Page::OthersPrivacy => vec![others_privacy_section(app)],
        #[cfg(not(target_arch = "wasm32"))]
        Page::Recordings => {
            let mut out = vec![kumospace_recordings(m)];
            out.extend(crate::ui::relay_pane::recording_sections(app));
            out
        }
        #[cfg(target_arch = "wasm32")]
        Page::Recordings => vec![kumospace_recordings(m)],
        Page::Computer => vec![desktop_section(app)],
        #[cfg(not(target_arch = "wasm32"))]
        Page::Phones | Page::Agents => crate::ui::relay_pane::sections(app, page),
        #[cfg(target_arch = "wasm32")]
        Page::Phones | Page::Agents => vec![],
        Page::Account => vec![account_section(app, m)],
    }
}

fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let query = m.settings_query.as_str();
    let mut content = column![].spacing(24);
    if query.trim().is_empty() {
        for s in page_sections(app, m, current(app, m)) {
            content = content.push(s);
        }
    } else {
        // Every page the search finds, one after the other; the Relay's pages are read only
        // when opened, so they show as a way there.
        let mut any = false;
        for page in crate::settings_page::GROUPS
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .filter(|p| offered(*p, app, m) && p.matches(query))
        {
            any = true;
            if page.relay() {
                let (title, hint) = match page {
                    Page::Agents => (
                        page.title(),
                        "Agents using your chat, messages they send, another computer, watch rules",
                    ),
                    Page::Recordings => (
                        "Meeting recording",
                        "Recording and transcribing meetings on this computer, the transcripts",
                    ),
                    _ => (page.title(), "Pairing phones, storage, reporting a problem"),
                };
                if page == Page::Recordings {
                    content = content.push(kumospace_recordings(m));
                }
                content = content.push(section(
                    title,
                    "",
                    vec![setting_row(
                        title,
                        hint,
                        button(icon_label(Icon::ChevronRight, "Open", t().muted))
                            .padding([6, 10])
                            .style(theme::outline)
                            .on_press(Message::SettingsPage(page)),
                    )],
                ));
                continue;
            }
            for s in page_sections(app, m, page) {
                content = content.push(s);
            }
        }
        if !any {
            content = content.push(sel::muted(format!(
                "No settings match \u{201c}{}\u{201d}",
                query.trim()
            )));
        }
    }
    let content = content.push(Space::new().height(24));
    let mut main = column![
        scrollable(container(content).padding([20, 20]))
            .id(SETTINGS_SCROLL)
            .height(Length::Fill)
            .width(Length::Fill)
            .style(theme::scrollbar),
    ];
    if let Some(bar) = update_bar(app) {
        main = main.push(hline()).push(bar);
    }
    row![
        sidebar(app, m),
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(t().border.into()),
                ..container::Style::default()
            }),
        main.width(Length::Fill).height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

pub(crate) fn notifications_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    section(
        "Notifications",
        "Cards in Kumo that wait for you, even when they come in while it is in the background.",
        vec![
            notice_time_row(s.notice_seconds),
            switch(
                "System notifications",
                "Also in the system\u{2019}s notifications while Kumo is in the background",
                s.system_notifications,
                SettingKey::SystemNotifications,
            ),
            switch(
                "Direct messages",
                "DMs and group DMs",
                s.notify_messages,
                SettingKey::Messages,
            ),
            switch(
                "Mentions",
                "@you, @here and @channel in channels",
                s.notify_mentions,
                SettingKey::Mentions,
            ),
            switch(
                "Reactions",
                "Someone reacts to one of your messages",
                s.notify_reactions,
                SettingKey::Reactions,
            ),
            switch(
                "Nudges and knocks",
                "Someone nudges you or knocks on your door",
                s.notify_nudges,
                SettingKey::Nudges,
            ),
            switch(
                "People joining your floor",
                "\u{201c}Amy joined the Floor\u{201d} above the call dock",
                s.notify_floor_entries,
                SettingKey::FloorEntries,
            ),
        ],
    )
}

fn notice_time_row<'a>(current: u32) -> Element<'a, Message> {
    setting_row(
        "Keep notifications",
        "How long message cards and notices from others or Kumo stay on screen. Nudges stay until \
         you close them; confirmations and \u{201c}joined the Floor\u{201d} notes leave on their own.",
        segments(
            &crate::settings::NOTICE_SECONDS,
            current,
            |n| match n {
                0 => "Until closed".into(),
                n if n % 60 == 0 => format!("{} min", n / 60),
                n => format!("{n} s"),
            },
            Message::NoticeSeconds,
        ),
    )
}

/// A row of numbers to pick one from.
fn segments<'a>(
    values: &[u32],
    current: u32,
    label: fn(u32) -> String,
    on_press: fn(u32) -> Message,
) -> Element<'a, Message> {
    container(
        row(values.iter().map(|&n| {
            button(text(label(n)).size(theme::TEXT_SM).font(theme::MEDIUM))
                .padding([5, 10])
                .style(theme::segment(n == current))
                .on_press(on_press(n))
                .into()
        }))
        .spacing(2),
    )
    .padding(2)
    .style(theme::track)
    .into()
}

fn chat_section(app: &App) -> Element<'_, Message> {
    let editing = app.quick_reaction_edit.as_ref();
    let slots = row(app
        .settings
        .quick_reactions()
        .into_iter()
        .enumerate()
        .map(|(i, e)| {
            let on = editing.is_some_and(|ed| ed.slot == i);
            tip(
                button(
                    container(text(e).size(18).font(theme::EMOJI))
                        .center_x(26)
                        .center_y(26),
                )
                .padding(2)
                .style(if on { theme::outline } else { theme::ghost })
                .on_press(Message::EditQuickReaction(Some(i))),
                "Change",
                tooltip::Position::Top,
            )
        }))
    .spacing(4)
    .align_y(Alignment::Center);
    let control = row![
        slots,
        small_icon(Icon::RotateCcw, Message::ResetQuickReactions, "Reset"),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let head = setting_row(
        "Quick reactions",
        "Offered when the pointer is over a message; click one to change it",
        control,
    );
    // Not in a `reveal`: one opening ignores focus, and the search must get it.
    let picker = editing.map(|ed| {
        let slot = ed.slot;
        container(crate::ui::chat::any_emoji_picker(
            &app.settings.recent_reactions,
            &ed.query,
            ed.group,
            "Search emoji",
            Some(QUICK_REACTION_SEARCH),
            None,
            move |e| Message::SetQuickReaction(slot, e),
            Message::QuickReactionQuery,
            Message::QuickReactionGroup,
            Message::EditQuickReaction(None),
        ))
        .align_right(Length::Fill)
        .padding([8, 16])
        .into()
    });
    let s = &app.settings;
    let text_size = setting_row(
        "Text size",
        "Messages in every chat, Nearby and Public included, the message box and the emoji in them",
        segments(
            &crate::settings::CHAT_TEXT_SIZES,
            s.chat_text_size,
            |n| format!("{n}"),
            Message::ChatTextSize,
        ),
    );
    let emoji_size = setting_row(
        "Emoji picker size",
        "The emoji in the emoji and reaction pickers, the map\u{2019}s React menu included",
        segments(
            &crate::settings::EMOJI_PICKER_SIZES,
            s.emoji_picker_size,
            |n| format!("{n}"),
            Message::EmojiPickerSize,
        ),
    );
    section(
        "Chat",
        "",
        [text_size, emoji_size, head]
            .into_iter()
            .chain(picker)
            .collect(),
    )
}

fn office_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    section(
        "Office",
        "How the floor map looks and works.",
        vec![
            switch(
                "Names on the map",
                "Show everyone's name under their avatar",
                s.show_names,
                SettingKey::Names,
            ),
            switch(
                "Room names on the map",
                "Off by default, as in the Kumospace app: they can cover the name plates",
                s.show_rooms,
                SettingKey::RoomNames,
            ),
            switch(
                "Double-click to walk",
                "Off: one click walks",
                s.double_click_to_walk,
                SettingKey::DoubleClickWalk,
            ),
            switch(
                "Map",
                "The whole Floor with everyone on it, in a window (M)",
                s.show_minimap,
                SettingKey::MiniMap,
            ),
            backdrop_row(app),
            switch(
                "Where you are",
                "Floor, room and how many are online, in the map's top left corner",
                s.show_place,
                SettingKey::PlaceCard,
            ),
            switch(
                "Keyboard shortcuts",
                "Single keys on the map: O Door, H Home, M map… (? lists them)",
                s.keyboard_shortcuts,
                SettingKey::Shortcuts,
            ),
            people_key_row(app),
        ],
    )
}

fn people_key_row(app: &App) -> Element<'_, Message> {
    let waiting = app.rebinding_people;
    let key = app.settings.people_key;
    let label = if waiting {
        "Press a letter (Esc cancels)".to_string()
    } else {
        key.to_ascii_uppercase().to_string()
    };
    let mut control = row![
        button(text(label).size(theme::TEXT_SM).font(theme::MEDIUM))
            .padding([4, 12])
            .style(if waiting {
                theme::primary
            } else {
                theme::outline
            })
            .on_press(Message::RebindPeople(!waiting)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let default = crate::settings::Settings::default().people_key;
    if key != default {
        control = control.push(small_icon(
            Icon::RotateCcw,
            Message::SetPeopleKey(default),
            "Back to the default",
        ));
    }
    let mut hint = "Shows or hides everyone's cameras while a shared screen fills the window, \
                    in place of that letter's own shortcut. Click, then press a letter."
        .to_string();
    if !app.settings.keyboard_shortcuts {
        hint.push_str(" Works while Keyboard shortcuts are on.");
    }
    setting_row("People beside a shared screen", hint, control)
}

pub(crate) fn calls_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let join = switch(
        "Join calls on the Floor",
        if crate::calls::AVAILABLE {
            "Hear the people in earshot and talk with the mic, like the Kumospace app. \
             Colleagues see you in the call while this is on."
        } else if crate::calls::JOINS {
            "See who has the microphone off, as the Kumospace app shows it. Your microphone \
             and camera stay off. Colleagues see you in the call while this is on."
        } else {
            "This build of Kumo cannot join calls."
        },
        s.join_calls,
        SettingKey::Calls,
    );
    let broadcasts = switch(
        "Watch Broadcasts",
        "See and hear someone's camera or screen Broadcast, as in the Kumospace \
         app. Nobody sees who watches.",
        s.watch_broadcasts,
        SettingKey::Broadcasts,
    );
    let (mics, speakers) = &app.audio_devices;
    let mut devices = vec![
        switch(
            "Mirror videos",
            "Cameras show as in a mirror, as in the Kumospace app. Others see your \
             camera as it is.",
            s.mirror_videos,
            SettingKey::MirrorVideos,
        ),
        setting_row(
            "Your own camera",
            "How sharp you see yourself in Faces and other large views. Higher takes more \
             processor and memory while your camera is on. What others see does not change.",
            pick_list(
                crate::settings::OwnCamera::ALL,
                Some(s.own_camera),
                Message::OwnCamera,
            )
            .text_size(theme::TEXT)
            .width(220)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ),
        camera_background_row(app),
        switch(
            "Open screens shared nearby",
            "When someone in your earshot starts sharing their screen, Gallery opens with \
             their screen over all of Kumo's window and everyone beside it. With Gallery \
             already open, their screen opens there even when this is off.",
            s.open_nearby_screens,
            SettingKey::OpenNearbyScreens,
        ),
        switch(
            "Closing your screen's window stops sharing",
            "When you share your screen, Kumo shows it to you in a window. Closing \
             that window stops the share; off, the share goes on without it.",
            s.stop_share_with_view,
            SettingKey::StopShareWithView,
        ),
        switch(
            "Sharpen shared screens",
            "A shared screen arrives softened by its video codec. Sharpening brings back \
             the edges of its text and lines.",
            s.sharpen_screens,
            SettingKey::SharpenScreens,
        ),
    ];
    if !app.cameras.is_empty() {
        devices.push(setting_row(
            "Camera",
            "",
            pick_list(
                app.cameras.as_slice(),
                s.camera_device.clone(),
                Message::CameraDevice,
            )
            .placeholder("First camera")
            .text_size(theme::TEXT)
            .width(220)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ));
    }
    if !mics.is_empty() {
        devices.push(setting_row(
            "Microphone",
            "",
            pick_list(mics.as_slice(), s.mic_device.clone(), Message::MicDevice)
                .placeholder("System default")
                .text_size(theme::TEXT)
                .width(220)
                .style(theme::pick)
                .menu_style(theme::pick_menu),
        ));
    }
    if !speakers.is_empty() {
        devices.push(setting_row(
            "Speakers",
            "",
            pick_list(
                speakers.as_slice(),
                s.speaker_device.clone(),
                Message::SpeakerDevice,
            )
            .placeholder("System default")
            .text_size(theme::TEXT)
            .width(220)
            .style(theme::pick)
            .menu_style(theme::pick_menu),
        ));
    }
    section(
        "Calls",
        if crate::calls::AVAILABLE {
            "Kumo's own Daily client: no browser engine."
        } else if crate::calls::JOINS {
            "Kumo joins the call without sound or video."
        } else {
            "This build of Kumo has no calls."
        },
        if crate::calls::AVAILABLE {
            vec![join, expanding(broadcasts, s.join_calls, devices)]
        } else {
            vec![join]
        },
    )
}

fn others_privacy_section(app: &App) -> Element<'_, Message> {
    let p = &app.settings.others_privacy;
    section(
        "Others Privacy",
        "Whose cameras, shared screens and Broadcasts you see; by default as in the Kumospace app.",
        vec![
            switch(
                "Hide others while you are Away",
                "While your status is Away, nobody's camera or shared screen shows.",
                p.hide_when_away,
                SettingKey::PrivacyAway,
            ),
            switch(
                "Hide others while you are Focusing",
                "While your status is Focusing, nobody's camera or shared screen shows.",
                p.hide_when_focusing,
                SettingKey::PrivacyFocusing,
            ),
            switch(
                "Hide people behind closed doors",
                "The cameras and shared screens of people in a room with its door closed \
                 show only to the people in that room.",
                p.hide_behind_closed_doors,
                SettingKey::PrivacyDoors,
            ),
            switch(
                "Hide people outside your closed room",
                "While you are in a room with its door closed, the cameras and shared screens \
                 of people outside it do not show.",
                p.hide_outside_closed_room,
                SettingKey::PrivacyOutside,
            ),
            switch(
                "Hide Broadcasts while you are Away",
                "While your status is Away, Broadcasts are neither shown nor heard.",
                p.hide_broadcasts_when_away,
                SettingKey::PrivacyBroadcastsAway,
            ),
            switch(
                "Hide Broadcasts while you are Focusing",
                "While your status is Focusing, Broadcasts are neither shown nor heard.",
                p.hide_broadcasts_when_focusing,
                SettingKey::PrivacyBroadcastsFocusing,
            ),
        ],
    )
}

fn account_section<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let account = app.backend.session();
    let who = account.as_ref().map_or("—".to_string(), |a| {
        a.email.clone().unwrap_or(a.uid.clone())
    });
    column![
        section(
            "Account",
            "",
            vec![
                setting_row(
                    "Signed in",
                    who,
                    button(icon_label(Icon::LogOut, "Sign out", t().muted))
                        .padding([6, 10])
                        .style(theme::outline)
                        .on_press(Message::SignOut),
                ),
                setting_row(
                    "Setup guide",
                    "Calls, notifications, your phone, meetings, AI agents and this computer, step by step",
                    button(icon_label(Icon::ChevronRight, "Open", t().muted))
                        .padding([6, 10])
                        .style(theme::outline)
                        .on_press(Message::OpenGuide),
                ),
                setting_row(
                    "Space",
                    format!("{} · kumospace.com/{}", m.space.display_name, m.space.name),
                    button(icon_label(Icon::Repeat, "Switch", t().muted))
                        .padding([6, 10])
                        .style(theme::outline)
                        .on_press(Message::SwitchSpace),
                ),
            ],
        ),
        column![
            sel::subtle(format!(
                "{} {} · native Kumospace client · Rust and iced",
                crate::APP_NAME,
                env!("CARGO_PKG_VERSION")
            )),
            sel::subtle(format!("Data in {}", app.backend.data_dir.display())),
        ]
        .spacing(2),
    ]
    .spacing(24)
    .into()
}
