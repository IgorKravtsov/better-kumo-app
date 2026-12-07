//! Where a drag of the settings dialog starts: its title or one of its resize grips. Unlike
//! `mouse_area`, the press carries the pointer's position, and its release is reported even when
//! it comes in the same batch of events as the press (a trackpad's tap), before any subscription
//! for the drag exists.

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::widget::{Operation, tree::Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::advanced::{overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

pub struct Grab<'a, Message> {
    content: Element<'a, Message>,
    on_press: Box<dyn Fn(Point) -> Message + 'a>,
    on_release: Message,
    on_double_click: Option<Message>,
    interaction: mouse::Interaction,
}

#[derive(Default)]
struct State {
    previous_click: Option<mouse::Click>,
    pressed: bool,
}

pub fn grab<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_press: impl Fn(Point) -> Message + 'a,
    on_release: Message,
    interaction: mouse::Interaction,
) -> Grab<'a, Message> {
    Grab {
        content: content.into(),
        on_press: Box::new(on_press),
        on_release,
        on_double_click: None,
        interaction,
    }
}

impl<Message> Grab<'_, Message> {
    pub fn on_double_click(mut self, message: Message) -> Self {
        self.on_double_click = Some(message);
        self
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for Grab<'_, Message> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(State::default())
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
        self.content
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
        let state = tree.state.downcast_mut::<State>();
        if state.pressed
            && let Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) = event
        {
            state.pressed = false;
            shell.publish(self.on_release.clone());
            return;
        }
        if shell.is_event_captured() {
            return;
        }
        let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event else {
            return;
        };
        let Some(position) = cursor.position_over(layout.bounds()) else {
            return;
        };
        shell.publish((self.on_press)(position));
        state.pressed = true;
        let click = mouse::Click::new(position, mouse::Button::Left, state.previous_click);
        if click.kind() == mouse::click::Kind::Double
            && let Some(message) = &self.on_double_click
        {
            shell.publish(message.clone());
        }
        state.previous_click = Some(click);
        shell.capture_event();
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

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let inner = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        if inner != mouse::Interaction::None || !cursor.is_over(layout.bounds()) {
            inner
        } else {
            self.interaction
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
}

impl<'a, Message: Clone + 'a> From<Grab<'a, Message>> for Element<'a, Message> {
    fn from(grab: Grab<'a, Message>) -> Self {
        Element::new(grab)
    }
}
