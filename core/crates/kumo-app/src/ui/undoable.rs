//! Cmd/Ctrl+Z for a one-line text field: iced's `text_input` has no key binding to hook, so
//! this wrapper takes the press while the field inside it is focused.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::operation::{Focusable, Operation, TextInput};
use iced::advanced::widget::{Id, tree::Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::advanced::{mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard};

use crate::undo::{Step, step_of};

/// Also the `keep_keys` wrapper, which has no undo (`on_step` none).
pub struct Undoable<'a, Message> {
    content: Element<'a, Message>,
    on_step: Option<Box<dyn Fn(Step) -> Message + 'a>>,
    /// Every key pressed while the field is focused stays with it.
    keep_keys: bool,
}

/// Wraps a text field; `on_step` asks for its value one step back or forward.
pub fn undoable<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_step: impl Fn(Step) -> Message + 'a,
) -> Undoable<'a, Message> {
    Undoable {
        content: content.into(),
        on_step: Some(Box::new(on_step)),
        keep_keys: false,
    }
}

/// Wraps a text field so that no key typed in it reaches the app's key listener: iced's
/// `text_input` lets Up, Down and Cmd/Ctrl+letters through, which would act on the map.
pub fn keep_keys<'a, Message>(content: impl Into<Element<'a, Message>>) -> Undoable<'a, Message> {
    Undoable {
        content: content.into(),
        on_step: None,
        keep_keys: true,
    }
}

#[derive(Default)]
struct Focused(bool);

impl Operation for Focused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 |= state.is_focused();
    }
}

/// Whether a field in the main window has the keyboard: a key the app listens for (the build
/// keys) must not act on the map while one is typed in. Only that window: a field keeps its
/// focus in a conversation window the user has left. Fields in the main window's overlays
/// (popups) are outside the scope too; the only one, Settings' font search, already turns the
/// build keys off.
pub fn any_focused() -> iced::Task<bool> {
    #[derive(Default)]
    struct AnyFocused(bool);

    impl Operation<bool> for AnyFocused {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<bool>)) {
            operate(self);
        }

        fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            self.0 |= state.is_focused();
        }

        fn finish(&self) -> iced::advanced::widget::operation::Outcome<bool> {
            iced::advanced::widget::operation::Outcome::Some(self.0)
        }
    }

    iced::advanced::widget::operate(iced::advanced::widget::operation::scope(
        crate::ui::main_root(),
        AnyFocused::default(),
    ))
}

struct ToEnd;

impl Operation for ToEnd {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text_input(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn TextInput) {
        state.move_cursor_to_end();
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Undoable<'_, Message> {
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
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) = event
            && !shell.is_event_captured()
            && let Some(on_step) = &self.on_step
            && let Some(step) = step_of(key, *physical_key, *modifiers)
        {
            let mut focused = Focused::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focused,
            );
            if focused.0 {
                // The cursor index is clamped to whatever value the field shows next.
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut ToEnd,
                );
                shell.publish(on_step(step));
                shell.capture_event();
                return;
            }
        }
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
        if self.keep_keys
            && matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. }))
            && !shell.is_event_captured()
        {
            let mut focused = Focused::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focused,
            );
            if focused.0 {
                shell.capture_event();
            }
        }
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
}

impl<'a, Message: 'a> From<Undoable<'a, Message>> for Element<'a, Message> {
    fn from(u: Undoable<'a, Message>) -> Self {
        Element::new(u)
    }
}
