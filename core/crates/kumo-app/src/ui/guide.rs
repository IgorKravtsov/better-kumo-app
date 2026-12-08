//! The setup guide (`onboarding`), drawn in the settings dialog: its steps down the left as
//! Settings' pages are, the step, and Back / Skip / Continue under it. Each step shows the
//! same settings Settings has, so what is set here is set there.

use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};

use crate::app::{App, Main, Message};
use crate::icons::{Icon, icon};
use crate::onboarding::{Guide, Step};
use crate::theme::{self, t};
use crate::ui::settings::{SETTINGS_SCROLL, section, setting_row};
use crate::ui::widgets::{heading, hline, label, muted, subtle};

const SIDEBAR_WIDTH: f32 = 220.0;
const DOCS: &str = "https://github.com/IgorKravtsov/better-kumo-app/blob/main/docs";

/// Whether a step's thing is already set up (a check in the sidebar and on Done).
fn done(app: &App, step: Step) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if step.uses_relay() {
        return crate::ui::relay_pane::guide_done(app, step);
    }
    let _ = (app, step);
    false
}

fn sidebar<'a>(app: &'a App, guide: Guide, steps: &[Step]) -> Element<'a, Message> {
    let mut list = column![].spacing(2);
    for &step in steps {
        let selected = step == guide.step;
        let color = if selected { t().foreground } else { t().muted };
        let mut line = row![
            icon(
                if done(app, step) {
                    Icon::Check
                } else {
                    step.icon()
                },
                16.0,
                color
            ),
            text(step.title())
                .size(theme::TEXT)
                .color(color)
                .font(if selected { theme::MEDIUM } else { theme::FONT }),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if step.optional() {
            line = line
                .push(Space::new().width(Length::Fill))
                .push(text("optional").size(theme::TEXT_XS).color(t().subtle));
        }
        list = list.push(
            button(line)
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::row(selected))
                .on_press(Message::GuideStep(step)),
        );
    }
    let foot = container(subtle(
        "Open this guide again in Settings → Account. Everything here is also in Settings.",
    ))
    .padding([0, 10]);
    column![
        scrollable(container(list).padding([14, 12])).height(Length::Fill),
        foot,
        Space::new().height(14),
    ]
    .width(Length::Fixed(SIDEBAR_WIDTH))
    .height(Length::Fill)
    .into()
}

/// The step's eyebrow, title and lead.
fn top<'a>(eyebrow: String, title: &'a str, lead: &'a str) -> Element<'a, Message> {
    column![
        text(eyebrow)
            .size(theme::TEXT_XS)
            .color(t().primary)
            .font(theme::MEDIUM),
        heading(title, 22.0),
        muted(lead),
    ]
    .spacing(6)
    .into()
}

/// One line of a list in a card: an icon, a title and a line under it.
fn item<'a>(glyph: Icon, title: &'a str, sub: &'a str) -> Element<'a, Message> {
    container(
        row![
            icon(glyph, 18.0, t().primary),
            column![label(title).font(theme::MEDIUM), muted(sub)].spacing(2),
        ]
        .spacing(14)
        .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .width(Length::Fill)
    .into()
}

fn card<'a>(items: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut list = column![];
    let n = items.len();
    for (i, it) in items.into_iter().enumerate() {
        list = list.push(it);
        if i + 1 < n {
            list = list.push(hline());
        }
    }
    container(list)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

fn link_button<'a>(title: &'a str, url: String) -> Element<'a, Message> {
    button(text(title).size(theme::TEXT).font(theme::MEDIUM))
        .padding([6, 12])
        .style(theme::outline)
        .on_press(Message::OpenUrl(url))
        .into()
}

fn content<'a>(
    app: &'a App,
    m: &'a Main,
    guide: Guide,
    steps: &[Step],
) -> Vec<Element<'a, Message>> {
    let eyebrow = match guide.counter(steps) {
        Some((n, of)) if guide.step.optional() => format!("Step {n} of {of} · Optional"),
        Some((n, of)) => format!("Step {n} of {of}"),
        None if guide.step == Step::Done => "All set".into(),
        None => "Welcome".into(),
    };
    match guide.step {
        Step::Welcome => {
            let mut items = vec![
                item(
                    Icon::Map,
                    "Your office",
                    "Walk around the Floor: click where to go, or use the arrow keys and WASD.",
                ),
                item(
                    Icon::MessageCircle,
                    "Chat",
                    "Channels, direct messages and threads, next to the map (C).",
                ),
            ];
            if steps.contains(&Step::Calls) {
                items.push(item(
                    Icon::Headphones,
                    "Calls",
                    "Talk with whoever is in earshot, share your screen, watch Broadcasts.",
                ));
            }
            if steps.contains(&Step::Phone) {
                items.push(item(
                    Icon::Smartphone,
                    "Your phone and AI agents",
                    "Better Kumo is built in: follow the office from your phone, record meetings, \
                     let agents read your chat.",
                ));
            }
            vec![
                top(
                    eyebrow,
                    "Welcome to Kumo",
                    "A fast, native Kumospace client. A few steps set it up on this computer; \
                     each one can be skipped and changed later in Settings.",
                ),
                card(items),
                muted(format!("You're in {}.", m.space.display_name)).into(),
            ]
        }
        Step::Calls => vec![
            top(
                eyebrow,
                "Calls on the Floor",
                "As in the Kumospace app you are in the Floor's call: people in earshot hear you \
                 while your microphone is on. Mic and camera start off; 1 and 2 turn them on.",
            ),
            crate::ui::settings::calls_section(app),
        ],
        Step::Notifications => vec![
            top(
                eyebrow,
                "Notifications",
                "What Kumo tells you about while it is in the background.",
            ),
            crate::ui::settings::notifications_section(app),
        ],
        Step::Phone => {
            let mut out = vec![
                top(
                    eyebrow,
                    "Add your phone",
                    "Follow your office, chat and take calls from your phone with Better Kumo. \
                     Skip this if you only use Kumo on this computer.",
                ),
                section(
                    "Install Better Kumo",
                    "",
                    vec![
                        setting_row(
                            "iPhone",
                            "Not in the App Store: built on a Mac with Xcode, or installed with SideStore",
                            link_button("Open the guide ↗", format!("{DOCS}/install-iphone.md")),
                        ),
                        setting_row(
                            "Android",
                            "The APK from the latest release on GitHub",
                            link_button("Open the guide ↗", format!("{DOCS}/install-android.md")),
                        ),
                    ],
                ),
            ];
            out.extend(relay(app, Step::Phone));
            out
        }
        Step::Meetings => {
            let mut out = vec![top(
                eyebrow,
                "Record and transcribe meetings",
                "Kumo records the conversation you're in, one track per person, and transcribes \
                 it with Whisper on this computer. Nothing is uploaded. Record people only with \
                 their consent.",
            )];
            out.extend(relay(app, Step::Meetings));
            out
        }
        Step::Agents => {
            let mut out = vec![top(
                eyebrow,
                "Let AI agents use your chat",
                "Claude Code, Codex and other agents can read your Kumospace chat and write as you \
                 through kumo-mcp. Off until you turn it on.",
            )];
            out.extend(relay(app, Step::Agents));
            out
        }
        Step::Computer => vec![
            top(
                eyebrow,
                "This computer",
                "Start at login, the menu bar, Away when idle and updates.",
            ),
            crate::ui::settings::desktop_section(app),
        ],
        Step::Done => {
            let mut rows: Vec<Element<'a, Message>> = steps
                .iter()
                .copied()
                .filter(|s| s.optional())
                .map(|s| {
                    let set = done(app, s);
                    setting_row(
                        s.title(),
                        match s {
                            Step::Agents => "Settings → AI agents (MCP)",
                            Step::Meetings => "Settings → Recordings",
                            _ => "Settings → Phones",
                        },
                        text(if set { "✓ Set up" } else { "Skipped" })
                            .size(theme::TEXT_SM)
                            .color(if set { t().primary } else { t().muted }),
                    )
                })
                .collect();
            rows.push(setting_row(
                "Keyboard shortcuts",
                "? lists them: H home, O your door, M the map, F find people, 3 4 5 your status",
                Space::new().width(0),
            ));
            rows.push(setting_row(
                "Settings",
                if cfg!(target_os = "macos") {
                    "⌘, opens them; so does the gear next to your status in the chat column"
                } else {
                    "Ctrl+, opens them; so does the gear next to your status in the chat column"
                },
                Space::new().width(0),
            ));
            vec![
                top(eyebrow, "Kumo is ready", "Have a good day in the office."),
                card(rows),
            ]
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn relay(app: &App, step: Step) -> Vec<Element<'_, Message>> {
    crate::ui::relay_pane::guide_sections(app, step)
}

#[cfg(target_arch = "wasm32")]
fn relay(_: &App, _: Step) -> Vec<Element<'_, Message>> {
    Vec::new()
}

/// Back, Skip (on an optional step not yet set up) and Continue (Finish on the last step).
fn footer<'a>(app: &'a App, guide: Guide, steps: &[Step]) -> Element<'a, Message> {
    let mut bar = row![].spacing(8).align_y(Alignment::Center);
    if let Some(back) = guide.back(steps) {
        bar = bar.push(
            button(text("Back").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::ghost)
                .on_press(Message::GuideStep(back)),
        );
    }
    bar = bar.push(Space::new().width(Length::Fill));
    let next = guide.next(steps);
    if let Some(next) = next
        && guide.step.optional()
        && !done(app, guide.step)
    {
        bar = bar.push(
            button(text("Skip").size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::outline)
                .on_press(Message::GuideStep(next)),
        );
    } else {
        let (title, msg) = match (guide.step, next) {
            (Step::Welcome, Some(next)) => ("Get started", Message::GuideStep(next)),
            (_, Some(next)) => ("Continue", Message::GuideStep(next)),
            (_, None) => ("Start using Kumo", Message::FinishGuide),
        };
        bar = bar.push(
            button(text(title).size(theme::TEXT).font(theme::MEDIUM))
                .padding([7, 14])
                .style(theme::primary)
                .on_press(msg),
        );
    }
    container(bar).padding([12, 20]).into()
}

/// The dialog's body while the guide shows, in place of Settings' sidebar and page.
pub fn view<'a>(app: &'a App, m: &'a Main, guide: Guide) -> Element<'a, Message> {
    let steps = crate::onboarding::all();
    let mut page = column![].spacing(20).max_width(640);
    for part in content(app, m, guide, &steps) {
        page = page.push(part);
    }
    let page = page.push(Space::new().height(12));
    row![
        sidebar(app, guide, &steps),
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(t().border.into()),
                ..container::Style::default()
            }),
        column![
            scrollable(container(page).padding([24, 28]).center_x(Length::Fill))
                .id(SETTINGS_SCROLL)
                .height(Length::Fill)
                .width(Length::Fill)
                .style(theme::scrollbar),
            hline(),
            footer(app, guide, &steps),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}
