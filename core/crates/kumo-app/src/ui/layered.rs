//! A canvas whose geometries are each drawn in a layer of their own, in order. Within one layer
//! iced draws every mesh, then every image, then every text, whatever order they were added in;
//! so a picture can only cover text drawn before it when the two are in different layers. The
//! Floor's labels need that: the avatar in front hides the name plate of the one behind it.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::mouse;
use iced::widget::canvas::Program;
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, window};

pub struct Layered<P> {
    program: P,
    width: Length,
    height: Length,
    last_mouse_interaction: Option<mouse::Interaction>,
}

impl<P> Layered<P> {
    pub fn new(program: P) -> Self {
        Self {
            program,
            width: Length::Fill,
            height: Length::Fill,
            last_mouse_interaction: None,
        }
    }
}

impl<P, Message> Widget<Message, Theme, Renderer> for Layered<P>
where
    P: Program<Message, Theme, Renderer>,
{
    fn tag(&self) -> tree::Tag {
        struct Tag<T>(T);
        tree::Tag::of::<Tag<P::State>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(P::State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, self.width, self.height)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<P::State>();
        let redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        if let Some(action) = self.program.update(state, event, bounds, cursor) {
            let (message, redraw_request, status) = action.into_inner();
            shell.request_redraw_at(redraw_request);
            if let Some(message) = message {
                shell.publish(message);
            }
            if status == iced::event::Status::Captured {
                shell.capture_event();
            }
        }
        // As iced's canvas: a changed cursor shape needs a frame to show.
        if shell.redraw_request() != window::RedrawRequest::NextFrame {
            let interaction = self.mouse_interaction(tree, layout, cursor, viewport, renderer);
            if redraw {
                self.last_mouse_interaction = Some(interaction);
            } else if self
                .last_mouse_interaction
                .is_some_and(|last| last != interaction)
            {
                shell.request_redraw();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<P::State>();
        self.program
            .mouse_interaction(state, layout.bounds(), cursor)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        use iced::advanced::graphics::geometry::Renderer as _;

        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let state = tree.state.downcast_ref::<P::State>();
        let geometries = self.program.draw(state, renderer, theme, bounds, cursor);
        for geometry in geometries {
            renderer.with_layer(bounds, |renderer| {
                renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                    renderer.draw_geometry(geometry);
                });
            });
        }
    }
}

impl<'a, P, Message> From<Layered<P>> for Element<'a, Message, Theme, Renderer>
where
    P: Program<Message, Theme, Renderer> + 'a,
    Message: 'a,
{
    fn from(layered: Layered<P>) -> Self {
        Element::new(layered)
    }
}
