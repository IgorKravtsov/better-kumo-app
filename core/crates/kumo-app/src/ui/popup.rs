//! A dropdown: a control with a panel that floats under it, over everything else, as a pick
//! list's menu does, so opening it moves nothing. A click outside both, or Escape, asks to
//! close it.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay, renderer};
use iced::keyboard::{self, key::Named};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse};

/// Room kept between the panel and the window's edge.
const MARGIN: f32 = 8.0;

/// Where the anchor was last right-clicked, from its top left corner.
type ClickedAt = Option<Vector>;

pub struct Popup<'a, Message> {
    anchor: Element<'a, Message>,
    panel: Option<Element<'a, Message>>,
    on_dismiss: Message,
    width: Option<f32>,
    max_height: f32,
    gap: f32,
    at_cursor: bool,
    beside: Option<Side>,
    reach: f32,
}

/// The side of the anchor a card beside it prefers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// `anchor` with `panel` (when open) floating under it; `on_dismiss` is published for a click
/// outside both or Escape.
pub fn popup<'a, Message>(
    anchor: impl Into<Element<'a, Message>>,
    panel: Option<Element<'a, Message>>,
    on_dismiss: Message,
) -> Popup<'a, Message> {
    Popup {
        anchor: anchor.into(),
        panel,
        on_dismiss,
        width: None,
        max_height: 320.0,
        gap: 4.0,
        at_cursor: false,
        beside: None,
        reach: 0.0,
    }
}

impl<Message> Popup<'_, Message> {
    /// The panel's width (by default the anchor's).
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// A context menu: the panel opens where the anchor was last right-clicked, not under it.
    pub fn at_cursor(mut self) -> Self {
        self.at_cursor = true;
        self.gap = 2.0;
        self
    }

    /// A card: the panel opens beside the anchor, on `side` where it fits, level with its top.
    /// It opened by itself, so Escape closes it and still does what it does under it.
    pub fn beside(mut self, side: Side) -> Self {
        self.beside = Some(side);
        self.gap = 8.0;
        self
    }

    /// A card this much farther out on its side, clear of what lies beside the anchor there.
    pub fn reach(mut self, reach: f32) -> Self {
        self.reach = reach;
        self
    }

    /// The tallest the panel gets where there is room.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = height;
        self
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Popup<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ClickedAt>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(None::<Vector>)
    }

    fn children(&self) -> Vec<Tree> {
        std::iter::once(&self.anchor)
            .chain(&self.panel)
            .map(Tree::new)
            .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        // A closed menu forgets its click: rows shifting in a list must not hand it to another.
        if self.panel.is_none() {
            *tree.state.downcast_mut::<ClickedAt>() = None;
        }
        let children: Vec<&Element<'_, Message>> =
            std::iter::once(&self.anchor).chain(&self.panel).collect();
        tree.diff_children(&children);
    }

    fn size(&self) -> Size<Length> {
        self.anchor.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.anchor.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.anchor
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
        self.anchor
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        if self.at_cursor
            && let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event
            && let Some(at) = cursor.position_in(layout.bounds())
        {
            *tree.state.downcast_mut::<ClickedAt>() = Some(Vector::new(at.x, at.y));
        }
        self.anchor.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.anchor.as_widget().mouse_interaction(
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
        self.anchor.as_widget().draw(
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
        let mut anchor = layout.bounds() + translation;
        if self.at_cursor
            && let Some(at) = *tree.state.downcast_ref::<ClickedAt>()
        {
            anchor = Rectangle::new(anchor.position() + at, Size::ZERO);
        }
        let (first, rest) = tree.children.split_first_mut()?;
        match (&mut self.panel, rest.first_mut()) {
            (Some(panel), Some(panel_tree)) => Some(overlay::Element::new(Box::new(Panel {
                anchor,
                panel,
                tree: panel_tree,
                on_dismiss: self.on_dismiss.clone(),
                width: self.width.unwrap_or(anchor.width),
                max_height: self.max_height,
                gap: self.gap,
                at_cursor: self.at_cursor,
                beside: self.beside,
                reach: self.reach,
            }))),
            _ => {
                self.anchor
                    .as_widget_mut()
                    .overlay(first, layout, renderer, viewport, translation)
            }
        }
    }
}

struct Panel<'a, 'b, Message> {
    anchor: Rectangle,
    panel: &'b mut Element<'a, Message>,
    tree: &'b mut Tree,
    on_dismiss: Message,
    width: f32,
    max_height: f32,
    gap: f32,
    at_cursor: bool,
    beside: Option<Side>,
    reach: f32,
}

/// `anchor` stretched `reach` toward `side`: only the card's placement beside it uses this, so the
/// fallback under it and a click outside still go by the anchor itself.
fn reached(anchor: Rectangle, side: Side, reach: f32) -> Rectangle {
    match side {
        Side::Left => Rectangle {
            x: anchor.x - reach,
            width: anchor.width + reach,
            ..anchor
        },
        Side::Right => Rectangle {
            width: anchor.width + reach,
            ..anchor
        },
    }
}

/// A panel beside the anchor: its left edge and the tallest it may be; `None` when neither
/// side has room.
fn place_beside(
    side: Side,
    anchor: Rectangle,
    window: Size,
    width: f32,
    max_height: f32,
    gap: f32,
) -> Option<(f32, f32)> {
    let right = anchor.x + anchor.width + gap;
    let left = anchor.x - gap - width;
    let fits_right = right + width + MARGIN <= window.width;
    let fits_left = left >= MARGIN;
    let x = match side {
        Side::Right if fits_right => right,
        Side::Left if fits_left => left,
        _ if fits_right => right,
        _ if fits_left => left,
        _ => return None,
    };
    Some((x, max_height.min(window.height - 2.0 * MARGIN).max(0.0)))
}

/// Where the panel goes: under the anchor, or over it when there is more room there; inside
/// the window. Returns its top left corner and the tallest it may be.
fn place(anchor: Rectangle, window: Size, width: f32, max_height: f32, gap: f32) -> (Point, f32) {
    let below = window.height - (anchor.y + anchor.height + gap) - MARGIN;
    let above = anchor.y - gap - MARGIN;
    let x = anchor
        .x
        .min(window.width - width - MARGIN)
        .max(MARGIN.min(anchor.x));
    if below >= max_height.min(200.0) || below >= above {
        (
            Point::new(x, anchor.y + anchor.height + gap),
            below.clamp(0.0, max_height),
        )
    } else {
        let height = above.clamp(0.0, max_height);
        (Point::new(x, anchor.y - gap - height), height)
    }
}

impl<Message: Clone> overlay::Overlay<Message, Theme, Renderer> for Panel<'_, '_, Message> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        if let Some(side) = self.beside
            && let Some((x, height)) = place_beside(
                side,
                reached(self.anchor, side, self.reach),
                bounds,
                self.width,
                self.max_height,
                self.gap,
            )
        {
            let limits =
                layout::Limits::new(Size::ZERO, Size::new(self.width, height)).width(self.width);
            let node = self
                .panel
                .as_widget_mut()
                .layout(self.tree, renderer, &limits);
            let y = self
                .anchor
                .y
                .min(bounds.height - MARGIN - node.size().height)
                .max(MARGIN);
            return node.move_to(Point::new(x, y));
        }
        let (at, height) = place(self.anchor, bounds, self.width, self.max_height, self.gap);
        let limits =
            layout::Limits::new(Size::ZERO, Size::new(self.width, height)).width(self.width);
        let node = self
            .panel
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        // Opening upwards, it sits on the anchor however tall it turned out.
        let y = if at.y < self.anchor.y {
            self.anchor.y - self.gap - node.size().height
        } else {
            at.y
        };
        node.move_to(Point::new(at.x, y))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        self.panel
            .as_widget()
            .draw(self.tree, renderer, theme, style, layout, cursor, &bounds);
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.panel
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let bounds = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_))
                if !cursor.is_over(bounds) && !cursor.is_over(self.anchor) =>
            {
                shell.publish(self.on_dismiss.clone());
                // As a system context menu: a left click that closes it does nothing else, a
                // right click opens the menu there instead.
                if self.at_cursor
                    && !matches!(
                        event,
                        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                    )
                {
                    shell.capture_event();
                }
                return;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(Named::Escape),
                ..
            }) => {
                shell.publish(self.on_dismiss.clone());
                if self.beside.is_none() {
                    shell.capture_event();
                }
                return;
            }
            _ => {}
        }
        self.panel.as_widget_mut().update(
            self.tree, event, layout, cursor, renderer, clipboard, shell, &bounds,
        );
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        if !cursor.is_over(bounds) {
            return mouse::Interaction::None;
        }
        self.panel
            .as_widget()
            .mouse_interaction(self.tree, layout, cursor, &bounds, renderer)
            .max(mouse::Interaction::Idle)
    }
}

impl<'a, Message: Clone + 'a> From<Popup<'a, Message>> for Element<'a, Message> {
    fn from(p: Popup<'a, Message>) -> Self {
        Element::new(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_opens_where_there_is_room() {
        let window = Size::new(800.0, 600.0);
        let anchor = Rectangle::new(Point::new(100.0, 100.0), Size::new(200.0, 30.0));
        let (at, h) = place(anchor, window, 220.0, 300.0, 4.0);
        assert_eq!(at, Point::new(100.0, 134.0));
        assert_eq!(h, 300.0);
        // Near the bottom: over the anchor.
        let low = Rectangle::new(Point::new(100.0, 520.0), Size::new(200.0, 30.0));
        let (at, h) = place(low, window, 220.0, 300.0, 4.0);
        assert_eq!(h, 300.0);
        assert_eq!(at.y, 520.0 - 4.0 - 300.0);
        // Near the right edge: moved left to stay inside.
        let right = Rectangle::new(Point::new(700.0, 100.0), Size::new(80.0, 30.0));
        let (at, _) = place(right, window, 220.0, 300.0, 4.0);
        assert_eq!(at.x, 800.0 - 220.0 - 8.0);
    }

    #[test]
    fn a_card_opens_beside_its_anchor() {
        let window = Size::new(1000.0, 600.0);
        let a = Rectangle::new(Point::new(100.0, 100.0), Size::new(32.0, 32.0));
        assert_eq!(
            place_beside(Side::Right, a, window, 300.0, 420.0, 8.0),
            Some((140.0, 420.0))
        );
        assert_eq!(
            place_beside(Side::Left, a, window, 300.0, 420.0, 8.0).map(|p| p.0),
            Some(140.0),
            "no room on the left"
        );
        let b = Rectangle::new(Point::new(800.0, 100.0), Size::new(32.0, 32.0));
        assert_eq!(
            place_beside(Side::Right, b, window, 300.0, 420.0, 8.0).map(|p| p.0),
            Some(800.0 - 8.0 - 300.0),
            "no room on the right"
        );
        let short = Size::new(1000.0, 300.0);
        assert_eq!(
            place_beside(Side::Right, a, short, 300.0, 420.0, 8.0).map(|p| p.1),
            Some(300.0 - 16.0),
            "no taller than the window"
        );
        let narrow = Size::new(340.0, 600.0);
        let c = Rectangle::new(Point::new(12.0, 100.0), Size::new(32.0, 32.0));
        assert_eq!(
            place_beside(Side::Left, c, narrow, 300.0, 420.0, 8.0),
            None,
            "no room on either side: under or over it instead"
        );
    }

    #[test]
    fn a_card_reaches_past_what_lies_beside_its_anchor() {
        let window = Size::new(1000.0, 600.0);
        // A tile at 607 in a panel whose outer edge is at 400.
        let tile = Rectangle::new(Point::new(607.0, 100.0), Size::new(183.0, 150.0));
        let left = |reach| {
            place_beside(
                Side::Left,
                reached(tile, Side::Left, reach),
                window,
                300.0,
                420.0,
                8.0,
            )
        };
        assert_eq!(left(207.0).map(|p| p.0), Some(400.0 - 8.0 - 300.0));
        assert_eq!(left(0.0).map(|p| p.0), Some(607.0 - 8.0 - 300.0));
        assert_eq!(
            reached(tile, Side::Left, 207.0).x + reached(tile, Side::Left, 207.0).width,
            tile.x + tile.width,
            "the other side's edge stays"
        );
        let right = reached(tile, Side::Right, 100.0);
        assert_eq!((right.x, right.width), (607.0, 283.0));
    }
}
