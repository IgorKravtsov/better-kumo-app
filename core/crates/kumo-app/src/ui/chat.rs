//! A conversation in a drawer beside the map (the office stays on screen, as in the official
//! app), in T3 Code's style: messages without bubbles, a composer card with a round send
//! button, and the thread in a second drawer.

use std::sync::LazyLock;

use iced::keyboard::{Key, key::Named};
use iced::widget::text::Span;
use iced::widget::text_editor::{self, Binding, KeyPress};
use iced::widget::tooltip::Position;
use iced::widget::{
    Id, Space, button, column, container, float, image, mouse_area, opaque, row, scrollable, stack,
    text, text_editor as editor, text_input, tooltip,
};
use iced::{Alignment, Element, Font, Length, Vector, font, mouse};
use kumo_core::chat::emoji::{self, EmojiGroup};
use kumo_core::chat::markdown::{self, Inline};
use kumo_core::chat::{ChannelCategory, ChannelRow, MessageRow, MessageState};

use crate::app::{App, Main, Message, Thread};
use crate::chat_state::{ChatPane, PaneIds, Popout, ReactionPicker, ThreadMode};
use crate::composer::{self, Candidate};
use crate::icons::{Icon, icon};
use crate::images::{Images, Loaded, Shape};
use crate::theme;
use crate::ui::keyed::keyed;
use crate::ui::popup::Side;
use crate::ui::topbar;
use crate::ui::wheel::wheel_when_full;
use crate::ui::widgets::{
    avatar, clock, day, hline, icon_button, same_day, sel, selectable, subtle, tip,
};
use crate::undo::Field;

/// Scrolls a conversation's messages to the newest. They are anchored to the bottom, where iced
/// counts the offset from: its `snap_to_end` would go to the oldest.
pub fn to_newest<T>(ids: &PaneIds) -> iced::Task<T> {
    iced::widget::operation::snap_to(
        ids.messages.clone(),
        iced::widget::scrollable::RelativeOffset::START,
    )
}
/// Chat pictures; GIFs move.
pub const PHOTO: Shape = Shape::Animated {
    w: PHOTO_BOX.0,
    h: PHOTO_BOX.1,
};
const PHOTO_BOX: (u32, u32) = (480, 360);
/// The GIF picker's previews (two columns, drawn 150 wide): Giphy's are 200 wide.
pub const GIF_PREVIEW: Shape = Shape::Animated { w: 200, h: 200 };
/// The chip needs only one frame, even for an animated GIF.
pub const ATTACHMENT_THUMB: Shape = Shape::Video { w: 96, h: 96 };
/// Bounds the viewer's copy, and with it memory and the GPU texture.
pub const PHOTO_FULL: Shape = Shape::Animated { w: 3840, h: 2400 };
/// Messages from the same person within this many ms share one header.
const GROUP_MS: i64 = 5 * 60 * 1000;

/// Picture files by extension, for uploads sent with a generic type (iPhones and mail clients
/// send HEIC as `application/octet-stream`). Those the image crate cannot read are decoded by
/// macOS (ImageIO): HEIC/HEIF, AVIF, camera RAW, PSD; elsewhere they show as their file.
pub(crate) const PICTURE_EXTENSIONS: [&str; 20] = [
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tif", "tiff", "ico", "heic", "heif", "avif",
    "dng", "cr2", "cr3", "nef", "arw", "orf", "raf", "psd",
];

/// The picture a file message shows inline, if it is an image (by its type or its name).
pub fn image_url(m: &MessageRow) -> Option<String> {
    if m.file_url.is_empty() {
        return None;
    }
    let by_name = m
        .file_name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| PICTURE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
    (m.file_type.starts_with("image/") || by_name || is_pdf(m)).then(|| m.file_url.clone())
}

/// A PDF: macOS draws its first page as the preview (ImageIO), shown above its file card.
fn is_pdf(m: &MessageRow) -> bool {
    cfg!(target_os = "macos")
        && (m.file_type == "application/pdf" || m.file_name.to_ascii_lowercase().ends_with(".pdf"))
}

/// A conversation's own window (see `app::popout`): the conversation, a thread opened in place,
/// and its dialogs over it.
pub fn window<'a>(app: &'a App, m: &'a Main, p: &'a Popout) -> Element<'a, Message> {
    let pane = &p.pane;
    let body = container(view(app, m, pane, Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::panel);
    let mut layers: Vec<Element<'a, Message>> = vec![body.into()];
    layers.extend(crate::ui::delete_layer(pane));
    if m.photo_window == Some(p.id)
        && let Some(url) = &m.photo_open
    {
        layers.push(crate::ui::modal(photo_viewer(app, m, pane, url)));
    }
    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
/// A conversation: docked beside the map, or filling a window of its own.
pub fn view<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    width: Length,
) -> Element<'a, Message> {
    let window = pane.window.is_some();
    let url = pane.open.as_deref().unwrap_or_default();
    let channel = m.channels.iter().find(|c| c.url == url);
    let lead: Element<_> = match channel.map(ChannelRow::category) {
        Some(ChannelCategory::Channel) | None => icon(Icon::Hash, 16.0, theme::t().subtle).into(),
        Some(_) => {
            let other = channel.and_then(|c| c.members.iter().find(|x| x.user_id != m.self_id));
            let picture = avatar(
                &app.images,
                other.map_or("", |o| o.profile_url.as_str()),
                channel.map_or("", |c| c.title.as_str()),
                24.0,
            );
            match other
                .filter(|_| channel.map(ChannelRow::category) == Some(ChannelCategory::Direct))
            {
                Some(o) => crate::ui::office::chat_person(
                    app,
                    m,
                    picture,
                    format!("top:{:?}:{url}", pane.window),
                    &o.user_id,
                    Side::Left,
                ),
                None => picture,
            }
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
            if window {
                // The window's own close button closes it.
                vec![icon_button(
                    Icon::PanelRight,
                    Some(Message::DockPopout),
                    "Back to the main window",
                )]
            } else {
                let mut actions = Vec::new();
                if crate::chat_state::POPOUTS {
                    actions.push(icon_button(
                        Icon::PictureInPictureTwo,
                        Some(Message::PopOut(url.to_string())),
                        "Open in a new window",
                    ));
                }
                actions.push(icon_button(
                    Icon::X,
                    Some(Message::CloseConversation),
                    "Close",
                ));
                actions
            }
        ),
        conversation(app, m, pane, channel)
    ]
    .width(width)
    .height(Length::Fill)
    .into()
}

fn conversation<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    channel: Option<&'a ChannelRow>,
) -> Element<'a, Message> {
    let url = pane.open.as_deref().unwrap_or_default();
    let typing = m
        .typing
        .get(url)
        .map(|(names, lit)| (crate::typing::line(names), lit));
    let title = channel.map_or("", |c| c.title.as_str());
    let frozen = channel.is_some_and(|c| c.frozen);
    let suggestions = if frozen {
        Vec::new()
    } else {
        m.suggestions(pane, &app.backend)
    };
    let composer: Element<_> = if frozen {
        container(sel::muted("This chat is closed."))
            .center_x(Length::Fill)
            .padding(16)
            .into()
    } else {
        composer_card(&app.images, pane, title, typing, suggestions.len())
    };
    // The reaction and emoji pickers, GIFs and mention suggestions float over the messages.
    let popover: Option<Element<_>> = if let Some(p) = pane
        .reaction_picker
        .as_ref()
        .filter(|p| !in_thread_panel(pane, p.message_id))
    {
        Some(reaction_picker(app, p))
    } else if !suggestions.is_empty() {
        Some(mention_list(app, &suggestions, pane.composer.highlight))
    } else if pane.composer.emoji_open && !frozen {
        Some(emoji_picker(pane))
    } else if pane.composer.gifs.open && !frozen {
        Some(gif_picker(app, pane))
    } else {
        None
    };
    // The hover toolbar floats above every layer, so it is left out under a popover.
    let covered = popover.is_some();
    // Keyed, so a text selection stays on its message when rows above it come or go.
    let mut list = keyed();
    list = list.push(
        Row::Older,
        container(
            button(
                text(if pane.loading_older {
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
    for msg in &pane.messages {
        if prev.is_none_or(|p| !same_day(p.created_at, msg.created_at)) {
            list = list.push(Row::Day(msg.id), day_separator(msg.created_at));
        }
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id
                && msg.created_at - p.created_at < GROUP_MS
                && same_day(p.created_at, msg.created_at)
        });
        list = list.push(
            Row::Message(msg.id),
            message(app, m, pane, msg, grouped, true, covered, false),
        );
        if let Some(t) = pane.thread.as_ref().filter(|t| t.is_inline(msg.id)) {
            list = list.push(Row::Thread(msg.id), inline_thread(app, m, pane, t, covered));
        }
        prev = Some(msg);
    }
    list = list.push(Row::End, Space::new().height(12));

    let messages = scrollable(iced_selection::group(container(list).padding([0, 8])))
        .id(pane.ids.messages.clone())
        .anchor_bottom()
        .on_scroll(|v| Message::ChatScrolled {
            thread: false,
            older: reading_older(v),
        })
        .height(Length::Fill)
        .style(theme::scrollbar);
    let body: Element<_> = match popover {
        Some(p) => stack![
            messages,
            container(p)
                .align_bottom(Length::Fill)
                .width(Length::Fill)
                .padding([4, 12])
        ]
        .into(),
        None => messages.into(),
    };

    column![body, composer].width(Length::Fill).into()
}

/// The composer's keys: Enter sends, Shift+Enter breaks the line, the arrows, Tab and Enter
/// work the mention list while it is open, Cmd/Ctrl+V can attach files and pictures, Cmd/Ctrl+Z
/// undoes.
fn composer_keys(
    key: KeyPress,
    suggesting: bool,
    highlight: usize,
    selected: bool,
) -> Option<Binding<Message>> {
    if !matches!(key.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    let shift = key.modifiers.shift();
    if let Key::Named(named) = key.key.as_ref() {
        let custom = |m| Some(Binding::Custom(m));
        match named {
            Named::Enter | Named::Tab if suggesting && !shift => {
                return custom(Message::MentionPick(highlight));
            }
            Named::ArrowUp if suggesting => return custom(Message::MentionMove(-1)),
            Named::ArrowDown if suggesting => return custom(Message::MentionMove(1)),
            Named::Escape if suggesting => {
                return custom(Message::by_escape(key.modifiers, Message::MentionDismiss));
            }
            Named::Enter if shift => return Some(Binding::Enter),
            Named::Enter if !key.modifiers.command() && !key.modifiers.alt() => {
                return custom(Message::Send);
            }
            _ => {}
        }
    }
    if let Some(undo) = crate::undo::binding(&key, Message::ComposeStep) {
        return Some(undo);
    }
    if key.modifiers.command()
        && !key.modifiers.alt()
        && key.key.to_latin(key.physical_key) == Some('v')
    {
        return Some(Binding::Custom(Message::Paste));
    }
    crate::ui::widgets::editor_keys(key, selected)
}

/// Editing a message in place: Enter saves, Shift+Enter starts a new line, Escape cancels,
/// Cmd/Ctrl+Z undoes.
fn edit_keys(key: KeyPress, selected: bool) -> Option<Binding<Message>> {
    if !matches!(key.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    if key.key == Key::Named(Named::Escape) {
        return Some(Binding::Custom(Message::by_escape(
            key.modifiers,
            Message::CancelEdit,
        )));
    }
    crate::ui::widgets::message_keys(key, selected, Message::SaveEdit, Message::EditStep)
}

/// A message's text turned into its editor, where it stands in the conversation.
fn inline_editor<'a>(e: &'a composer::InlineEdit, id: Id) -> Element<'a, Message> {
    let link = |label: &'a str, msg: Message| {
        button(text(label).size(theme::TEXT_XS).font(theme::MEDIUM))
            .padding(0)
            .style(theme::link)
            .on_press(msg)
    };
    const MAX_HEIGHT: f32 = 240.0;
    column![
        container(wheel_when_full(
            editor(&e.editor)
                .id(id)
                .on_action(Message::EditAction)
                .key_binding({
                    let selected = e.editor.selection().is_some();
                    move |key| edit_keys(key, selected)
                })
                .size(theme::chat_text())
                .padding([6, 2])
                .max_height(MAX_HEIGHT)
                .style(theme::bare_editor),
            MAX_HEIGHT,
        ))
        .padding([2, 10])
        .style(theme::composer),
        row![
            subtle("Escape to").size(theme::TEXT_XS),
            link("cancel", Message::CancelEdit),
            subtle("· Enter to").size(theme::TEXT_XS),
            link("save", Message::SaveEdit),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    ]
    .spacing(4)
    .into()
}

fn mention_list<'a>(app: &'a App, found: &[Candidate], highlight: usize) -> Element<'a, Message> {
    let rows = found.iter().enumerate().map(|(i, c)| {
        let (lead, name, hint): (Element<_>, String, &str) = match c.kind.as_str() {
            "user" => (
                avatar(&app.images, &c.avatar, &c.name, 22.0),
                c.name.clone(),
                "",
            ),
            kind => (
                container(icon(Icon::Users, 14.0, theme::t().muted))
                    .center_x(22)
                    .center_y(22)
                    .into(),
                format!("@{kind}"),
                if kind == "here" {
                    "Everyone online in this channel"
                } else {
                    "Everyone in this channel"
                },
            ),
        };
        button(
            row![
                lead,
                text(name).size(theme::TEXT).font(theme::MEDIUM),
                subtle(hint)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([5, 8])
        .style(theme::row(i == highlight))
        .on_press(Message::MentionPick(i))
        .into()
    });
    container(column(rows).spacing(2))
        .padding(4)
        .width(Length::Fill)
        .style(theme::popover(1.0))
        .into()
}

static EMOJI_GROUPS: LazyLock<Vec<EmojiGroup>> = LazyLock::new(emoji::groups);

fn emoji_picker<'a>(pane: &'a ChatPane) -> Element<'a, Message> {
    let dims = crate::chat_state::EmojiGrid::chat(theme::emoji_pick());
    let c = &pane.composer;
    let group = c.emoji_group.min(EMOJI_GROUPS.len().saturating_sub(1));
    let list: Vec<&'static str> = if c.emoji_query.trim().is_empty() {
        EMOJI_GROUPS
            .get(group)
            .map(|g| g.emojis.clone())
            .unwrap_or_default()
    } else {
        emoji::search(&c.emoji_query, crate::chat_state::SEARCH_LIMIT)
    };
    let tabs = row(EMOJI_GROUPS.iter().enumerate().map(|(i, g)| {
        tip(
            button(
                text(g.emojis.first().copied().unwrap_or("·"))
                    .size(15)
                    .font(theme::EMOJI),
            )
            .padding([3, 6])
            .style(theme::row(i == group && c.emoji_query.is_empty()))
            .on_press(Message::EmojiGroup(i)),
            g.name,
            iced::widget::tooltip::Position::Top,
        )
    }))
    .spacing(2);
    // Wraps: a pane narrower than the default picker gets fewer columns, none cut off.
    let grid = container(
        row(list.iter().map(|e| {
            button(
                container(text(*e).size(dims.glyph).font(theme::EMOJI))
                    .center_x(dims.cell)
                    .center_y(dims.cell),
            )
            .padding(0)
            .style(theme::ghost)
            .on_press(Message::InsertEmoji((*e).to_string()))
            .into()
        }))
        .spacing(2)
        .wrap(),
    )
    .max_width(dims.width());
    let grid: Element<_> = if list.is_empty() {
        container(subtle("No emoji found"))
            .center_x(Length::Fill)
            .padding(20)
            .into()
    } else {
        scrollable(container(grid).padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        }))
        .height(Length::Fixed(dims.height))
        .style(theme::scrollbar)
        .into()
    };
    container(
        column![
            crate::ui::undoable::undoable(
                text_input("Search emoji", &c.emoji_query)
                    .on_input(Message::EmojiQuery)
                    .size(theme::TEXT)
                    .padding([6, 10])
                    .style(theme::input),
                |s| Message::FieldStep(Field::EmojiSearch, s),
            ),
            tabs,
            grid,
        ]
        .spacing(8),
    )
    .padding(10)
    .width(Length::Shrink)
    .style(theme::popover(1.0))
    .into()
}

/// How tall each column is with the previews of `heights` placed as `gif_picker` places them.
fn column_heights(heights: &[f32]) -> [f32; GIF_COLUMNS] {
    let mut cols = [0.0f32; GIF_COLUMNS];
    for h in heights {
        let shortest = (0..GIF_COLUMNS)
            .min_by(|&a, &b| cols[a].total_cmp(&cols[b]))
            .expect("GIF_COLUMNS > 0");
        cols[shortest] += h + 6.0;
    }
    cols
}

/// GIF picker columns and their width.
const GIF_COLUMNS: usize = 2;
const GIF_WIDTH: f32 = 150.0;

/// The GIF picker's list height.
const GIF_LIST_HEIGHT: f32 = 300.0;

/// Giphy's trending GIFs or a search; a click sends one. Two columns, each GIF placed in the
/// shorter one, as the official picker lays them out. Only the previews scrolled into sight
/// move: their places are known here, and the list reports how far it is scrolled.
fn gif_picker<'a>(app: &'a App, pane: &'a ChatPane) -> Element<'a, Message> {
    let g = &pane.composer.gifs;
    let mut columns: Vec<(f32, iced::widget::Column<'a, Message>)> = (0..GIF_COLUMNS)
        .map(|_| (0.0, column![].spacing(6)))
        .collect();
    let heights: Vec<f32> = g
        .found
        .iter()
        .map(|gif| GIF_WIDTH * gif.preview_height.max(1) as f32 / gif.preview_width.max(1) as f32)
        .collect();
    let top = g
        .scroll_y
        .min((column_heights(&heights).into_iter().fold(0.0, f32::max) - GIF_LIST_HEIGHT).max(0.0));
    for (i, gif) in g.found.iter().enumerate() {
        let h = heights[i];
        let shortest = columns
            .iter_mut()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("GIF_COLUMNS > 0");
        let y = shortest.0;
        let in_sight = y < top + GIF_LIST_HEIGHT && y + h > top;
        let cell: Element<_> = match app.images.get(&gif.preview_url, GIF_PREVIEW) {
            Some(img) => image(if in_sight {
                app.images.moving(img).clone()
            } else {
                img.handle.clone()
            })
            .width(GIF_WIDTH)
            .height(h)
            .content_fit(iced::ContentFit::Cover)
            .into(),
            None => container(Space::new())
                .width(GIF_WIDTH)
                .height(h)
                .style(theme::floating)
                .into(),
        };
        let cell = tip(
            button(cell)
                .padding(0)
                .style(theme::ghost)
                .on_press(Message::SendGif(i)),
            if gif.title.is_empty() {
                "GIF"
            } else {
                &gif.title
            },
            iced::widget::tooltip::Position::Top,
        );
        shortest.0 += h + 6.0;
        let col = std::mem::replace(&mut shortest.1, column![]);
        shortest.1 = col.push(cell);
    }
    let error = || {
        g.error.as_ref().map(|e| {
            selectable(
                format!("GIFs are not available: {e}"),
                theme::TEXT_SM,
                theme::t().destructive,
            )
        })
    };
    let mut grid = column![row(columns.into_iter().map(|(_, c)| c.into())).spacing(6)].spacing(8);
    // A later page that failed: the GIFs already here stay, and scrolling down tries again.
    if !g.found.is_empty()
        && let Some(e) = error()
    {
        grid = grid.push(e);
    }
    let status: Option<Element<_>> = if let Some(e) = error().filter(|_| g.found.is_empty()) {
        Some(e.into())
    } else if g.loading && g.found.is_empty() {
        Some(subtle("Loading GIFs…").into())
    } else if g.found.is_empty() {
        Some(subtle("No GIFs found").into())
    } else {
        None
    };
    let body: Element<_> = match status {
        Some(s) => container(s).center_x(Length::Fill).padding(20).into(),
        None => scrollable(container(grid).padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        }))
        .height(Length::Fixed(GIF_LIST_HEIGHT))
        .on_scroll(|v| {
            let y = v.absolute_offset().y;
            Message::GifsScrolled {
                y,
                near_end: v.content_bounds().height - v.bounds().height - y < 200.0,
            }
        })
        .style(theme::scrollbar)
        .into(),
    };
    container(
        column![
            crate::ui::undoable::undoable(
                text_input("Search GIPHY", &g.query)
                    .on_input(Message::GifQuery)
                    .size(theme::TEXT)
                    .padding([6, 10])
                    .style(theme::input),
                |s| Message::FieldStep(Field::GifSearch, s),
            ),
            body,
            subtle("Powered by GIPHY").size(theme::TEXT_XS),
        ]
        .spacing(8),
    )
    .padding(10)
    .width(Length::Fixed(
        GIF_WIDTH * GIF_COLUMNS as f32 + 6.0 + 12.0 + 20.0,
    ))
    .style(theme::popover(1.0))
    .into()
}

fn attachment_chips<'a>(images: &'a Images, pane: &'a ChatPane) -> Element<'a, Message> {
    row(pane.composer.files.iter().enumerate().map(|(i, f)| {
        let url = f.preview.clone();
        let loaded = url.as_deref().and_then(|u| images.get(u, ATTACHMENT_THUMB));
        // A file whose preview did not load (an HEVC video) opens nothing.
        let url = url.filter(|_| loaded.is_some());
        let thumb: Element<'a, Message> = match loaded {
            Some(img) => container(
                image(img.handle.clone())
                    .content_fit(iced::ContentFit::Cover)
                    .width(Length::Fixed(CHIP_THUMB))
                    .height(Length::Fixed(CHIP_THUMB))
                    .border_radius(4.0),
            )
            .into(),
            None => icon(Icon::File, 13.0, theme::t().muted).into(),
        };
        let about = row![
            thumb,
            text(&f.name).size(theme::TEXT_SM),
            subtle(composer::size_label(f.data.len())),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let about: Element<'a, Message> = match url {
            Some(url) => tip(
                mouse_area(about)
                    .on_press(Message::OpenPhoto(url))
                    .interaction(mouse::Interaction::Pointer),
                "Preview",
                Position::Top,
            ),
            None => about.into(),
        };
        container(
            row![
                about,
                button(icon(Icon::X, 12.0, theme::t().muted))
                    .padding(2)
                    .style(theme::ghost)
                    .on_press(Message::RemoveFile(i)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([3, 4])
        .style(theme::popover(1.0))
        .into()
    }))
    .spacing(6)
    .wrap()
    .vertical_spacing(6)
    .into()
}

const CHIP_THUMB: f32 = 40.0;
/// A reaction's emoji on hover, in a tooltip: an overlay, so nothing around it moves.
const REACTION_ZOOM: f32 = 40.0;
/// So the large emoji does not flash while the pointer only passes over the chips.
const REACTION_ZOOM_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

fn composer_card<'a>(
    images: &'a Images,
    pane: &'a ChatPane,
    title: &'a str,
    typing: Option<(String, usize)>,
    suggestions: usize,
) -> Element<'a, Message> {
    let can_send = !pane.composer.is_empty();
    let highlight = pane.composer.highlight.min(suggestions.saturating_sub(1));
    let input = editor(&pane.composer.editor)
        .id(pane.ids.composer.clone())
        .placeholder(format!("Message {title}"))
        .on_action(Message::Compose)
        .key_binding({
            let selected = pane.composer.editor.selection().is_some();
            move |key| composer_keys(key, suggestions > 0, highlight, selected)
        })
        .size(theme::chat_text())
        .padding([6, 2])
        .max_height(180.0)
        .style(theme::bare_editor);
    let hint: Element<'a, Message> = match typing {
        // The dots first: a long line of names is clipped, not them.
        Some((line, lit)) if !pane.drop_hover => row![
            crate::ui::widgets::typing_dots(lit, theme::t().muted),
            text(line)
                .size(theme::TEXT_XS)
                .font(theme::MEDIUM)
                .color(theme::t().muted)
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        _ => text(if pane.drop_hover {
            "Drop to attach"
        } else {
            "Enter to send, Shift+Enter for a new line"
        })
        .size(theme::TEXT_XS)
        .color(theme::t().subtle)
        .wrapping(iced::widget::text::Wrapping::None)
        .into(),
    };
    // A click anywhere above the rule focuses the field.
    // iced diffs column children by index, so inserting a sibling before the editor loses focus.
    let chips: Element<'a, Message> = if pane.composer.files.is_empty() {
        Space::new().into()
    } else {
        container(mouse_area(attachment_chips(images, pane)).interaction(mouse::Interaction::Idle))
            .padding(iced::Padding {
                bottom: 6.0,
                ..iced::Padding::ZERO
            })
            .into()
    };
    let writing = column![chips, input];
    let writing = mouse_area(
        container(writing)
            .width(Length::Fill)
            .padding(iced::Padding {
                top: 10.0,
                bottom: 8.0,
                left: 12.0,
                right: 12.0,
            }),
    )
    .on_press(Message::FocusComposer)
    .interaction(mouse::Interaction::Text);
    let tool = |content: Element<'a, Message>, on: Message, label: &'a str| {
        tip(
            button(container(content).center_x(30).center_y(30))
                .padding(0)
                .style(theme::ghost)
                .on_press(on),
            label,
            iced::widget::tooltip::Position::Top,
        )
    };
    let lit = |on: bool| {
        if on {
            theme::t().primary_hover
        } else {
            theme::t().muted
        }
    };
    let toolbar = row![
        tool(
            icon(Icon::Paperclip, 16.0, lit(pane.drop_hover)).into(),
            Message::AttachFiles,
            "Attach photos, videos or files",
        ),
        container(hint)
            .padding([0, 6])
            .width(Length::Fill)
            .clip(true),
        tool(
            text("GIF")
                .size(theme::TEXT_XS)
                .font(theme::SEMIBOLD)
                .color(lit(pane.composer.gifs.open))
                .into(),
            Message::ToggleGifs,
            "GIF",
        ),
        tool(
            icon(Icon::Smile, 16.0, lit(pane.composer.emoji_open)).into(),
            Message::ToggleEmoji,
            "Emoji",
        ),
        button(
            container(icon(
                Icon::SendHorizontal,
                15.0,
                if can_send {
                    theme::t().on_primary
                } else {
                    theme::t().subtle
                }
            ))
            .center_x(30)
            .center_y(30)
        )
        .padding(0)
        .style(theme::send)
        .on_press_maybe(can_send.then_some(Message::Send)),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let content = column![
        writing,
        hline(),
        container(toolbar).padding([6, 8]).width(Length::Fill),
    ];
    let card = container(content).clip(true).style(if pane.drop_hover {
        theme::composer_drop
    } else {
        theme::composer
    });
    container(card)
        .center_x(Length::Fill)
        .padding(iced::Padding {
            top: 4.0,
            bottom: 12.0,
            left: 12.0,
            right: 12.0,
        })
        .into()
}

fn day_separator<'a>(ms: i64) -> Element<'a, Message> {
    row![
        hline(),
        container(sel::subtle(day(ms)).font(theme::MEDIUM)).padding([0, 10]),
        hline(),
    ]
    .align_y(Alignment::Center)
    .padding([14, 0])
    .into()
}

/// The reaction picker shows in the thread panel when its message is there.
fn in_thread_panel(pane: &ChatPane, id: i64) -> bool {
    pane.thread.as_ref().is_some_and(|t| {
        t.mode == ThreadMode::Panel && (t.parent_id == id || t.messages.iter().any(|r| r.id == id))
    })
}

/// The thread's reply box, inline or in the side panel (only one shows at a time).
fn thread_reply<'a>(t: &'a Thread, id: Id) -> Element<'a, Message> {
    const MAX_HEIGHT: f32 = 180.0;
    let selected = t.draft.editor().selection().is_some();
    container(wheel_when_full(
        editor(t.draft.editor())
            .id(id)
            .placeholder("Reply in thread…")
            .on_action(Message::ThreadDraft)
            .key_binding(move |key| {
                crate::ui::widgets::message_keys(
                    key,
                    selected,
                    Message::SendThread,
                    Message::ThreadStep,
                )
            })
            .size(theme::chat_text())
            .padding([6, 2])
            .max_height(MAX_HEIGHT)
            .style(theme::bare_editor),
        MAX_HEIGHT,
    ))
    .padding([2, 10])
    .style(theme::composer)
    .into()
}

fn text_action<'a>(glyph: Icon, label: &'a str, msg: Message) -> Element<'a, Message> {
    button(
        row![
            icon(glyph, 13.0, theme::t().primary_hover),
            text(label).size(theme::TEXT_SM).font(theme::MEDIUM)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([2, 0])
    .style(theme::link)
    .on_press(msg)
    .into()
}

/// A thread expanded under its message: the replies, a reply box, and a way to the side panel.
fn inline_thread<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    t: &'a Thread,
    covered: bool,
) -> Element<'a, Message> {
    let mut list = keyed();
    let mut prev: Option<&MessageRow> = None;
    for msg in &t.messages {
        let grouped = prev.is_some_and(|p| {
            p.sender_id == msg.sender_id && msg.created_at - p.created_at < GROUP_MS
        });
        list = list.push(
            Row::Message(msg.id),
            message(app, m, pane, msg, grouped, false, covered, false),
        );
        prev = Some(msg);
    }
    // A conversation's own window has no side panel.
    let panel = (pane.window.is_none()).then(|| {
        text_action(
            Icon::PanelRight,
            "Open in side panel",
            Message::OpenThreadPanel(t.parent_id),
        )
    });
    let actions = row![]
        .push(panel)
        .push(text_action(
            Icon::ChevronDown,
            "Hide replies",
            Message::CloseThread,
        ))
        .spacing(16)
        .align_y(Alignment::Center);
    // Indented under the message's text, on a faint band that marks where the thread ends.
    container(
        container(
            column![
                list,
                thread_reply(t, pane.ids.thread_reply.clone()),
                container(actions).padding([0, 4])
            ]
            .spacing(8)
            .padding([6, 4]),
        )
        .padding(iced::Padding {
            left: 6.0,
            ..iced::Padding::ZERO
        })
        .style(|_: &iced::Theme| container::Style {
            background: Some(theme::tint(0.03).into()),
            border: iced::Border {
                radius: 8.0.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        }),
    )
    .padding(iced::Padding {
        left: 50.0,
        right: 6.0,
        top: 2.0,
        bottom: 8.0,
    })
    .into()
}

/// [`any_emoji_picker`] reacting to one message.
fn reaction_picker<'a>(app: &'a App, p: &'a ReactionPicker) -> Element<'a, Message> {
    let id = p.message_id;
    any_emoji_picker(
        &app.settings.recent_reactions,
        &p.query,
        p.group,
        "Search emoji to react",
        None,
        Some(Field::ReactionSearch),
        move |e| Message::React(id, e),
        Message::ReactionQuery,
        Message::ReactionGroup,
        Message::ToggleReactionPicker(id),
    )
}

/// Picking an emoji: a search and the emoji groups, "Recently used" first.
#[allow(clippy::too_many_arguments)]
pub(crate) fn any_emoji_picker<'a>(
    recent: &'a [String],
    query: &'a str,
    group: usize,
    placeholder: &'a str,
    search_id: Option<iced::widget::Id>,
    undo: Option<Field>,
    on_pick: impl Fn(String) -> Message + 'a,
    on_query: fn(String) -> Message,
    on_group: fn(usize) -> Message,
    close: Message,
) -> Element<'a, Message> {
    let list = crate::chat_state::shown_emojis(query, group, recent, &EMOJI_GROUPS);
    let dims = crate::chat_state::EmojiGrid::chat(theme::emoji_pick());
    let tabs = ReactionPicker::tabs(recent, &EMOJI_GROUPS);
    let tabs = row(tabs.into_iter().enumerate().map(|(i, (name, glyph))| {
        tip(
            button(text(glyph).size(15).font(theme::EMOJI))
                .padding([3, 6])
                .style(theme::row(i == group && query.is_empty()))
                .on_press(on_group(i)),
            name,
            Position::Top,
        )
    }))
    .spacing(2);
    // Wraps: a pane narrower than the default picker gets fewer columns, none cut off.
    let grid = container(
        row(list.iter().map(|e| {
            button(
                container(text(e.clone()).size(dims.glyph).font(theme::EMOJI))
                    .center_x(dims.cell)
                    .center_y(dims.cell),
            )
            .padding(0)
            .style(theme::ghost)
            .on_press(on_pick(e.clone()))
            .into()
        }))
        .spacing(2)
        .wrap(),
    )
    .max_width(dims.width());
    let grid: Element<_> = if list.is_empty() {
        container(subtle("No emoji found"))
            .center_x(Length::Fill)
            .padding(20)
            .into()
    } else {
        scrollable(container(grid).padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        }))
        .height(Length::Fixed(dims.height))
        .style(theme::scrollbar)
        .into()
    };
    let search: Element<'a, Message> = search_id
        .into_iter()
        .fold(text_input(placeholder, query), |input, id| input.id(id))
        .on_input(on_query)
        .size(theme::TEXT)
        .padding([6, 10])
        .style(theme::input)
        .width(Length::Fixed(260.0))
        .into();
    let search = match undo {
        Some(field) => {
            crate::ui::undoable::undoable(search, move |s| Message::FieldStep(field, s)).into()
        }
        None => search,
    };
    container(
        column![
            row![search, icon_button(Icon::X, Some(close), "Close"),]
                .spacing(6)
                .align_y(Alignment::Center),
            tabs,
            grid,
        ]
        .spacing(8),
    )
    .padding(10)
    .width(Length::Shrink)
    .style(theme::popover(1.0))
    .into()
}

pub fn thread_panel<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    t: &'a Thread,
    width: f32,
) -> Element<'a, Message> {
    let picker = pane
        .reaction_picker
        .as_ref()
        .filter(|p| in_thread_panel(pane, p.message_id));
    let covered = picker.is_some();
    let parent = pane.messages.iter().find(|r| r.id == t.parent_id);
    let mut list = keyed().padding([8, 4]);
    if let Some(p) = parent {
        list = list.push(
            Row::Message(p.id),
            message(app, m, pane, p, false, false, covered, true),
        );
        let n = t.messages.len();
        list = list.push(
            Row::Replies,
            row![
                sel::subtle(if n == 1 {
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
        list = list.push(
            Row::Message(msg.id),
            message(app, m, pane, msg, grouped, false, covered, false),
        );
        prev = Some(msg);
    }
    let replies = scrollable(iced_selection::group(list))
        .anchor_bottom()
        .on_scroll(|v| Message::ChatScrolled {
            thread: true,
            older: reading_older(v),
        })
        .height(Length::Fill)
        .style(theme::scrollbar);
    let body: Element<_> = match picker {
        Some(p) => stack![
            replies,
            container(reaction_picker(app, p))
                .align_bottom(Length::Fill)
                .width(Length::Fill)
                .padding([4, 12])
        ]
        .into(),
        None => replies.into(),
    };
    container(
        column![
            container(
                row![
                    sel::heading("Thread", theme::TITLE).width(Length::Fill),
                    icon_button(
                        Icon::ChevronDown,
                        Some(Message::OpenThread(t.parent_id)),
                        "Show under the message"
                    ),
                    icon_button(Icon::X, Some(Message::CloseThread), "Close"),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
            )
            .height(theme::TOPBAR_HEIGHT)
            .padding([0, 12])
            .align_y(iced::alignment::Vertical::Center),
            hline(),
            body,
            container(thread_reply(t, pane.ids.thread_reply.clone())).padding(12),
        ]
        .width(width),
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
                .color(theme::t().primary_hover)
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
                    .color(theme::t().primary_hover)
                    .background(theme::alpha(theme::t().primary, 0.14))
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
            .background(theme::tint(0.07))
            .padding([0, 4])
            .size(theme::chat_text() - 1.0);
    }
    if style.highlight {
        span = span.color(theme::t().mention);
    }
    span
}

/// A file in a message: its icon, name and kind; a click downloads it (opens its link).
fn file_card<'a>(name: &str, kind: &str, url: String) -> Element<'a, Message> {
    let name = if name.trim().is_empty() { "File" } else { name };
    let kind = kind
        .rsplit('/')
        .next()
        .filter(|k| !k.is_empty())
        .map_or("File".to_string(), |k| k.to_uppercase());
    tip(
        button(
            row![
                icon(Icon::File, 18.0, theme::t().muted),
                column![
                    text(name.to_string()).size(theme::TEXT).font(theme::MEDIUM),
                    text(kind).size(theme::TEXT_XS).color(theme::t().subtle),
                ]
                .spacing(1)
                .width(Length::Shrink),
                icon(Icon::Download, 15.0, theme::t().subtle),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 12])
        .style(theme::outline)
        .on_press(Message::OpenUrl(url)),
        "Download",
        Position::Top,
    )
}

/// Which attachment's menu is open: the same file can show twice (a thread's parent in its
/// panel, a GIF posted again), and only the one clicked opens.
pub(crate) fn menu_key(pane: &ChatPane, message: i64, echo: bool, slot: usize) -> String {
    format!("{:?}:{echo}:{message}:{slot}", pane.window)
}

/// An attachment whose right click opens its menu, where it was clicked: Copy and Download.
fn with_menu<'a>(
    m: &'a Main,
    key: String,
    attachment: impl Into<Element<'a, Message>>,
    file: crate::attachment::File,
) -> Element<'a, Message> {
    use crate::attachment::Action;
    let open = m.attachment_menu.as_deref() == Some(key.as_str());
    let anchor = mouse_area(attachment).on_right_press(Message::AttachmentMenu(Some(key)));
    let panel = open.then(|| {
        let item = |glyph: Icon, label: &'static str, action: Action| -> Element<'a, Message> {
            button(
                row![
                    icon(glyph, 14.0, theme::t().muted),
                    text(label).size(theme::TEXT_SM).width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([6, 8])
            .style(theme::row(false))
            .on_press(Message::Attachment(action, file.clone()))
            .into()
        };
        let mut items = column![].spacing(2);
        // A page cannot put a file on the clipboard; its Download opens the file in a new tab.
        if !cfg!(target_arch = "wasm32") {
            items = items.push(item(Icon::Copy, "Copy", Action::Copy));
        }
        container(items.push(item(Icon::Download, "Download", Action::Download)))
            .padding(4)
            .style(theme::popover(1.0))
            .into()
    });
    crate::ui::popup::popup(anchor, panel, Message::AttachmentMenu(None))
        .width(170.0)
        .at_cursor()
        .into()
}

/// Where a picture will show while it loads, with its file name.
fn photo_placeholder<'a>(name: &str) -> Element<'a, Message> {
    container(
        row![
            icon(Icon::File, 16.0, theme::t().subtle),
            text(
                if name.trim().is_empty() {
                    "Picture"
                } else {
                    name
                }
                .to_string()
            )
            .size(theme::TEXT_SM)
            .color(theme::t().subtle),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([10, 12])
    .style(theme::panel)
    .into()
}

/// `moving`: an animated GIF plays; otherwise it shows its first frame.
fn photo<'a>(images: &'a Images, url: &str, moving: bool) -> Option<Element<'a, Message>> {
    let img = images.get(url, PHOTO)?;
    let handle = if moving {
        images.moving(img)
    } else {
        &img.handle
    };
    let (w, h) = img.size();
    // Tall pictures are limited by height, wide ones by width.
    let w = (w as f32)
        .min(360.0)
        .min(w as f32 * 280.0 / h.max(1) as f32);
    let picture = mouse_area(image(handle.clone()).width(w))
        .on_press(Message::OpenPhoto(url.to_string()))
        .interaction(iced::mouse::Interaction::Pointer);
    Some(container(picture).padding([4, 0]).into())
}

fn is_original(img: &Loaded) -> bool {
    let (w, h) = img.size();
    w < PHOTO_BOX.0 && h < PHOTO_BOX.1
}

/// Animations skip [`PHOTO_FULL`]: frames that large keep only one or two within the frame
/// budget, so the chat copy plays scaled up instead.
pub(crate) fn wants_full(images: &Images, url: &str) -> bool {
    // An unsent file shows no chat copy first: until one tells, it may be a GIF.
    !images.failed(url, PHOTO)
        && images
            .get(url, PHOTO)
            .map_or(!composer::is_pending(url), |i| {
                !i.was_animated() && !is_original(i)
            })
}

/// A picture or a video the viewer steps through with the arrow keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    /// As the chat shows it (authorized when it is a chat file).
    pub url: String,
    /// A video's name and the extension the system's player opens it with.
    pub video: Option<(String, &'static str)>,
    /// Its name and type as sent (empty when not known), for its menu's Copy and Download.
    pub name: String,
    pub mime: String,
}

/// The pictures and videos of a conversation (or of the thread the viewer was opened from),
/// oldest first, with the link the viewer shows `current` by.
pub fn media(app: &App, pane: &ChatPane, current: &str) -> Vec<Media> {
    let engine = app.backend.chat();
    let authorized = |url: String| {
        engine
            .as_ref()
            .map_or(url.clone(), |e| e.authorized_file_url(&url))
    };
    let of = |rows: &[MessageRow]| {
        let mut list = Vec::new();
        for msg in rows {
            if let Some(url) = image_url(msg).filter(|_| !is_pdf(msg)) {
                list.push(Media {
                    url: authorized(url),
                    video: None,
                    name: msg.file_name.clone(),
                    mime: msg.file_type.clone(),
                });
            } else if let Some(url) = crate::video_preview::video_url(msg) {
                list.push(Media {
                    url: authorized(url),
                    video: Some((
                        msg.file_name.clone(),
                        crate::video_preview::player_extension(&msg.file_name, &msg.file_type),
                    )),
                    name: msg.file_name.clone(),
                    mime: msg.file_type.clone(),
                });
            }
            list.extend(
                markdown::parse(&msg.text)
                    .images
                    .into_iter()
                    .map(|url| Media {
                        name: crate::attachment::name_in_link(&url),
                        url,
                        video: None,
                        mime: String::new(),
                    }),
            );
        }
        // The viewer knows its item by link alone: a link shown twice is one item, or stepping
        // from its first copy would land on itself.
        let mut seen = std::collections::HashSet::new();
        list.retain(|x: &Media| seen.insert(x.url.clone()));
        list
    };
    let list = of(&pane.messages);
    if list.iter().any(|x| x.url == current) {
        return list;
    }
    pane.thread
        .as_ref()
        .map(|t| of(&t.messages))
        .filter(|l| l.iter().any(|x| x.url == current))
        .unwrap_or(list)
}

/// The item `by` steps (−1 older, +1 newer) from `current`, if there is one.
pub fn step_media(list: &[Media], current: &str, by: i32) -> Option<Media> {
    let at = list.iter().position(|x| x.url == current)?;
    let to = at.checked_add_signed(by as isize)?;
    list.get(to).cloned()
}

pub fn photo_viewer<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    url: &'a str,
) -> Element<'a, Message> {
    use iced::ContentFit::{Contain, ScaleDown};
    let list = media(app, pane, url);
    let at = list.iter().position(|x| x.url == url);
    let video = at.and_then(|i| list[i].video.clone());
    let pending = composer::is_pending(url);
    let file = match at {
        Some(i) => crate::attachment::File {
            url: url.to_string(),
            name: list[i].name.clone(),
            mime: list[i].mime.clone(),
        },
        None => {
            let attached = pending
                .then(|| {
                    pane.composer
                        .files
                        .iter()
                        .find(|f| f.preview.as_deref() == Some(url))
                })
                .flatten();
            crate::attachment::File {
                url: url.to_string(),
                name: attached
                    .map_or_else(|| crate::attachment::name_in_link(url), |f| f.name.clone()),
                mime: attached.map(|f| f.mime_type.clone()).unwrap_or_default(),
            }
        }
    };
    // A page's Download opens the link, and a file not sent yet has none.
    let with_menu = !(pending && cfg!(target_arch = "wasm32"));
    let menu = move |shown: Element<'a, Message>, file: crate::attachment::File| {
        if with_menu {
            self::with_menu(m, VIEWER_MENU.to_string(), shown, file)
        } else {
            shown
        }
    };
    let picture: Element<'a, Message> = if let Some((name, ext)) = video {
        menu(video_still(app, url, name, ext), file)
    } else {
        let full = app.images.get(url, PHOTO_FULL);
        let stand_in = app.images.get(url, PHOTO);
        // While the full-size copy loads, the chat's smaller one is not blown up to the
        // window in its place: the picture would open huge and then shrink to its own size.
        let img = if wants_full(&app.images, url) && !app.images.failed(url, PHOTO_FULL) {
            full
        } else {
            full.or(stand_in)
        };
        let fit = if full.is_some() || img.is_some_and(is_original) {
            ScaleDown
        } else {
            Contain
        };
        match img {
            // Sized to the fitted picture, so a right click beside it does not open its menu.
            Some(img) => {
                let handle = app.images.moving(img).clone();
                let (w, h) = img.size();
                let (w, h) = (w.max(1) as f32, h.max(1) as f32);
                iced::widget::responsive(move |room| {
                    let mut scale = (room.width / w).min(room.height / h);
                    if fit == ScaleDown {
                        scale = scale.min(1.0);
                    }
                    let picture = image(handle.clone())
                        .content_fit(iced::ContentFit::Fill)
                        .width(w * scale)
                        .height(h * scale);
                    container(menu(picture.into(), file.clone()))
                        .center(Length::Fill)
                        .into()
                })
                .into()
            }
            None if app.images.failed(url, PHOTO) => text("Could not load the picture")
                .color(theme::t().muted)
                .into(),
            None if stand_in.is_some() => Space::new().into(),
            None => text("Loading…").color(theme::t().muted).into(),
        }
    };
    let step = |glyph: Icon, by: i32, hint: &'a str| -> Element<'a, Message> {
        let enabled = at.is_some_and(|i| {
            i.checked_add_signed(by as isize)
                .is_some_and(|j| j < list.len())
        });
        if !enabled {
            return Space::new().width(42).into();
        }
        // Each arrow on its own: the row spans the picture, and a video's play button sits
        // under it.
        opaque(tip(
            button(icon(glyph, 18.0, theme::t().foreground))
                .padding(10)
                .style(theme::floating_button(false))
                .on_press(Message::PhotoStep(by)),
            hint,
            Position::Top,
        ))
    };
    let arrows = (list.len() > 1).then(|| {
        container(row![
            step(Icon::ArrowLeft, -1, "Previous (←)"),
            Space::new().width(Length::Fill),
            step(Icon::ArrowRight, 1, "Next (→)"),
        ])
        .center_y(Length::Fill)
        .padding([0, 12])
    });
    let mut layers = stack![
        mouse_area(
            container(picture)
                .center(Length::Fill)
                .padding(48)
                .style(theme::scrim(1.0)),
        )
        // Not `None`: the map and chat under it would still get the wheel and hover.
        .interaction(iced::mouse::Interaction::Idle)
        .on_press(Message::ClosePhoto),
    ];
    if let Some(arrows) = arrows {
        layers = layers.push(arrows);
    }
    let mut tools = row![].spacing(2).align_y(Alignment::Center);
    if let (Some(i), true) = (at, list.len() > 1) {
        tools = tools.push(
            container(
                text(format!("{} / {}", i + 1, list.len()))
                    .size(theme::TEXT_SM)
                    .color(theme::t().muted),
            )
            .padding([0, 8]),
        );
    }
    if !pending {
        tools = tools.push(tip(
            button(icon(Icon::Download, 16.0, theme::t().foreground))
                .padding(8)
                .style(theme::floating_button(false))
                .on_press(Message::OpenUrl(url.to_string())),
            "Open in browser",
            Position::Bottom,
        ));
    }
    tools = tools.push(tip(
        button(icon(Icon::X, 16.0, theme::t().foreground))
            .padding(8)
            .style(theme::floating_button(false))
            .on_press(Message::ClosePhoto),
        "Close (Esc)",
        Position::Bottom,
    ));
    layers
        .push(
            container(opaque(container(tools).padding(3).style(theme::floating)))
                .width(Length::Fill)
                .align_x(Alignment::End)
                .padding(12),
        )
        .into()
}

/// Only one viewer can be open across all windows.
pub(crate) const VIEWER_MENU: &str = "viewer";

/// A video in the viewer: its first frame, as large as the window allows, and a click plays
/// it in the system's player.
fn video_still<'a>(
    app: &'a App,
    url: &'a str,
    name: String,
    ext: &'static str,
) -> Element<'a, Message> {
    let play = container(icon(Icon::Play, 28.0, iced::Color::WHITE))
        .padding(18)
        .style(theme::pill(
            iced::Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            iced::Color::WHITE,
        ));
    let still: Element<'a, Message> = match app.images.get(url, crate::video_preview::FRAME) {
        Some(img) => {
            let (w, h) = img.size();
            container(stack![
                image(img.handle.clone())
                    .content_fit(iced::ContentFit::Contain)
                    .width(Length::Fill)
                    .height(Length::Fill),
                container(play).center(Length::Fill),
            ])
            .max_width(w as f32 * 2.0)
            .max_height(h as f32 * 2.0)
            .into()
        }
        None => container(play).center(Length::Fill).into(),
    };
    mouse_area(still)
        .interaction(iced::mouse::Interaction::Pointer)
        .on_press(Message::PlayVideo {
            url: url.to_string(),
            name,
            ext,
        })
        .into()
}

/// GIFs play in the newest messages of the conversation and of the open thread, and only while
/// that list is scrolled to its newest edge: the GIF tick redraws everything 25 times a second,
/// and the view does not know which rows are in sight, only how far the list is scrolled.
const MOVING_ROWS: usize = 10;
/// Scrolled less than this from the newest message still counts as at the newest edge.
const NEWEST_EDGE: f32 = 48.0;

/// Whether a list anchored to the bottom is scrolled away from its newest messages.
fn reading_older(v: iced::widget::scrollable::Viewport) -> bool {
    v.absolute_offset().y > NEWEST_EDGE
}

fn moving(pane: &ChatPane, msg: &MessageRow) -> bool {
    let newest = |rows: &[MessageRow], older: bool| {
        !older
            && rows
                .iter()
                .rev()
                .take(MOVING_ROWS)
                .any(|r| std::ptr::eq(r, msg))
    };
    // An inline thread scrolls with the conversation it sits in; the side panel has its own.
    newest(&pane.messages, pane.reading_older)
        || pane.thread.as_ref().is_some_and(|t| {
            let older = match t.mode {
                crate::chat_state::ThreadMode::Inline => pane.reading_older,
                crate::chat_state::ThreadMode::Panel => t.reading_older,
            };
            newest(&t.messages, older)
        })
}

#[allow(clippy::too_many_arguments)]
fn message<'a>(
    app: &'a App,
    m: &'a Main,
    pane: &'a ChatPane,
    msg: &'a MessageRow,
    grouped: bool,
    in_channel: bool,
    covered: bool,
    // The thread panel's copy of its parent: its attachments' menus are its own.
    echo: bool,
) -> Element<'a, Message> {
    let mine = msg.sender_id == m.self_id;
    // Not yours: the map opens your own card only on a click. Left of the message, not over it.
    let person = |anchor: Element<'a, Message>, part: &str| -> Element<'a, Message> {
        if mine {
            return anchor;
        }
        let key = format!(
            "msg:{:?}:{}:{}:{}:{part}",
            pane.window,
            pane.open.as_deref().unwrap_or_default(),
            msg.id,
            echo
        );
        crate::ui::office::chat_person(app, m, anchor, key, &msg.sender_id, Side::Left)
    };
    let mut body = column![].spacing(4).width(Length::Fill);
    if !grouped {
        let mut head = row![
            person(
                sel::heading(&msg.sender_name, theme::chat_text() - 1.0).into(),
                "name"
            ),
            sel::subtle(clock(msg.created_at)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        match msg.state {
            MessageState::Pending => head = head.push(sel::subtle("Sending…")),
            MessageState::Failed => {
                head = head.push(selectable(
                    "Not sent",
                    theme::TEXT_XS,
                    theme::t().destructive,
                ))
            }
            MessageState::Sent => {}
        }
        // Wraps: in a narrow pane a large name moves the time and state below, not out of sight.
        body = body.push(head.wrap());
    }
    let editing = pane.edit.as_ref().filter(|e| e.id == msg.id);
    let caption = composer::caption(&msg.text, &msg.file_url, &msg.file_name);
    if let Some(e) = editing {
        body = body.push(inline_editor(e, pane.ids.edit.clone()));
    } else if !caption.trim().is_empty() {
        let color = if msg.state == MessageState::Sent {
            theme::t().foreground
        } else {
            theme::t().muted
        };
        let mut spans = spans(app, caption);
        if msg.edited() {
            spans.push(Span::new(" (edited)".to_string()).color(theme::t().muted));
        }
        // Selectable with the mouse (and ⌘C, ⌘A), links still open on a click.
        body = body.push(
            iced_selection::text::Rich::with_spans(spans)
                .size(theme::chat_text())
                .line_height(1.5)
                .style(move |_| iced_selection::text::Style {
                    color: Some(color),
                    selection: theme::alpha(theme::t().primary, 0.35),
                })
                .on_link_click(Message::OpenUrl),
        );
    }
    let engine = app.backend.chat();
    let menu_key = |slot: usize| menu_key(pane, msg.id, echo, slot);
    let file = |url: &str| crate::attachment::File {
        url: url.to_string(),
        name: msg.file_name.clone(),
        mime: msg.file_type.clone(),
    };
    if let Some(url) = image_url(msg) {
        let url = engine
            .as_ref()
            .map_or(url.clone(), |e| e.authorized_file_url(&url));
        if is_pdf(msg) {
            let mut pdf = column![].spacing(4);
            if let Some(p) = photo(&app.images, &url, false) {
                pdf = pdf.push(p);
            }
            pdf = pdf.push(file_card(&msg.file_name, &msg.file_type, url.clone()));
            body = body.push(with_menu(m, menu_key(0), pdf, file(&url)));
        } else if let Some(p) = photo(&app.images, &url, moving(pane, msg)) {
            body = body.push(with_menu(m, menu_key(0), p, file(&url)));
        } else if app.images.failed(&url, PHOTO) {
            // A picture Kumo cannot show (a format it does not read): the file, to download.
            let card = file_card(&msg.file_name, &msg.file_type, url.clone());
            body = body.push(with_menu(m, menu_key(0), card, file(&url)));
        } else {
            body = body.push(photo_placeholder(&msg.file_name));
        }
    } else if let Some(url) = crate::video_preview::video_url(msg) {
        let url = engine
            .as_ref()
            .map_or(url.clone(), |e| e.authorized_file_url(&url));
        // The preview alone, as the official app shows a video: no file name.
        let preview = crate::video_preview::view(&app.images, &url, msg);
        body = body.push(with_menu(m, menu_key(0), preview, file(&url)));
    } else if !msg.file_url.is_empty() {
        let url = engine.as_ref().map_or(msg.file_url.clone(), |e| {
            e.authorized_file_url(&msg.file_url)
        });
        let card = file_card(&msg.file_name, &msg.file_type, url.clone());
        body = body.push(with_menu(m, menu_key(0), card, file(&url)));
    }
    for (i, url) in markdown::parse(&msg.text).images.into_iter().enumerate() {
        if let Some(p) = photo(&app.images, &url, moving(pane, msg)) {
            let linked = crate::attachment::File {
                name: crate::attachment::name_in_link(&url),
                url,
                mime: String::new(),
            };
            body = body.push(with_menu(m, menu_key(i + 1), p, linked));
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
            let chip = button(
                row![
                    text(&r.key).size(17).font(theme::EMOJI),
                    text(r.user_ids.len().to_string())
                        .size(theme::TEXT_XS)
                        .font(theme::MEDIUM)
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([1, 8])
            .style(theme::reaction(me))
            .on_press(Message::React(msg.id, r.key.clone()));
            tooltip(
                chip,
                container(text(&r.key).size(REACTION_ZOOM).font(theme::EMOJI))
                    .padding([6, 10])
                    .style(theme::popover(1.0)),
                Position::Top,
            )
            .gap(6)
            .delay(REACTION_ZOOM_DELAY)
            .into()
        }))
        .spacing(4)
        .align_y(Alignment::Center)
        .push(tip(
            button(icon(Icon::SmilePlus, 14.0, theme::t().muted))
                .padding([5, 8])
                .style(theme::reaction_add)
                .on_press(Message::ToggleReactionPicker(msg.id)),
            "Add reaction",
            Position::Top,
        ))
        .wrap()
        .vertical_spacing(4);
        body = body.push(chips);
    }
    let expanded = pane.thread.as_ref().is_some_and(|t| t.is_inline(msg.id));
    if in_channel && msg.reply_count > 0 {
        let label = match (expanded, msg.reply_count) {
            (true, _) => "Hide replies".to_string(),
            (false, 1) => "1 reply".to_string(),
            (false, n) => format!("{n} replies"),
        };
        body = body.push(
            button(
                row![
                    icon(
                        if expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::Reply
                        },
                        13.0,
                        theme::t().primary_hover
                    ),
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
        container(if pane.hovered_message == Some(msg.id) {
            // Not selectable: shown only under the pointer, it would come and go in a drag's selection.
            Element::from(subtle(clock(msg.created_at)).size(10))
        } else {
            Space::new().into()
        })
        .width(32)
        .center_x(32)
        .padding([3, 0])
        .into()
    } else {
        person(
            avatar(&app.images, &msg.sender_avatar, &msg.sender_name, 32.0),
            "picture",
        )
    };
    let line = row![left, body].spacing(12);
    let picking = pane
        .reaction_picker
        .as_ref()
        .is_some_and(|p| p.message_id == msg.id);
    // Nothing under a dialog is hovered; a message being edited has its own controls.
    let hovered = (pane.hovered_message == Some(msg.id) || picking)
        && msg.state == MessageState::Sent
        && editing.is_none()
        && !m.pane_covered(pane);
    let content = container(line)
        .padding([if grouped { 2 } else { 8 }, 10])
        .width(Length::Fill);
    let content = if hovered {
        content.style(theme::hovered_row)
    } else {
        content
    };
    let content = mouse_area(content)
        .on_enter(Message::Hover(msg.id))
        .on_exit(Message::Unhover(msg.id));
    // The row keeps one shape, hovered or not: a menu open on one of its attachments keeps
    // where it was clicked when the pointer moves onto the menu and the row loses its hover.
    if !hovered || covered {
        return stack![content, Space::new()].into();
    }
    // Idle, not None: the rows under its gaps (the one above, too) must not see the pointer.
    let toolbar = mouse_area(toolbar(
        app.settings.quick_reactions(),
        msg,
        mine,
        in_channel,
        picking,
        pane.window.is_none(),
    ))
    .interaction(mouse::Interaction::Idle)
    .on_enter(Message::ToolbarHover(msg.id, true))
    .on_exit(Message::ToolbarHover(msg.id, false));
    // The actions float over the row's top right corner, lifted onto its top edge (kept inside
    // the list's viewport): the row's text never moves.
    let toolbar = float(toolbar).translate(|bounds, viewport| {
        Vector::new(0.0, (viewport.y - bounds.y).clamp(-TOOLBAR_LIFT, -0.5))
    });
    stack![
        content,
        container(toolbar)
            .align_right(Length::Fill)
            .padding(iced::Padding {
                right: 10.0,
                ..iced::Padding::ZERO
            })
    ]
    .into()
}

/// What a row of a message list shows, as its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Row {
    Replies,
    Older,
    Day(i64),
    Message(i64),
    Thread(i64),
    End,
}

/// How far the hover toolbar rises above its row.
const TOOLBAR_LIFT: f32 = 14.0;

/// A message's hover actions: the quick reactions (Settings → Chat), any emoji, the thread,
/// copying its text, edit and delete.
fn toolbar<'a>(
    quick: [String; crate::settings::QUICK_REACTIONS.len()],
    msg: &MessageRow,
    mine: bool,
    in_channel: bool,
    picking: bool,
    side_panel: bool,
) -> Element<'a, Message> {
    let mut tools = row(quick.into_iter().map(|e| {
        tip(
            button(text(e.clone()).size(14).font(theme::EMOJI))
                .padding([3, 6])
                .style(theme::ghost)
                .on_press(Message::React(msg.id, e)),
            "React",
            Position::Top,
        )
    }))
    .spacing(0)
    .align_y(Alignment::Center);
    tools = tools.push(tool(
        Icon::SmilePlus,
        "Add reaction",
        Message::ToggleReactionPicker(msg.id),
        false,
        picking,
    ));
    if in_channel {
        tools = tools.push(tool(
            Icon::MessageSquareText,
            "Reply in thread",
            Message::OpenThread(msg.id),
            false,
            false,
        ));
        if side_panel {
            tools = tools.push(tool(
                Icon::PanelRight,
                "Open thread in side panel",
                Message::OpenThreadPanel(msg.id),
                false,
                false,
            ));
        }
    }
    if !msg.text.trim().is_empty() {
        tools = tools.push(tool(
            Icon::Copy,
            "Copy text",
            Message::CopyText(msg.text.clone()),
            false,
            false,
        ));
    }
    if mine && in_channel && composer::editable(&msg.file_url) {
        tools = tools.push(tool(
            Icon::Pencil,
            "Edit",
            Message::Edit(msg.id),
            false,
            false,
        ));
    }
    if mine && in_channel {
        tools = tools.push(tool(
            Icon::TrashTwo,
            "Delete",
            Message::AskDelete(msg.id),
            true,
            false,
        ));
    }
    container(tools)
        .padding(2)
        .style(theme::popover(1.0))
        .into()
}

fn tool<'a>(
    glyph: Icon,
    hint: &'a str,
    msg: Message,
    danger: bool,
    active: bool,
) -> Element<'a, Message> {
    let color = if active {
        theme::t().primary_hover
    } else {
        theme::t().muted
    };
    tip(
        button(
            container(icon(glyph, 15.0, color))
                .center_x(28)
                .center_y(26),
        )
        .padding(0)
        .style(if danger {
            theme::ghost_danger
        } else {
            theme::ghost
        })
        .on_press(msg),
        hint,
        Position::Top,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_steps_through_a_conversations_media() {
        let item = |url: &str, video: bool| Media {
            url: url.into(),
            video: video.then(|| ("clip.mp4".to_string(), "mp4")),
            name: String::new(),
            mime: String::new(),
        };
        let list = [item("a", false), item("b", true), item("c", false)];
        assert_eq!(step_media(&list, "b", 1), Some(item("c", false)));
        assert_eq!(step_media(&list, "b", -1), Some(item("a", false)));
        assert_eq!(step_media(&list, "a", -1), None);
        assert_eq!(step_media(&list, "c", 1), None);
        assert_eq!(step_media(&list, "gone", 1), None);
    }
}
