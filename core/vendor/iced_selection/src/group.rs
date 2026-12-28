//! Kumo: a drag that starts in one selectable text of a [`Group`] goes on into the others, and
//! ⌘C copies them all in reading order.
use std::cell::RefCell;

use iced_widget::graphics::text::Paragraph;

use iced_widget::core::{
    Clipboard, Element, Event, Layout, Length, Point, Rectangle, Shell, Size,
    Vector, Widget, clipboard, keyboard, layout, mouse, overlay, renderer,
    touch,
    widget::{Operation, Tree, tree},
};

use crate::selection::{Selection, SelectionEnd};

#[derive(Default)]
struct Shared {
    /// The bounds of the text a drag started in, while the drag lasts.
    anchor: Option<Rectangle>,
    /// What ⌘C collects from each text with a selection, in tree order (reading order).
    copied: Vec<(Rectangle, String)>,
    /// Texts with a selection, counted during this update.
    selected: usize,
    /// More than one text had a selection after the last update: the keys that move one text's
    /// selection (⇧ arrows, ⇧Home/End, ⌘A) would act on each of them separately.
    multi: bool,
}

#[derive(Default)]
struct State {
    anchor: Option<Rectangle>,
    multi: bool,
}

thread_local! {
    /// The group whose content is being updated, if any.
    static ACTIVE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> Option<T> {
    ACTIVE.with_borrow_mut(|a| a.as_mut().map(f))
}

/// The text at `bounds` is where the drag is; called again on each event, as layout can move.
pub(crate) fn anchor_at(bounds: Rectangle) {
    let _ = with(|s| s.anchor = Some(bounds));
}

pub(crate) fn anchor() -> Option<Rectangle> {
    with(|s| s.anchor).flatten()
}

/// Collects a text's selection for ⌘C; `false` outside a group, where the text copies itself.
pub(crate) fn copy(bounds: Rectangle, text: String) -> bool {
    with(|s| s.copied.push((bounds, text))).is_some()
}

pub(crate) fn count(selected: bool) {
    if selected {
        let _ = with(|s| s.selected += 1);
    }
}

pub(crate) fn multi() -> bool {
    with(|s| s.multi).unwrap_or(false)
}

/// What a text that is not the anchor selects of itself.
enum Part {
    None,
    All,
    /// From its start to the point.
    UpTo(Point),
    /// From the point to its end.
    From(Point),
}

fn same_row(a: Rectangle, b: Rectangle) -> bool {
    a.y < b.y + b.height && b.y < a.y + a.height
}

fn part(bounds: Rectangle, anchor: Rectangle, cursor: Point) -> Part {
    let first = if same_row(bounds, anchor) {
        bounds.x < anchor.x
    } else {
        bounds.y < anchor.y
    };
    // On the anchor's row the texts differ in height (a name and its smaller time): within the
    // row's band, x decides, or a drag along the band's edge would skip the shorter ones.
    let (before, after, inside) = if same_row(bounds, anchor)
        && cursor.y >= bounds.y.min(anchor.y)
        && cursor.y <= (bounds.y + bounds.height).max(anchor.y + anchor.height)
    {
        (
            cursor.x < bounds.x,
            cursor.x > bounds.x + bounds.width,
            Point::new(
                cursor.x,
                cursor.y.clamp(bounds.y, bounds.y + bounds.height),
            ),
        )
    } else {
        (cursor.y < bounds.y, cursor.y > bounds.y + bounds.height, cursor)
    };
    match (first, before, after) {
        (true, true, _) | (false, _, true) => Part::All,
        (true, _, true) | (false, true, _) => Part::None,
        (true, ..) => Part::From(inside),
        (false, ..) => Part::UpTo(inside),
    }
}

/// The selection of the text at `bounds` that a drag from `anchor` to `cursor` passes over; `at`
/// gives the place of a point in the text.
pub(crate) fn passed(
    bounds: Rectangle,
    anchor: Rectangle,
    cursor: Point,
    paragraph: &Paragraph,
    at: impl Fn(Point) -> SelectionEnd,
) -> Selection {
    let mut selection = Selection::default();
    if paragraph.buffer().lines.is_empty() {
        return selection;
    }
    let all = || {
        let mut all = Selection::default();
        all.select_all(paragraph);
        all
    };
    match part(bounds, anchor, cursor) {
        Part::None => {}
        Part::All => selection = all(),
        Part::UpTo(p) => selection.select_range(SelectionEnd::default(), at(p)),
        Part::From(p) => selection.select_range(at(p), all().end),
    }
    selection
}

/// Puts the outer group (or none) back when a group's update ends, even by a panic.
struct Restore(Option<Option<Shared>>);

impl Restore {
    fn finish(mut self) -> Shared {
        ACTIVE
            .replace(self.0.take().flatten())
            .unwrap_or_default()
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if let Some(outer) = self.0.take() {
            ACTIVE.set(outer);
        }
    }
}

/// Shares one selection among the selectable texts in its content.
pub struct Group<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
}

/// A [`Group`] around `content`.
pub fn group<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
) -> Group<'a, Message, Theme, Renderer> {
    Group {
        content: content.into(),
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Group<'_, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let pressed = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                | Event::Touch(touch::Event::FingerPressed { .. })
        );
        let released = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                | Event::Touch(
                    touch::Event::FingerLifted { .. }
                        | touch::Event::FingerLost { .. }
                )
        );
        let escape = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            })
        );
        let state = tree.state.downcast_mut::<State>();
        let shared = Shared {
            // A new press starts a new drag, if it lands on a text.
            anchor: state.anchor.filter(|_| !pressed),
            copied: Vec::new(),
            selected: 0,
            multi: state.multi,
        };
        let restore = Restore(Some(ACTIVE.replace(Some(shared))));
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let shared = restore.finish();
        let state = tree.state.downcast_mut::<State>();
        state.anchor = shared.anchor.filter(|_| !released && !escape);
        state.multi = shared.selected > 1;

        if !shared.copied.is_empty() {
            let mut text = String::new();
            let mut last: Option<Rectangle> = None;
            for (bounds, piece) in shared.copied {
                if let Some(l) = last {
                    // A name and its time stay on one line.
                    text.push(if same_row(l, bounds) { ' ' } else { '\n' });
                }
                text.push_str(&piece);
                last = Some(bounds);
            }
            clipboard.write(clipboard::Kind::Standard, text);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Group<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: 'a + renderer::Renderer,
{
    fn from(group: Group<'a, Message, Theme, Renderer>) -> Self {
        Element::new(group)
    }
}
