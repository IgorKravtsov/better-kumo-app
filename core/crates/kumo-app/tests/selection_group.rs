//! A drag that starts in one text of a group selects the texts above or below it, and ⌘C
//! copies them all (Kumo's chat, Nearby and Public Chat: core/vendor/iced_selection/src/group.rs).
use iced::Theme;
use iced::widget::{Column, column, container, row, scrollable};
use iced_runtime::core::{
    Clipboard, Element, Event, Font, Length, Pixels, Point, Size, clipboard, keyboard, mouse,
};
use iced_runtime::user_interface::{Cache, UserInterface};

type Renderer = iced_tiny_skia::Renderer;
type El<'a> = Element<'a, (), Theme, Renderer>;

const MESSAGES: [&str; 3] = ["first message", "second message", "third message"];

#[derive(Default)]
struct Board(Option<String>);

impl Clipboard for Board {
    fn read(&self, _: clipboard::Kind) -> Option<String> {
        self.0.clone()
    }
    fn write(&mut self, _: clipboard::Kind, contents: String) {
        self.0 = Some(contents);
    }
}

fn rich<'a>(t: &'a str) -> El<'a> {
    // As wide as the window, so a press at its right edge lands at the text's end.
    iced_selection::rich_text::<(), (), Theme, Renderer>([iced_selection::span(t)])
        .width(Length::Fill)
        .into()
}

/// The three messages 40 px apart: the first at y 0, the second at 40, the third at 80.
fn messages<'a>() -> Column<'a, (), Theme, Renderer> {
    Column::with_children(MESSAGES.map(|t| container(rich(t)).height(40).into()))
}

fn grouped<'a>() -> El<'a> {
    iced_selection::group(messages()).into()
}

fn run(view: fn() -> El<'static>, events: &[(Point, Event)]) -> Option<String> {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
    let mut cache = Cache::new();
    let mut board = Board::default();
    for (at, event) in events {
        let mut ui: UserInterface<'_, (), Theme, Renderer> =
            UserInterface::build(view(), Size::new(400.0, 200.0), cache, &mut renderer);
        let _ = ui.update(
            std::slice::from_ref(event),
            mouse::Cursor::Available(*at),
            &mut renderer,
            &mut board,
            &mut Vec::new(),
        );
        cache = ui.into_cache();
    }
    board.0
}

fn key(key: keyboard::Key, code: keyboard::key::Code, modifiers: keyboard::Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

fn copy() -> Event {
    key(
        keyboard::Key::Character("c".into()),
        keyboard::key::Code::KeyC,
        keyboard::Modifiers::COMMAND,
    )
}

fn press() -> Event {
    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
}
fn release() -> Event {
    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
}
fn moved(p: Point) -> Event {
    Event::Mouse(mouse::Event::CursorMoved { position: p })
}

/// Press at `from`, drag to `to`, release, ⌘C.
fn drag(view: fn() -> El<'static>, from: Point, to: Point) -> Option<String> {
    run(
        view,
        &[
            (from, press()),
            (to, moved(to)),
            (to, release()),
            (to, copy()),
        ],
    )
}

#[test]
fn drag_down_selects_the_messages_below() {
    let copied = drag(grouped, Point::new(0.0, 10.0), Point::new(10.0, 190.0));
    assert_eq!(
        copied.as_deref(),
        Some("first message\nsecond message\nthird message")
    );
}

#[test]
fn drag_up_selects_the_messages_above() {
    let copied = drag(grouped, Point::new(399.0, 90.0), Point::new(0.0, -10.0));
    assert_eq!(
        copied.as_deref(),
        Some("first message\nsecond message\nthird message")
    );
}

#[test]
fn drag_into_a_message_selects_its_start() {
    let copied = drag(grouped, Point::new(0.0, 50.0), Point::new(60.0, 90.0)).expect("copied");
    let third = copied.strip_prefix("second message\n").expect(&copied);
    assert!(!third.is_empty() && "third message".starts_with(third) && third != "third message");
}

/// In a scrollable that shows only the first two, as in the chat: the third, out of view, is
/// selected too, and a drag that leaves the list keeps selecting.
#[test]
fn a_message_out_of_view_is_selected() {
    fn view() -> El<'static> {
        column![scrollable(iced_selection::group(messages())).height(80)].into()
    }
    let copied = drag(view, Point::new(0.0, 10.0), Point::new(10.0, 190.0));
    assert_eq!(
        copied.as_deref(),
        Some("first message\nsecond message\nthird message")
    );
}

/// A message's header: a name and a smaller time on one row, joined by a space; a drag along the
/// row's top edge, above the smaller time, still takes the time.
#[test]
fn a_header_row_is_one_line() {
    fn view() -> El<'static> {
        iced_selection::group(column![
            row![
                iced_selection::text::<Theme, Renderer>("Ann").size(20),
                iced_selection::text::<Theme, Renderer>("10:42").size(10),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
            container(rich("hello")).width(Length::Fill),
        ])
        .into()
    }
    let row = drag(view, Point::new(0.0, 1.0), Point::new(399.0, 1.0));
    assert_eq!(row.as_deref(), Some("Ann 10:42"));
    let all = drag(view, Point::new(0.0, 5.0), Point::new(10.0, 190.0));
    assert_eq!(all.as_deref(), Some("Ann 10:42\nhello"));
}

#[test]
fn outside_a_group_a_text_copies_itself() {
    fn view() -> El<'static> {
        messages().into()
    }
    let copied = drag(view, Point::new(0.0, 10.0), Point::new(10.0, 190.0));
    assert_eq!(copied.as_deref(), Some("first message"));
}

#[test]
fn escape_cancels_the_drag() {
    let (from, to, on) = (
        Point::new(0.0, 10.0),
        Point::new(10.0, 190.0),
        Point::new(10.0, 150.0),
    );
    let escape = key(
        keyboard::Key::Named(keyboard::key::Named::Escape),
        keyboard::key::Code::Escape,
        keyboard::Modifiers::empty(),
    );
    let copied = run(
        grouped,
        &[
            (from, press()),
            (to, moved(to)),
            (to, escape),
            (on, moved(on)),
            (on, release()),
            (on, copy()),
        ],
    );
    assert_eq!(copied, None);
}

/// ⇧→ would grow each selected message by itself; across messages it does nothing.
#[test]
fn shift_arrows_leave_a_selection_across_messages() {
    let (from, to) = (Point::new(0.0, 10.0), Point::new(60.0, 90.0));
    let shift_right = key(
        keyboard::Key::Named(keyboard::key::Named::ArrowRight),
        keyboard::key::Code::ArrowRight,
        keyboard::Modifiers::SHIFT,
    );
    let plain = drag(grouped, from, to);
    let shifted = run(
        grouped,
        &[
            (
                to,
                Event::Keyboard(keyboard::Event::ModifiersChanged(
                    keyboard::Modifiers::empty(),
                )),
            ),
            (from, press()),
            (to, moved(to)),
            (to, release()),
            (
                to,
                Event::Keyboard(keyboard::Event::ModifiersChanged(
                    keyboard::Modifiers::SHIFT,
                )),
            ),
            (to, shift_right),
            (to, copy()),
        ],
    );
    assert_eq!(shifted, plain);
}

#[test]
fn a_click_elsewhere_clears_the_selection() {
    let (from, to, elsewhere) = (
        Point::new(0.0, 10.0),
        Point::new(10.0, 190.0),
        Point::new(390.0, 190.0),
    );
    let copied = run(
        grouped,
        &[
            (from, press()),
            (to, moved(to)),
            (to, release()),
            (elsewhere, press()),
            (elsewhere, release()),
            (elsewhere, copy()),
        ],
    );
    assert_eq!(copied, None);
}
