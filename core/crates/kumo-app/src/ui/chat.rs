use iced::widget::text::Span;
use iced::widget::{
    Id, Space, button, column, container, image, mouse_area, rich_text, row, rule, scrollable,
    text, text_input,
};
use iced::{Alignment, Element, Font, Length, font};
use kumo_core::chat::markdown::{self, Inline};
use kumo_core::chat::{ChannelCategory, ChannelRow, ConnectionState, MessageRow, MessageState};

use crate::app::{App, ChatFilter, Main, Message};
use crate::images::{Images, Shape};
use crate::theme;
use crate::ui::widgets::{avatar, badge, bold, clock, day, heading, muted, same_day};

pub const MESSAGES: Id = Id::new("messages");
pub const PHOTO: Shape = Shape::Fit { w: 480, h: 360 };
const QUICK_REACTIONS: [&str; 5] = ["👍", "❤️", "😂", "🎉", "👀"];
/// Messages from the same person within this many ms share one header.
const GROUP_MS: i64 = 5 * 60 * 1000;

/// The picture a file message shows inline, if it is an image.
pub fn image_url(m: &MessageRow) -> Option<String> {
    (!m.file_url.is_empty() && m.file_type.starts_with("image/")).then(|| m.file_url.clone())
}

pub fn view<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let mut panes = row![channel_list(app, m)];
    panes = panes.push(conversation(app, m));
    if let Some(t) = &m.thread {
        panes = panes.push(thread(app, m, t));
    }
    panes.height(Length::Fill).into()
}

fn visible(m: &Main, c: &ChannelRow) -> bool {
    let q = m.chat_query.trim().to_lowercase();
    if !q.is_empty() && !c.title.to_lowercase().contains(&q) {
        return false;
    }
    match m.filter {
        ChatFilter::All => true,
        ChatFilter::Unread => c.unread > 0,
        ChatFilter::Channels => c.category() == ChannelCategory::Channel,
        ChatFilter::Direct => matches!(
            c.category(),
            ChannelCategory::Direct | ChannelCategory::Group
        ),
    }
}

fn channel_list<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let chip = |label: &'static str, f: ChatFilter| {
        button(text(label).size(12))
            .padding([4, 9])
            .style(theme::chip(m.filter == f))
            .on_press(Message::Filter(f))
    };
    let mut channels: Vec<&ChannelRow> = m.channels.iter().filter(|c| visible(m, c)).collect();
    channels.sort_by_key(|c| std::cmp::Reverse(c.last_message_at));
    let list = column(channels.into_iter().map(|c| channel_row(app, m, c))).spacing(2);
    let state = match m.connection {
        ConnectionState::Online => None,
        ConnectionState::Syncing => Some("Syncing…"),
        ConnectionState::Connecting => Some("Connecting…"),
        ConnectionState::Offline => Some("Offline — showing saved messages"),
    };
    let mut col = column![
        text_input("Search conversations", &m.chat_query)
            .on_input(Message::ChatQuery)
            .padding(8)
            .style(theme::input),
        row![
            chip("All", ChatFilter::All),
            chip("Unread", ChatFilter::Unread),
            chip("Channels", ChatFilter::Channels),
            chip("Direct", ChatFilter::Direct),
        ]
        .spacing(4),
    ]
    .spacing(8);
    if let Some(s) = state {
        col = col.push(muted(s));
    }
    container(col.push(scrollable(list).height(Length::Fill)))
        .width(300)
        .height(Length::Fill)
        .padding(12)
        .style(theme::panel)
        .into()
}

fn channel_row<'a>(app: &'a App, m: &'a Main, c: &'a ChannelRow) -> Element<'a, Message> {
    let other = c.members.iter().find(|x| x.user_id != m.self_id);
    let pic: Element<_> = match c.category() {
        ChannelCategory::Channel => container(text("#").size(16).color(theme::MUTED))
            .center_x(32)
            .center_y(32)
            .into(),
        _ => avatar(
            &app.images,
            other.map_or("", |o| o.profile_url.as_str()),
            &c.title,
            32.0,
        ),
    };
    let unread = c.unread > 0;
    let mut title = text(&c.title).size(14);
    if unread {
        title = title.font(bold());
    }
    let preview = if c.last_message_text.is_empty() {
        String::new()
    } else if c.last_sender_name.is_empty() || c.category() == ChannelCategory::Direct {
        markdown::summarize_images(&c.last_message_text)
    } else {
        format!(
            "{}: {}",
            c.last_sender_name,
            markdown::summarize_images(&c.last_message_text)
        )
    };
    let preview: String = preview
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect();
    let mut line = row![
        column![title, muted(preview)]
            .spacing(1)
            .width(Length::Fill),
    ]
    .align_y(Alignment::Center);
    if unread {
        line = line.push(badge(c.unread, c.mentions > 0));
    }
    let selected = m.open.as_deref() == Some(c.url.as_str());
    button(row![pic, line].spacing(10).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding([6, 6])
        .style(theme::row(selected))
        .on_press(Message::OpenChannel(c.url.clone()))
        .into()
}

fn conversation<'a>(app: &'a App, m: &'a Main) -> Element<'a, Message> {
    let Some(url) = &m.open else {
        return container(muted("Pick a conversation"))
            .center(Length::Fill)
            .into();
    };
    let channel = m.channels.iter().find(|c| &c.url == url);
    let title = channel.map_or("", |c| c.title.as_str());
    let members = channel.map_or(0, |c| c.member_count);
    let header = container(
        row![heading(title), muted(format!("{members} members")),]
            .spacing(10)
            .align_y(Alignment::Center),
    )
    .padding([12, 16]);

    let mut list = column![].spacing(2).padding([8, 16]);
    list = list.push(
        container(
            button(
                text(if m.loading_older {
                    "Loading…"
                } else {
                    "Load older messages"
                })
                .size(12),
            )
            .padding([4, 10])
            .style(theme::secondary)
            .on_press(Message::LoadOlder),
        )
        .center_x(Length::Fill)
        .padding(8),
    );
    let mut prev: Option<&MessageRow> = None;
    for msg in &m.messages {
        if prev.is_none_or(|p| !same_day(p.created_at, msg.created_at)) {
            list = list.push(
                row![
                    rule::horizontal(1),
                    muted(day(msg.created_at)),
                    rule::horizontal(1),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .padding([10, 0]),
            );
        }
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id
                && msg.created_at - p.created_at < GROUP_MS
                && same_day(p.created_at, msg.created_at)
        });
        list = list.push(message(app, m, msg, grouped, true));
        prev = Some(msg);
    }

    let typing = m
        .typing
        .get(url)
        .filter(|n| !n.is_empty())
        .map(|names| format!("{} typing…", names.join(", ")))
        .unwrap_or_default();
    let frozen = channel.is_some_and(|c| c.frozen);
    let composer: Element<_> = if frozen {
        container(muted("This chat is closed.")).padding(16).into()
    } else {
        let mut bar = column![].spacing(4).padding([8, 16]);
        if m.editing.is_some() {
            bar = bar.push(
                row![
                    text("Editing message").size(12).color(theme::MENTION),
                    button(text("Cancel").size(12))
                        .padding([2, 8])
                        .style(theme::secondary)
                        .on_press(Message::CancelEdit),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        bar = bar.push(
            row![
                text_input(&format!("Message {title}"), &m.draft)
                    .id("composer")
                    .on_input(Message::Draft)
                    .on_submit(Message::Send)
                    .padding(10)
                    .style(theme::input),
                button(text("Send").size(13))
                    .padding([10, 16])
                    .style(theme::primary)
                    .on_press_maybe((!m.draft.trim().is_empty()).then_some(Message::Send)),
            ]
            .spacing(8),
        );
        bar = bar.push(muted(typing));
        bar.into()
    };

    column![
        header,
        rule::horizontal(1),
        scrollable(list)
            .id(MESSAGES)
            .anchor_bottom()
            .height(Length::Fill),
        composer,
    ]
    .width(Length::Fill)
    .into()
}

fn thread<'a>(app: &'a App, m: &'a Main, t: &'a crate::app::Thread) -> Element<'a, Message> {
    let parent = m.messages.iter().find(|r| r.id == t.parent_id);
    let mut list = column![].spacing(4).padding([8, 12]);
    if let Some(p) = parent {
        list = list.push(message(app, m, p, false, false));
        list = list.push(rule::horizontal(1));
    }
    let mut prev: Option<&MessageRow> = None;
    for msg in &t.messages {
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id && msg.created_at - p.created_at < GROUP_MS
        });
        list = list.push(message(app, m, msg, grouped, false));
        prev = Some(msg);
    }
    container(column![
        row![
            heading("Thread"),
            Space::new().width(Length::Fill),
            button(text("✕").size(14))
                .style(theme::row(false))
                .on_press(Message::CloseThread),
        ]
        .align_y(Alignment::Center)
        .padding([12, 12]),
        rule::horizontal(1),
        scrollable(list).anchor_bottom().height(Length::Fill),
        container(
            text_input("Reply", &t.draft)
                .on_input(Message::ThreadDraft)
                .on_submit(Message::SendThread)
                .padding(10)
                .style(theme::input)
        )
        .padding(12),
    ])
    .width(360)
    .height(Length::Fill)
    .style(theme::panel)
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
                .color(theme::ACCENT)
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
                    .color(theme::MENTION)
                    .font(bold())
            }
        })
        .collect()
}

fn styled<'a>(span: Span<'a, String>, style: markdown::Style) -> Span<'a, String> {
    let mut f = theme::FONT;
    if style.bold {
        f.weight = font::Weight::Bold;
    }
    if style.italic {
        f.style = font::Style::Italic;
    }
    if style.code {
        f = Font::MONOSPACE;
    }
    let mut span = span.font(f).strikethrough(style.strike);
    if style.code {
        span = span.background(theme::PANEL_RAISED).padding([0, 3]);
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
    let mut body = column![].spacing(3).width(Length::Fill);
    if !grouped {
        let mut head = row![
            text(&msg.sender_name).size(14).font(bold()),
            muted(clock(msg.created_at)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        match msg.state {
            MessageState::Pending => head = head.push(muted("sending…")),
            MessageState::Failed => {
                head = head.push(text("not sent").size(12).color(theme::DANGER))
            }
            MessageState::Sent => {}
        }
        body = body.push(head);
    }
    if !msg.text.trim().is_empty() {
        body = body.push(
            rich_text(spans(app, &msg.text))
                .size(14)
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
        body = body.push(
            button(text(format!("📎 {}", msg.file_name)).size(13))
                .padding([4, 8])
                .style(theme::secondary)
                .on_press(Message::OpenUrl(
                    engine.as_ref().map_or(msg.file_url.clone(), |e| {
                        e.authorized_file_url(&msg.file_url)
                    }),
                )),
        );
    }
    for url in markdown::parse(&msg.text).images {
        if let Some(p) = photo(&app.images, &url) {
            body = body.push(p);
        }
    }
    if !msg.reactions.is_empty() {
        let chips = row(msg
            .reactions
            .iter()
            .filter(|r| !r.user_ids.is_empty())
            .map(|r| {
                let me = r.user_ids.iter().any(|u| u == &m.self_id);
                button(text(format!("{} {}", r.key, r.user_ids.len())).size(12))
                    .padding([2, 8])
                    .style(theme::chip(me))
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
            button(text(label).size(12).color(theme::ACCENT))
                .padding([2, 0])
                .style(|_, _| button::Style::default())
                .on_press(Message::OpenThread(msg.id)),
        );
    }

    let left: Element<_> = if grouped {
        Space::new().width(36).into()
    } else {
        avatar(&app.images, &msg.sender_avatar, &msg.sender_name, 36.0)
    };
    let mut line = row![left, body].spacing(10);
    let hovered = m.hovered_message == Some(msg.id) && msg.state == MessageState::Sent;
    if hovered {
        let mut tools = row(QUICK_REACTIONS.iter().map(|e| {
            button(text(*e).size(14))
                .padding([2, 5])
                .style(theme::row(false))
                .on_press(Message::React(msg.id, (*e).to_string()))
                .into()
        }))
        .spacing(1)
        .align_y(Alignment::Center);
        if in_channel {
            tools = tools.push(tool("Reply", Message::OpenThread(msg.id)));
        }
        if mine && in_channel {
            tools = tools.push(tool("Edit", Message::Edit(msg.id)));
            tools = tools.push(tool("Delete", Message::Delete(msg.id)));
        }
        line = line.push(container(tools).padding(2).style(theme::card));
    }
    let content = container(line)
        .padding([if grouped { 1 } else { 6 }, 6])
        .width(Length::Fill);
    let content = if hovered {
        content.style(|_| container::Style {
            background: Some(iced::Color::from_rgba(1.0, 1.0, 1.0, 0.03).into()),
            ..container::Style::default()
        })
    } else {
        content
    };
    mouse_area(content)
        .on_enter(Message::Hover(Some(msg.id)))
        .into()
}

fn tool<'a>(label: &'static str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(12))
        .padding([3, 8])
        .style(theme::row(false))
        .on_press(msg)
        .into()
}
