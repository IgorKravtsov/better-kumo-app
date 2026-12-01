//! A conversation, laid out like a T3 Code thread: a centred 736 px column, messages without
//! bubbles, a floating composer card with a round send button, and a thread panel that slides
//! in from the right.

use iced::widget::text::Span;
use iced::widget::{
    Id, Space, button, column, container, image, mouse_area, rich_text, row, scrollable, text,
    text_input,
};
use iced::{Alignment, Color, Element, Font, Length, font};
use kumo_core::chat::markdown::{self, Inline};
use kumo_core::chat::{ChannelCategory, ChannelRow, MessageRow, MessageState};

use crate::anim;
use crate::app::{App, Main, Message, Thread};
use crate::icons::{Icon, icon};
use crate::images::{Images, Shape};
use crate::theme;
use crate::ui::topbar;
use crate::ui::widgets::{
    avatar, clock, day, hline, icon_button, label, muted, same_day, subtle, title, vline,
};

pub const MESSAGES: Id = Id::new("messages");
pub const PHOTO: Shape = Shape::Fit { w: 480, h: 360 };
const QUICK_REACTIONS: [&str; 4] = ["👍", "❤️", "😂", "🎉"];
/// Messages from the same person within this many ms share one header.
const GROUP_MS: i64 = 5 * 60 * 1000;
const BODY: f32 = 14.0;

/// The picture a file message shows inline, if it is an image.
pub fn image_url(m: &MessageRow) -> Option<String> {
    (!m.file_url.is_empty() && m.file_type.starts_with("image/")).then(|| m.file_url.clone())
}

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let Some(url) = &m.open else {
        return column![
            topbar(None, "Chat", "", vec![]),
            empty(
                Icon::MessageSquareText,
                "No conversation open",
                "Pick a channel or a person in the sidebar."
            ),
        ]
        .into();
    };
    let channel = m.channels.iter().find(|c| &c.url == url);
    let mut body = row![conversation(app, m, channel)].height(Length::Fill);
    let t = anim::progress(&m.thread_panel, std::time::Instant::now());
    if let Some(thread) = &m.thread
        && t > 0.001
    {
        body = body.push(
            container(row![vline(), thread_panel(app, m, thread)])
                .width(theme::THREAD_WIDTH * t)
                .height(Length::Fill)
                .clip(true),
        );
    }
    let lead: Element<_> = match channel.map(ChannelRow::category) {
        Some(ChannelCategory::Channel) | None => icon(Icon::Hash, 16.0, theme::SUBTLE).into(),
        Some(_) => {
            let other = channel.and_then(|c| c.members.iter().find(|x| x.user_id != m.self_id));
            avatar(
                &app.images,
                other.map_or("", |o| o.profile_url.as_str()),
                channel.map_or("", |c| c.title.as_str()),
                22.0,
            )
        }
    };
    let subtitle = channel.map_or(String::new(), |c| {
        if c.member_count == 1 {
            "1 member".into()
        } else {
            format!("{} members", c.member_count)
        }
    });
    column![
        topbar(
            Some(lead),
            channel.map_or("", |c| c.title.as_str()),
            subtitle,
            vec![]
        ),
        body
    ]
    .into()
}

pub fn empty<'a>(glyph: Icon, heading: &'a str, hint: &'a str) -> Element<'a, Message> {
    container(
        column![
            container(icon(glyph, 20.0, theme::MUTED))
                .center_x(44)
                .center_y(44)
                .style(theme::card),
            Space::new().height(6),
            title(heading),
            muted(hint),
        ]
        .spacing(6)
        .align_x(Alignment::Center),
    )
    .center(Length::Fill)
    .into()
}

fn conversation<'a>(
    app: &'a App,
    m: &'a Main,
    channel: Option<&'a ChannelRow>,
) -> Element<'a, Message> {
    let mut list = column![].spacing(0).max_width(theme::CHAT_MAX_WIDTH);
    list = list.push(
        container(
            button(
                text(if m.loading_older {
                    "Loading…"
                } else {
                    "Load earlier messages"
                })
                .size(theme::TEXT_SM),
            )
            .padding([4, 10])
            .style(theme::ghost)
            .on_press(Message::LoadOlder),
        )
        .center_x(Length::Fill)
        .padding([16, 0]),
    );
    let mut prev: Option<&MessageRow> = None;
    for msg in &m.messages {
        if prev.is_none_or(|p| !same_day(p.created_at, msg.created_at)) {
            list = list.push(day_separator(msg.created_at));
        }
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id
                && msg.created_at - p.created_at < GROUP_MS
                && same_day(p.created_at, msg.created_at)
        });
        list = list.push(message(app, m, msg, grouped, true));
        prev = Some(msg);
    }
    list = list.push(Space::new().height(12));

    let url = m.open.as_deref().unwrap_or_default();
    let typing = m
        .typing
        .get(url)
        .filter(|n| !n.is_empty())
        .map(|names| format!("{} typing…", names.join(", ")))
        .unwrap_or_default();
    let title = channel.map_or("", |c| c.title.as_str());
    let composer: Element<_> = if channel.is_some_and(|c| c.frozen) {
        container(muted("This chat is closed."))
            .center_x(Length::Fill)
            .padding(16)
            .into()
    } else {
        composer_card(m, title, typing)
    };

    column![
        scrollable(container(list).center_x(Length::Fill).padding([0, 24]))
            .id(MESSAGES)
            .anchor_bottom()
            .height(Length::Fill)
            .style(theme::scrollbar),
        composer,
    ]
    .width(Length::Fill)
    .into()
}

fn composer_card<'a>(m: &'a Main, title: &'a str, typing: String) -> Element<'a, Message> {
    let can_send = !m.draft.trim().is_empty();
    let mut top = row![].spacing(8).align_y(Alignment::Center);
    if m.editing.is_some() {
        top = top.push(
            row![
                icon(Icon::Pencil, 12.0, theme::MENTION),
                text("Editing").size(theme::TEXT_XS).color(theme::MENTION),
                button(subtle("Cancel"))
                    .padding([1, 6])
                    .style(theme::ghost)
                    .on_press(Message::CancelEdit),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    let card = container(
        column![
            top,
            text_input(&format!("Message {title}"), &m.draft)
                .id("composer")
                .on_input(Message::Draft)
                .on_submit(Message::Send)
                .size(BODY)
                .padding([6, 2])
                .style(theme::bare_input),
            row![
                subtle(if typing.is_empty() {
                    "Enter to send".to_string()
                } else {
                    typing
                })
                .width(Length::Fill),
                button(
                    container(icon(
                        Icon::SendHorizontal,
                        15.0,
                        if can_send {
                            Color::WHITE
                        } else {
                            theme::SUBTLE
                        }
                    ))
                    .center_x(30)
                    .center_y(30)
                )
                .padding(0)
                .style(theme::send)
                .on_press_maybe(can_send.then_some(Message::Send)),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(4),
    )
    .padding([10, 12])
    .max_width(theme::CHAT_MAX_WIDTH)
    .style(theme::composer);
    container(card)
        .center_x(Length::Fill)
        .padding([0, 24])
        .padding(iced::Padding {
            top: 4.0,
            bottom: 16.0,
            left: 24.0,
            right: 24.0,
        })
        .into()
}

fn day_separator<'a>(ms: i64) -> Element<'a, Message> {
    row![
        hline(),
        container(subtle(day(ms)).font(theme::MEDIUM)).padding([0, 10]),
        hline(),
    ]
    .align_y(Alignment::Center)
    .padding([14, 0])
    .into()
}

fn thread_panel<'a>(app: &'a App, m: &'a Main, t: &'a Thread) -> Element<'a, Message> {
    let parent = m.messages.iter().find(|r| r.id == t.parent_id);
    let mut list = column![].spacing(0).padding([8, 4]);
    if let Some(p) = parent {
        list = list.push(message(app, m, p, false, false));
        let n = t.messages.len();
        list = list.push(
            row![
                subtle(if n == 1 {
                    "1 reply".to_string()
                } else {
                    format!("{n} replies")
                }),
                hline()
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .padding([8, 12]),
        );
    }
    let mut prev: Option<&MessageRow> = None;
    for msg in &t.messages {
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id && msg.created_at - p.created_at < GROUP_MS
        });
        list = list.push(message(app, m, msg, grouped, false));
        prev = Some(msg);
    }
    container(
        column![
            container(
                row![
                    title("Thread").width(Length::Fill),
                    icon_button(Icon::X, Some(Message::CloseThread), "Close"),
                ]
                .align_y(Alignment::Center)
            )
            .height(theme::TOPBAR_HEIGHT)
            .padding([0, 12])
            .align_y(iced::alignment::Vertical::Center),
            hline(),
            scrollable(list)
                .anchor_bottom()
                .height(Length::Fill)
                .style(theme::scrollbar),
            container(
                container(
                    text_input("Reply…", &t.draft)
                        .on_input(Message::ThreadDraft)
                        .on_submit(Message::SendThread)
                        .size(BODY)
                        .padding([10, 12])
                        .style(theme::bare_input)
                )
                .style(theme::composer)
            )
            .padding(12),
        ]
        .width(theme::THREAD_WIDTH - 1.0),
    )
    .height(Length::Fill)
    .into()
}

fn spans<'a>(app: &App, text: &str) -> Vec<Span<'a, String>> {
    let parsed = markdown::parse(text);
    let engine = app.backend.chat();
    parsed
        .inlines
        .into_iter()
        .map(|inline| match inline {
            Inline::Text { text, style } => styled(Span::new(text), style),
            Inline::Link { text, url, style } => styled(Span::new(text), style)
                .color(theme::PRIMARY_HOVER)
                .underline(true)
                .link(url),
            Inline::Mention { user_id, kind } => {
                let name = match kind.as_str() {
                    "user" => engine
                        .as_ref()
                        .and_then(|e| e.user_name(&user_id))
                        .unwrap_or(user_id),
                    other => other.to_string(),
                };
                Span::new(format!("@{name}"))
                    .color(theme::PRIMARY_HOVER)
                    .background(theme::alpha(theme::PRIMARY, 0.14))
                    .padding([0, 2])
                    .font(theme::MEDIUM)
            }
        })
        .collect()
}

fn styled<'a>(span: Span<'a, String>, style: markdown::Style) -> Span<'a, String> {
    let mut f = theme::FONT;
    if style.bold {
        f.weight = font::Weight::Semibold;
    }
    if style.italic {
        f.style = font::Style::Italic;
    }
    if style.code {
        f = Font::MONOSPACE;
    }
    let mut span = span.font(f).strikethrough(style.strike);
    if style.code {
        span = span
            .background(theme::white(0.07))
            .padding([0, 4])
            .size(13.0);
    }
    if style.highlight {
        span = span.color(theme::MENTION);
    }
    span
}

fn photo<'a>(images: &'a Images, url: &str) -> Option<Element<'a, Message>> {
    let img = images.get(url, PHOTO)?;
    let (w, h) = img.size();
    // Tall pictures are limited by height, wide ones by width.
    let w = (w as f32)
        .min(360.0)
        .min(w as f32 * 280.0 / h.max(1) as f32);
    Some(
        container(image(img.handle.clone()).width(w))
            .padding([4, 0])
            .into(),
    )
}

fn message<'a>(
    app: &'a App,
    m: &'a Main,
    msg: &'a MessageRow,
    grouped: bool,
    in_channel: bool,
) -> Element<'a, Message> {
    let mine = msg.sender_id == m.self_id;
    let mut body = column![].spacing(4).width(Length::Fill);
    if !grouped {
        let mut head = row![
            text(&msg.sender_name)
                .size(theme::TEXT)
                .font(theme::SEMIBOLD),
            subtle(clock(msg.created_at)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        match msg.state {
            MessageState::Pending => head = head.push(subtle("Sending…")),
            MessageState::Failed => {
                head = head.push(
                    text("Not sent")
                        .size(theme::TEXT_XS)
                        .color(theme::DESTRUCTIVE),
                )
            }
            MessageState::Sent => {}
        }
        body = body.push(head);
    }
    if !msg.text.trim().is_empty() {
        let color = if msg.state == MessageState::Sent {
            theme::FOREGROUND
        } else {
            theme::MUTED
        };
        body = body.push(
            rich_text(spans(app, &msg.text))
                .size(BODY)
                .line_height(1.5)
                .color(color)
                .on_link_click(Message::OpenUrl),
        );
    }
    let engine = app.backend.chat();
    if let Some(url) = image_url(msg) {
        let url = engine
            .as_ref()
            .map_or(url.clone(), |e| e.authorized_file_url(&url));
        if let Some(p) = photo(&app.images, &url) {
            body = body.push(p);
        }
    } else if !msg.file_url.is_empty() {
        let url = engine.as_ref().map_or(msg.file_url.clone(), |e| {
            e.authorized_file_url(&msg.file_url)
        });
        body = body.push(
            button(label(format!("📎  {}", msg.file_name)))
                .padding([6, 10])
                .style(theme::outline)
                .on_press(Message::OpenUrl(url)),
        );
    }
    for url in markdown::parse(&msg.text).images {
        if let Some(p) = photo(&app.images, &url) {
            body = body.push(p);
        }
    }
    let reactions: Vec<_> = msg
        .reactions
        .iter()
        .filter(|r| !r.user_ids.is_empty())
        .collect();
    if !reactions.is_empty() {
        let chips = row(reactions.into_iter().map(|r| {
            let me = r.user_ids.iter().any(|u| u == &m.self_id);
            button(
                row![
                    text(&r.key).size(13),
                    text(r.user_ids.len().to_string())
                        .size(theme::TEXT_XS)
                        .font(theme::MEDIUM)
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([2, 8])
            .style(theme::reaction(me))
            .on_press(Message::React(msg.id, r.key.clone()))
            .into()
        }))
        .spacing(4);
        body = body.push(chips);
    }
    if in_channel && msg.reply_count > 0 {
        let label = if msg.reply_count == 1 {
            "1 reply".to_string()
        } else {
            format!("{} replies", msg.reply_count)
        };
        body = body.push(
            button(
                row![
                    icon(Icon::Reply, 13.0, theme::PRIMARY_HOVER),
                    text(label).size(theme::TEXT_SM).font(theme::MEDIUM)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([2, 0])
            .style(theme::link)
            .on_press(Message::OpenThread(msg.id)),
        );
    }

    let left: Element<_> = if grouped {
        container(if m.hovered_message == Some(msg.id) {
            Element::from(subtle(clock(msg.created_at)).size(10))
        } else {
            Space::new().into()
        })
        .width(32)
        .center_x(32)
        .padding([3, 0])
        .into()
    } else {
        avatar(&app.images, &msg.sender_avatar, &msg.sender_name, 32.0)
    };
    let mut line = row![left, body].spacing(12);
    let hovered = m.hovered_message == Some(msg.id) && msg.state == MessageState::Sent;
    if hovered {
        let mut tools = row(QUICK_REACTIONS.iter().map(|e| {
            button(text(*e).size(14))
                .padding([3, 6])
                .style(theme::ghost)
                .on_press(Message::React(msg.id, (*e).to_string()))
                .into()
        }))
        .spacing(0)
        .align_y(Alignment::Center);
        if in_channel {
            tools = tools.push(tool(Icon::Reply, Message::OpenThread(msg.id), false));
        }
        if mine && in_channel {
            tools = tools.push(tool(Icon::Pencil, Message::Edit(msg.id), false));
            tools = tools.push(tool(Icon::TrashTwo, Message::Delete(msg.id), true));
        }
        line = line.push(container(tools).padding(2).style(theme::popover(1.0)));
    }
    let content = container(line)
        .padding([if grouped { 2 } else { 8 }, 10])
        .width(Length::Fill);
    let content = if hovered {
        content.style(theme::hovered_row)
    } else {
        content
    };
    mouse_area(content)
        .on_enter(Message::Hover(Some(msg.id)))
        .into()
}

fn tool<'a>(glyph: Icon, msg: Message, danger: bool) -> Element<'a, Message> {
    button(
        container(icon(glyph, 14.0, theme::MUTED))
            .center_x(26)
            .center_y(24),
    )
    .padding(0)
    .style(if danger {
        theme::ghost_danger
    } else {
        theme::ghost
    })
    .on_press(msg)
    .into()
}
