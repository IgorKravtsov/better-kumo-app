//! Design tokens and widget styles, after T3 Code's dark theme (`apps/web/src/index.css`):
//! a black canvas, near-black cards and sidebar, hairline borders in white at 8 %, muted grey
//! secondary text, one blue primary, 8 px control radius, Inter.

use iced::widget::{button, container, scrollable, svg, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme, Vector, color, theme};

// ----- Type -----

pub const FONT: iced::Font = iced::Font::with_name("Inter");
pub const MEDIUM: iced::Font = iced::Font {
    weight: iced::font::Weight::Medium,
    ..FONT
};
pub const SEMIBOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Semibold,
    ..FONT
};

pub const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Italic.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
];

/// Sizes (px): T3 Code's dense UI scale.
pub const TEXT: f32 = 13.0;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT_XS: f32 = 11.0;
pub const TITLE: f32 = 14.0;

// ----- Colour -----

pub const BACKGROUND: Color = color!(0x000000);
/// Cards, sidebar, popovers: neutral-950 with 3 % white.
pub const CARD: Color = color!(0x111111);
pub const FOREGROUND: Color = color!(0xf5f5f5);
pub const MUTED: Color = color!(0xa3a3a3);
pub const SUBTLE: Color = color!(0x737373);
pub const PRIMARY: Color = color!(0x346bf1);
pub const PRIMARY_HOVER: Color = color!(0x4a7cf3);
pub const SUCCESS: Color = color!(0x10b981);
pub const WARNING: Color = color!(0xf59e0b);
pub const DESTRUCTIVE: Color = color!(0xef4444);
pub const MENTION: Color = color!(0xfbbf24);

pub const fn white(alpha: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, alpha)
}

pub const BORDER: Color = white(0.08);
pub const INPUT: Color = white(0.11);
pub const HOVER: Color = white(0.045);
pub const SELECTED: Color = white(0.07);

// Map (the Floor's own art is light; these only fill gaps).
pub const FLOOR_BASE: Color = color!(0xd9d4cc);
pub const ZONE_FILL: Color = color!(0xece8e1);
pub const ZONE_EDGE: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.16);
pub const ROOM_LABEL_BG: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.62);
pub const NAME_BG: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.66);
pub const INK: Color = color!(0x18181b);
pub const MAP_BG: Color = color!(0x0a0a0a);

// ----- Geometry -----

pub const RADIUS: f32 = 8.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 16.0;
pub const SIDEBAR_WIDTH: f32 = 264.0;
pub const PANEL_WIDTH: f32 = 288.0;
pub const THREAD_WIDTH: f32 = 380.0;
pub const TOPBAR_HEIGHT: f32 = 52.0;
pub const CHAT_MAX_WIDTH: f32 = 736.0;

pub fn theme() -> Theme {
    Theme::custom(
        "Kumo".to_string(),
        theme::Palette {
            background: BACKGROUND,
            text: FOREGROUND,
            primary: PRIMARY,
            success: SUCCESS,
            warning: WARNING,
            danger: DESTRUCTIVE,
        },
    )
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

pub fn availability(a: &str) -> Color {
    match a {
        "available" => color!(0x22c55e),
        "away" => color!(0xf59e0b),
        "focusing" => color!(0xef4444),
        _ => color!(0x737373),
    }
}

pub fn availability_label(a: &str) -> &'static str {
    match a {
        "available" => "Available",
        "away" => "Away",
        "focusing" => "Focusing",
        _ => "Offline",
    }
}

/// A stable, muted colour per name for avatars without a photo.
pub fn initials_bg(name: &str) -> Color {
    const SET: [Color; 6] = [
        color!(0x3b5bdb),
        color!(0x7048e8),
        color!(0x0c8599),
        color!(0xd9480f),
        color!(0xc2255c),
        color!(0x2b8a3e),
    ];
    let h = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    SET[(h as usize) % SET.len()]
}

fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

const SOFT_SHADOW: Shadow = Shadow {
    color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
    offset: Vector::new(0.0, 8.0),
    blur_radius: 24.0,
};

// ----- Surfaces -----

pub fn app(_: &Theme) -> container::Style {
    container::Style {
        background: Some(BACKGROUND.into()),
        text_color: Some(FOREGROUND),
        ..container::Style::default()
    }
}

pub fn sidebar(_: &Theme) -> container::Style {
    container::Style {
        background: Some(CARD.into()),
        text_color: Some(FOREGROUND),
        ..container::Style::default()
    }
}

pub fn hairline(_: &Theme) -> container::Style {
    container::Style {
        background: Some(BORDER.into()),
        ..container::Style::default()
    }
}

pub fn map_bg(_: &Theme) -> container::Style {
    container::Style {
        background: Some(MAP_BG.into()),
        ..container::Style::default()
    }
}

/// A card: near-black with a hairline border.
pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(CARD.into()),
        text_color: Some(FOREGROUND),
        border: border(BORDER, RADIUS_LG),
        ..container::Style::default()
    }
}

/// Popovers, menus, toasts; `t` fades them in (0 → 1).
pub fn popover(t: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(alpha(color!(0x161616), t).into()),
        text_color: Some(alpha(FOREGROUND, t)),
        border: border(alpha(INPUT, t), RADIUS_LG),
        shadow: Shadow {
            color: alpha(SOFT_SHADOW.color, t),
            ..SOFT_SHADOW
        },
        ..container::Style::default()
    }
}

/// T3 Code's "glass" controls floating over content (the map).
pub fn glass(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgba(0.07, 0.07, 0.07, 0.86).into()),
        text_color: Some(FOREGROUND),
        border: border(white(0.1), 999.0),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        },
        ..container::Style::default()
    }
}

pub fn composer(_: &Theme) -> container::Style {
    container::Style {
        background: Some(CARD.into()),
        text_color: Some(FOREGROUND),
        border: border(INPUT, RADIUS_XL),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.3),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 2.0,
        },
        ..container::Style::default()
    }
}

pub fn pill(bg: Color, fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        text_color: Some(fg),
        border: Border {
            radius: 999.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

pub fn hovered_row(_: &Theme) -> container::Style {
    container::Style {
        background: Some(white(0.025).into()),
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

// ----- Buttons -----

fn base(bg: Option<Color>, fg: Color, line: Option<Color>, radius: f32) -> button::Style {
    button::Style {
        background: bg.map(Background::Color),
        text_color: fg,
        border: Border {
            color: line.unwrap_or(Color::TRANSPARENT),
            width: if line.is_some() { 1.0 } else { 0.0 },
            radius: radius.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Blue, with T3's 1 px inner highlight approximated by a lighter border.
pub fn primary(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Disabled => base(
            Some(alpha(PRIMARY, 0.4)),
            alpha(Color::WHITE, 0.64),
            None,
            RADIUS,
        ),
        button::Status::Hovered => {
            base(Some(PRIMARY_HOVER), Color::WHITE, Some(white(0.14)), RADIUS)
        }
        button::Status::Pressed => base(Some(alpha(PRIMARY, 0.85)), Color::WHITE, None, RADIUS),
        button::Status::Active => base(Some(PRIMARY), Color::WHITE, Some(white(0.12)), RADIUS),
    }
}

/// The round send button in the composer.
pub fn send(_: &Theme, status: button::Status) -> button::Style {
    let mut s = primary(&Theme::Dark, status);
    s.border.radius = 999.0.into();
    if matches!(status, button::Status::Disabled) {
        s.background = Some(white(0.08).into());
        s.text_color = SUBTLE;
    }
    s
}

pub fn outline(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Disabled => base(Some(white(0.02)), SUBTLE, Some(BORDER), RADIUS),
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(white(0.07)), FOREGROUND, Some(INPUT), RADIUS)
        }
        button::Status::Active => base(Some(white(0.035)), FOREGROUND, Some(INPUT), RADIUS),
    }
}

pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Disabled => base(None, SUBTLE, None, RADIUS),
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(HOVER), FOREGROUND, None, RADIUS)
        }
        button::Status::Active => base(None, MUTED, None, RADIUS),
    }
}

pub fn ghost_danger(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(HOVER), DESTRUCTIVE, None, RADIUS)
        }
        _ => base(None, MUTED, None, RADIUS),
    }
}

/// Sidebar and list rows: transparent, hover 4.5 %, selected 7 %.
pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match (selected, status) {
            (true, _) => Some(SELECTED),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(HOVER),
            _ => None,
        };
        base(bg, FOREGROUND, None, RADIUS)
    }
}

/// Segmented-control items and filter chips.
pub fn segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (bg, fg, line) = match (selected, status) {
            (true, _) => (Some(white(0.09)), FOREGROUND, Some(white(0.06))),
            (false, button::Status::Hovered) => (Some(HOVER), FOREGROUND, None),
            _ => (None, MUTED, None),
        };
        base(bg, fg, line, RADIUS - 2.0)
    }
}

/// Round icon buttons on glass (map controls).
pub fn glass_button(_: &Theme, status: button::Status) -> button::Style {
    match status {
        button::Status::Disabled => base(None, SUBTLE, None, 999.0),
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(white(0.1)), FOREGROUND, None, 999.0)
        }
        button::Status::Active => base(None, FOREGROUND, None, 999.0),
    }
}

/// Reaction chips under messages.
pub fn reaction(mine: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (bg, line) = if mine {
            (
                alpha(PRIMARY, if hovered { 0.28 } else { 0.18 }),
                alpha(PRIMARY, 0.55),
            )
        } else {
            (if hovered { white(0.08) } else { white(0.04) }, BORDER)
        };
        base(Some(bg), FOREGROUND, Some(line), 999.0)
    }
}

pub fn link(_: &Theme, status: button::Status) -> button::Style {
    let fg = match status {
        button::Status::Hovered | button::Status::Pressed => PRIMARY_HOVER,
        _ => color!(0x6b93f5),
    };
    base(None, fg, None, 0.0)
}

/// Plain, borderless buttons wrapping custom content (toasts, avatars).
pub fn plain(_: &Theme, _: button::Status) -> button::Style {
    base(None, FOREGROUND, None, 0.0)
}

// ----- Inputs -----

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(white(0.03)),
        border: border(if focused { alpha(PRIMARY, 0.7) } else { INPUT }, RADIUS),
        icon: SUBTLE,
        placeholder: SUBTLE,
        value: FOREGROUND,
        selection: alpha(PRIMARY, 0.4),
    }
}

/// The input inside the composer card: no box of its own.
pub fn bare_input(_: &Theme, _: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: SUBTLE,
        placeholder: SUBTLE,
        value: FOREGROUND,
        selection: alpha(PRIMARY, 0.4),
    }
}

pub fn toggle(_: &Theme, status: toggler::Status) -> toggler::Style {
    let on = matches!(
        status,
        toggler::Status::Active { is_toggled: true }
            | toggler::Status::Hovered { is_toggled: true }
            | toggler::Status::Disabled { is_toggled: true }
    );
    toggler::Style {
        background: if on { PRIMARY } else { white(0.14) }.into(),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground: Color::WHITE.into(),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.1,
    }
}

/// Thin overlay scrollbars like T3 Code's (white thumb, brighter while used).
pub fn scrollbar(_: &Theme, status: scrollable::Status) -> scrollable::Style {
    let active = matches!(
        status,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
    );
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: if active { white(0.36) } else { white(0.14) }.into(),
            border: Border {
                radius: 3.0.into(),
                ..Border::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: CARD.into(),
            border: border(INPUT, 999.0),
            shadow: Shadow::default(),
            icon: FOREGROUND,
        },
    }
}

pub fn icon_color(c: Color) -> impl Fn(&Theme, svg::Status) -> svg::Style {
    move |_, _| svg::Style { color: Some(c) }
}
