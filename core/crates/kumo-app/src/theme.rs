//! Colours and widget styles. One dark theme in Kumospace's forest green.

use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Shadow, Theme, color, theme};

/// The system UI family on each OS, so text (and its bold weight) matches the platform.
pub const FONT: iced::Font = iced::Font::with_name(if cfg!(target_os = "macos") {
    "Helvetica Neue"
} else if cfg!(windows) {
    "Segoe UI"
} else {
    "Noto Sans"
});

pub const FOREST: Color = color!(0x213433);
pub const FOREST_DEEP: Color = color!(0x172524);
pub const PANEL: Color = color!(0x1d2c2b);
pub const PANEL_RAISED: Color = color!(0x26393a);
pub const HOVER: Color = color!(0x2f4645);
pub const ACCENT: Color = color!(0x92db7b);
pub const INK: Color = color!(0x1b1f1f);
pub const TEXT: Color = color!(0xe9efee);
pub const MUTED: Color = color!(0x95a8a6);
pub const DANGER: Color = color!(0xff6b6b);
pub const MENTION: Color = color!(0xffcf5c);
pub const FLOOR_BASE: Color = color!(0xd9d4cc);
pub const ZONE_FILL: Color = color!(0xece8e1);
pub const ZONE_EDGE: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.18);
pub const ROOM_LABEL_BG: Color = Color::from_rgba(0.13, 0.2, 0.2, 0.78);
pub const NAME_BG: Color = Color::from_rgba(0.08, 0.1, 0.1, 0.72);
pub const MAP_BG: Color = color!(0x101817);

pub fn theme() -> Theme {
    Theme::custom(
        "Kumo".to_string(),
        theme::Palette {
            background: FOREST_DEEP,
            text: TEXT,
            primary: ACCENT,
            success: ACCENT,
            warning: MENTION,
            danger: DANGER,
        },
    )
}

pub fn availability(a: &str) -> Color {
    match a {
        "available" => color!(0x4cd964),
        "away" => color!(0xf5b041),
        "focusing" => color!(0xe74c3c),
        _ => color!(0x8a9493),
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

/// A stable colour per name for avatars without a photo.
pub fn initials_bg(name: &str) -> Color {
    const SET: [Color; 6] = [
        color!(0x5b8def),
        color!(0x9b59b6),
        color!(0x16a085),
        color!(0xe67e22),
        color!(0xc0392b),
        color!(0x2c3e50),
    ];
    let h = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    SET[(h as usize) % SET.len()]
}

pub fn panel(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(PANEL)),
        text_color: Some(TEXT),
        ..container::Style::default()
    }
}

pub fn rail(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(FOREST)),
        text_color: Some(TEXT),
        ..container::Style::default()
    }
}

pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(PANEL_RAISED)),
        text_color: Some(TEXT),
        border: Border {
            radius: 10.0.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        ..container::Style::default()
    }
}

pub fn map_bg(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(MAP_BG)),
        ..container::Style::default()
    }
}

pub fn toast(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba(0.1, 0.14, 0.14, 0.95))),
        text_color: Some(TEXT),
        border: Border {
            radius: 10.0.into(),
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
        },
        ..container::Style::default()
    }
}

pub fn chip(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match (selected, status) {
            (true, _) => Color::from_rgba(0.57, 0.86, 0.48, 0.25),
            (false, button::Status::Hovered) => HOVER,
            _ => PANEL_RAISED,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: TEXT,
            border: Border {
                radius: 12.0.into(),
                width: if selected { 1.0 } else { 0.0 },
                color: ACCENT,
            },
            ..button::Style::default()
        }
    }
}

/// Flat list rows and rail icons.
pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match (selected, status) {
            (true, _) => Some(Background::Color(HOVER)),
            (false, button::Status::Hovered | button::Status::Pressed) => {
                Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.05)))
            }
            _ => None,
        };
        button::Style {
            background: bg,
            text_color: TEXT,
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    }
}

pub fn primary(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => color!(0xa8e595),
        button::Status::Disabled => Color::from_rgba(0.57, 0.86, 0.48, 0.35),
        _ => ACCENT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: INK,
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

pub fn secondary(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => HOVER,
        button::Status::Disabled => PANEL,
        _ => PANEL_RAISED,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: if matches!(status, button::Status::Disabled) {
            MUTED
        } else {
            TEXT
        },
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut s = text_input::default(theme, status);
    s.background = Background::Color(PANEL_RAISED);
    s.border = Border {
        radius: 8.0.into(),
        width: 1.0,
        color: match status {
            text_input::Status::Focused { .. } => ACCENT,
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
        },
    };
    s.value = TEXT;
    s.placeholder = MUTED;
    s
}
