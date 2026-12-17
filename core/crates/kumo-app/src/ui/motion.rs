//! Widgets that move: a switch whose knob slides and whose colour fades, a reveal that
//! grows and shrinks rows as they open and close, and a card that unfolds more under the
//! mouse. Each keeps its animation in its own widget state and asks for frames only while it
//! runs (no app-wide frame subscription), and jumps to the end when the system asks for less
//! motion ([`anim::gentle`]).

use web_time::Instant;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay, renderer};
use iced::animation::Animation;
use iced::{
    Border, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse, touch, window,
};

use crate::anim;
use crate::theme;

/// An on/off switch, T3 Code's size: 36 × 18 by default.
pub struct Switch<'a, Message> {
    on: bool,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
    size: f32,
}

pub fn switch<'a, Message>(on: bool) -> Switch<'a, Message> {
    Switch {
        on,
        on_toggle: None,
        size: 18.0,
    }
}

impl<'a, Message> Switch<'a, Message> {
    pub fn on_toggle(mut self, f: impl Fn(bool) -> Message + 'a) -> Self {
        self.on_toggle = Some(Box::new(f));
        self
    }
}

struct SwitchState {
    on: Animation<bool>,
    hover: Animation<bool>,
    now: Instant,
}

impl<Message> Widget<Message, Theme, Renderer> for Switch<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SwitchState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SwitchState {
            on: anim::toggle(self.on, anim::SWITCH),
            hover: anim::toggle(false, anim::HOVER),
            now: Instant::now(),
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(
            Length::Shrink,
            Length::Shrink,
            Size::new(2.0 * self.size, self.size),
        ))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<SwitchState>();
        let over = self.on_toggle.is_some() && cursor.is_over(layout.bounds());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if over =>
            {
                if let Some(f) = &self.on_toggle {
                    shell.publish(f(!self.on));
                    shell.capture_event();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                state.now = *now;
                if state.on.value() != self.on {
                    state.on.go_mut(self.on, *now);
                }
                if state.hover.value() != over {
                    state.hover.go_mut(over, *now);
                }
                if !anim::reduced()
                    && (state.on.is_animating(*now) || state.hover.is_animating(*now))
                {
                    shell.request_redraw();
                }
            }
            _ if state.hover.value() != over || state.on.value() != self.on => {
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if self.on_toggle.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let state = tree.state.downcast_ref::<SwitchState>();
        // Until the next frame starts it, a change shows at its end rather than not at all.
        let on = if state.on.value() == self.on {
            anim::gentle(&state.on, state.now)
        } else {
            f32::from(u8::from(self.on))
        };
        let hover = anim::gentle(&state.hover, state.now);
        let (track, knob) = theme::switch(on, hover, self.on_toggle.is_some());
        let bounds = layout.bounds();
        let round = Border {
            radius: (bounds.height / 2.0).into(),
            ..Border::default()
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: round,
                ..renderer::Quad::default()
            },
            track,
        );
        let pad = (0.1 * bounds.height).round();
        let side = bounds.height - 2.0 * pad;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: bounds.x + pad + on * (bounds.width - bounds.height),
                    y: bounds.y + pad,
                    width: side,
                    height: side,
                },
                border: round,
                ..renderer::Quad::default()
            },
            knob,
        );
    }
}

impl<'a, Message: 'a> From<Switch<'a, Message>> for Element<'a, Message> {
    fn from(s: Switch<'a, Message>) -> Self {
        Element::new(s)
    }
}

/// Content that grows open and shrinks closed (clipped to its height on the way). Closed, it
/// takes no room, draws nothing and gets no input, though it is still built.
pub struct Reveal<'a, Message> {
    open: bool,
    content: Element<'a, Message>,
}

pub fn reveal<'a, Message>(
    open: bool,
    content: impl Into<Element<'a, Message>>,
) -> Reveal<'a, Message> {
    Reveal {
        open,
        content: content.into(),
    }
}

/// An opening and closing that changes the layout as it moves ([`Reveal`], [`Unfold`]).
struct Opening {
    open: Animation<bool>,
    now: Instant,
    /// Laid out mid-way: once the animation ends, laid out once more at its end.
    moving: bool,
}

impl Opening {
    fn new(open: bool, duration: std::time::Duration) -> Self {
        Self {
            open: anim::toggle(open, duration),
            now: Instant::now(),
            moving: false,
        }
    }

    fn shown(&self) -> f32 {
        anim::gentle(&self.open, self.now)
    }

    fn step<Message>(&mut self, to: bool, event: &Event, shell: &mut Shell<'_, Message>) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.now = *now;
            let changed = self.open.value() != to;
            if changed {
                self.open.go_mut(to, *now);
            }
            let moving = self.open.is_animating(*now) && !anim::reduced();
            if moving {
                shell.request_redraw();
            }
            if changed || moving || self.moving {
                shell.invalidate_layout();
            }
            self.moving = moving;
        } else if self.open.value() != to {
            shell.request_redraw();
        }
    }
}

impl<Message> Reveal<'_, Message> {
    /// The cursor as the content sees it: none outside the part shown while it moves.
    fn cursor(&self, state: &Opening, layout: Layout<'_>, cursor: mouse::Cursor) -> mouse::Cursor {
        if state.shown() < 1.0 && !cursor.is_over(layout.bounds()) {
            mouse::Cursor::Unavailable
        } else {
            cursor
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Reveal<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Opening>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Opening::new(self.open, anim::QUICK))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.content.as_widget().size().width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let shown = tree.state.downcast_ref::<Opening>().shown();
        let content = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let size = content.size();
        layout::Node::with_children(Size::new(size.width, size.height * shown), vec![content])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if !tree.state.downcast_ref::<Opening>().open.value() {
            return;
        }
        let Some(content) = layout.children().next() else {
            return;
        };
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], content, renderer, operation);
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
        let state = tree.state.downcast_mut::<Opening>();
        let redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        state.step(self.open, event, shell);
        if !redraw && !state.open.value() {
            return;
        }
        let cursor = self.cursor(state, layout, cursor);
        let Some(content) = layout.children().next() else {
            return;
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            content,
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
        let state = tree.state.downcast_ref::<Opening>();
        let Some(content) = layout.children().next() else {
            return mouse::Interaction::default();
        };
        if state.shown() <= 0.0 {
            return mouse::Interaction::default();
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            content,
            self.cursor(state, layout, cursor),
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
        use iced::advanced::Renderer as _;
        let state = tree.state.downcast_ref::<Opening>();
        let shown = state.shown();
        let Some(content) = layout.children().next() else {
            return;
        };
        if shown <= 0.0 {
            return;
        }
        let cursor = self.cursor(state, layout, cursor);
        if shown >= 1.0 {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                content,
                cursor,
                viewport,
            );
            return;
        }
        let bounds = layout.bounds();
        renderer.with_layer(bounds, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                content,
                cursor,
                viewport,
            );
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if !tree.state.downcast_ref::<Opening>().open.value() {
            return None;
        }
        let content = layout.children().next()?;
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            content,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Reveal<'a, Message>> for Element<'a, Message> {
    fn from(r: Reveal<'a, Message>) -> Self {
        Element::new(r)
    }
}

/// Content drawn at `a` of its opacity as one piece: every theme token it draws with is faded
/// ([`theme::with_fade`]). Build the content inside `with_fade` too, for the colours a view
/// picks while it is built.
pub struct Fade<'a, Message> {
    a: f32,
    content: Element<'a, Message>,
}

pub fn fade<'a, Message>(a: f32, content: impl Into<Element<'a, Message>>) -> Fade<'a, Message> {
    Fade {
        a,
        content: content.into(),
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Fade<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let style = renderer::Style {
            text_color: theme::alpha(style.text_color, self.a),
        };
        theme::with_fade(self.a, || {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, &style, layout, cursor, viewport);
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let a = self.a;
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
            .map(|content| overlay::Element::new(Box::new(FadeOverlay { a, content })))
    }
}

/// An overlay (a pick list's menu, a popup) is drawn outside [`Fade::draw`]: without this it
/// stays opaque while its dialog fades out.
struct FadeOverlay<'b, Message> {
    a: f32,
    content: overlay::Element<'b, Message, Theme, Renderer>,
}

impl<Message> overlay::Overlay<Message, Theme, Renderer> for FadeOverlay<'_, Message> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        self.content.as_overlay_mut().layout(renderer, bounds)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let style = renderer::Style {
            text_color: theme::alpha(style.text_color, self.a),
        };
        theme::with_fade(self.a, || {
            self.content
                .as_overlay()
                .draw(renderer, theme, &style, layout, cursor);
        });
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content
            .as_overlay_mut()
            .operate(layout, renderer, operation);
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
        self.content
            .as_overlay_mut()
            .update(event, layout, cursor, renderer, clipboard, shell);
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_overlay()
            .mouse_interaction(layout, cursor, renderer)
    }

    fn overlay<'c>(
        &'c mut self,
        layout: Layout<'c>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'c, Message, Theme, Renderer>> {
        let a = self.a;
        self.content
            .as_overlay_mut()
            .overlay(layout, renderer)
            .map(|content| overlay::Element::new(Box::new(FadeOverlay { a, content })))
    }

    fn index(&self) -> f32 {
        self.content.as_overlay().index()
    }
}

impl<'a, Message: 'a> From<Fade<'a, Message>> for Element<'a, Message> {
    fn from(f: Fade<'a, Message>) -> Self {
        Element::new(f)
    }
}

/// A card that shows `head` and unfolds `more` below it under the mouse; the hover is the
/// widget's own, so it cannot stick when the card goes away under the mouse. Its contents are
/// for display only: overlays, focus and their cursors are not passed on.
pub struct Unfold<'a, Message> {
    head: Element<'a, Message>,
    more: Element<'a, Message>,
    padding: iced::Padding,
    spacing: f32,
    style: fn(&Theme) -> iced::widget::container::Style,
}

pub fn unfold<'a, Message>(
    head: impl Into<Element<'a, Message>>,
    more: impl Into<Element<'a, Message>>,
    style: fn(&Theme) -> iced::widget::container::Style,
) -> Unfold<'a, Message> {
    Unfold {
        head: head.into(),
        more: more.into(),
        padding: iced::Padding::ZERO,
        spacing: 0.0,
        style,
    }
}

impl<Message> Unfold<'_, Message> {
    pub fn padding(mut self, padding: impl Into<iced::Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// The gap between `head` and `more` once unfolded.
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Unfold<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Opening>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Opening::new(false, anim::PANEL))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.head), Tree::new(&self.more)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.head, &self.more]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let shown = tree.state.downcast_ref::<Opening>().shown();
        let pad = self.padding;
        let inner = limits.shrink(pad).loose();
        let head = self
            .head
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &inner);
        let more = self
            .more
            .as_widget_mut()
            .layout(&mut tree.children[1], renderer, &inner);
        let (h, m) = (head.size(), more.size());
        let width = h.width + (m.width - h.width).max(0.0) * shown;
        let height = h.height + (self.spacing + m.height) * shown;
        let head = head.move_to((pad.left, pad.top));
        let more = more.move_to((pad.left, pad.top + h.height + self.spacing));
        let size = limits.resolve(
            Length::Shrink,
            Length::Shrink,
            Size::new(width + pad.x(), height + pad.y()),
        );
        layout::Node::with_children(size, vec![head, more])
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
        let state = tree.state.downcast_mut::<Opening>();
        state.step(cursor.is_over(layout.bounds()), event, shell);
        let open = state.open.value();
        let mut parts = layout.children();
        let (Some(head), Some(more)) = (parts.next(), parts.next()) else {
            return;
        };
        self.head.as_widget_mut().update(
            &mut tree.children[0],
            event,
            head,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if open || matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            self.more.as_widget_mut().update(
                &mut tree.children[1],
                event,
                more,
                if open {
                    cursor
                } else {
                    mouse::Cursor::Unavailable
                },
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    /// Over the card, the layers under it (the Floor) get neither the hover nor the click.
    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Idle
        } else {
            mouse::Interaction::None
        }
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
        use iced::advanced::Renderer as _;
        let card = (self.style)(theme);
        let bounds = layout.bounds();
        iced::widget::container::draw_background(renderer, &card, bounds);
        let style = renderer::Style {
            text_color: card.text_color.unwrap_or(style.text_color),
        };
        let mut parts = layout.children();
        let (Some(head), Some(more)) = (parts.next(), parts.next()) else {
            return;
        };
        self.head.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &style,
            head,
            cursor,
            viewport,
        );
        let shown = tree.state.downcast_ref::<Opening>().shown();
        if shown <= 0.0 {
            return;
        }
        if shown >= 1.0 {
            self.more.as_widget().draw(
                &tree.children[1],
                renderer,
                theme,
                &style,
                more,
                cursor,
                viewport,
            );
            return;
        }
        let clip = Rectangle {
            x: bounds.x + self.padding.left,
            y: bounds.y + self.padding.top,
            width: (bounds.width - self.padding.x()).max(0.0),
            height: (bounds.height - self.padding.y()).max(0.0),
        };
        let style = renderer::Style {
            text_color: theme::alpha(style.text_color, shown),
        };
        renderer.with_layer(clip, |renderer| {
            theme::with_fade(shown, || {
                self.more.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    &style,
                    more,
                    cursor,
                    viewport,
                );
            });
        });
    }
}

impl<'a, Message: 'a> From<Unfold<'a, Message>> for Element<'a, Message> {
    fn from(u: Unfold<'a, Message>) -> Self {
        Element::new(u)
    }
}
