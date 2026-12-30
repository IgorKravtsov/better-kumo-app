//! Design tokens and widget styles, after T3 Code's light and dark themes
//! (`apps/web/src/index.css`): hairline borders, muted secondary text, one blue primary, 8 px
//! control radius, Inter. The active palette is global (`set_dark`), so every style and view
//! reads the same tokens through `t()`.

use std::sync::RwLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use iced::widget::{button, container, scrollable, svg, text_editor, text_input, toggler};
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

/// The system's colour emoji font: Inter's own plain ❤ and ☺ win over the colour ones even
/// with U+FE0F. A missing family falls back to the other fonts. The browser has no system
/// fonts: the page loads Noto Color Emoji from beside it (`web::emoji_font`).
#[cfg(target_os = "macos")]
pub const EMOJI: iced::Font = iced::Font::with_name("Apple Color Emoji");
#[cfg(target_os = "windows")]
pub const EMOJI: iced::Font = iced::Font::with_name("Segoe UI Emoji");
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const EMOJI: iced::Font = iced::Font::with_name("Noto Color Emoji");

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

/// Settings → Chat's sizes, set by [`set_chat_sizes`].
static CHAT_TEXT: AtomicU32 = AtomicU32::new(crate::settings::DEFAULT_CHAT_TEXT_SIZE);
static EMOJI_PICK: AtomicU32 = AtomicU32::new(crate::settings::DEFAULT_EMOJI_PICKER_SIZE);

pub fn set_chat_sizes(text: u32, emoji: u32) {
    CHAT_TEXT.store(text, Relaxed);
    EMOJI_PICK.store(emoji, Relaxed);
}

/// [`crate::settings::Settings::chat_text_size`].
pub fn chat_text() -> f32 {
    CHAT_TEXT.load(Relaxed) as f32
}

/// [`crate::settings::Settings::emoji_picker_size`].
pub fn emoji_pick() -> f32 {
    EMOJI_PICK.load(Relaxed) as f32
}

/// How opaque rows of people who are offline are (the sidebar's direct messages).
pub const OFFLINE_OPACITY: f32 = 0.45;

// ----- Palettes -----

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub background: Color,
    /// Sidebar, cards and panels.
    pub card: Color,
    pub popover: Color,
    pub foreground: Color,
    pub muted: Color,
    pub subtle: Color,
    pub primary: Color,
    pub primary_hover: Color,
    /// Text and icons on the primary colour: white, or near-black on a light accent.
    pub on_primary: Color,
    pub link: Color,
    pub destructive: Color,
    pub mention: Color,
    pub border: Color,
    pub input: Color,
    pub hover: Color,
    pub selected: Color,
    /// The fill of inputs and segmented controls.
    pub field: Color,
    /// Controls floating over the map (the official app's white cards).
    pub floating: Color,
    pub map_bg: Color,
    /// The glow of the backdrop around the Floor, which fades from it into `map_bg`.
    pub backdrop: Color,
    pub scrim: Color,
    shadow: Color,
    /// White on dark, black on light: overlays that darken or lighten.
    ink: Color,
}

pub const DARK: Tokens = Tokens {
    dark: true,
    background: color!(0x000000),
    card: color!(0x111111),
    popover: color!(0x161616),
    foreground: color!(0xf5f5f5),
    muted: color!(0xa3a3a3),
    subtle: color!(0x737373),
    primary: color!(0x346bf1),
    primary_hover: color!(0x4a7cf3),
    on_primary: Color::WHITE,
    link: color!(0x6b93f5),
    destructive: color!(0xef4444),
    mention: color!(0xfbbf24),
    border: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
    input: Color::from_rgba(1.0, 1.0, 1.0, 0.11),
    hover: Color::from_rgba(1.0, 1.0, 1.0, 0.045),
    selected: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
    field: Color::from_rgba(1.0, 1.0, 1.0, 0.03),
    floating: color!(0x161616),
    map_bg: color!(0x0a0a0a),
    backdrop: color!(0x1a2233),
    scrim: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
    shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
    ink: Color::WHITE,
};

/// T3 Code's light theme: zinc greys, a white card, a deeper blue.
pub const LIGHT: Tokens = Tokens {
    dark: false,
    background: color!(0xfcfcfd),
    card: color!(0xf7f7f8),
    popover: color!(0xffffff),
    foreground: color!(0x18181b),
    muted: color!(0x71717a),
    subtle: color!(0xa1a1aa),
    primary: color!(0x1b4ed8),
    primary_hover: color!(0x2c5ee6),
    on_primary: Color::WHITE,
    link: color!(0x1b4ed8),
    destructive: color!(0xdc2626),
    mention: color!(0xb45309),
    border: color!(0xe4e4e7),
    input: color!(0xd4d4d8),
    hover: color!(0xefeff1),
    selected: color!(0xe9e9ec),
    field: color!(0xffffff),
    floating: color!(0xffffff),
    map_bg: color!(0xe7e5e4),
    backdrop: color!(0xd3dbe6),
    scrim: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
    shadow: Color::from_rgba(0.0, 0.0, 0.0, 0.14),
    ink: Color::BLACK,
};

static CURRENT: RwLock<Tokens> = RwLock::new(DARK);

/// Makes `tokens` the active palette.
pub fn set_tokens(tokens: Tokens) {
    if let Ok(mut current) = CURRENT.write() {
        *current = tokens;
    }
}

/// The active palette (a small `Copy` value), faded while [`with_fade`] runs.
pub fn t() -> Tokens {
    let tokens = CURRENT.read().map(|c| *c).unwrap_or(DARK);
    let a = fade();
    if a < 1.0 { tokens.faded(a) } else { tokens }
}

thread_local! {
    static FADE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// How opaque what is being built or drawn now is (see [`with_fade`]).
pub fn fade() -> f32 {
    FADE.get()
}

/// Runs `f` with every token at `a` of its opacity: a dialog built and drawn inside fades in
/// and out as one piece (iced has no group opacity). Nested calls multiply.
pub fn with_fade<R>(a: f32, f: impl FnOnce() -> R) -> R {
    let outer = FADE.replace(FADE.get() * a.clamp(0.0, 1.0));
    let r = f();
    FADE.set(outer);
    r
}

/// The colours a theme is made of; every other token is derived from them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Base {
    pub dark: bool,
    pub background: Color,
    /// Sidebar, panels and cards.
    pub surface: Color,
    pub text: Color,
    pub accent: Color,
}

/// Relative luminance (WCAG).
pub fn luminance(c: Color) -> f32 {
    let lin = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// White or near-black, whichever reads better on `bg`.
pub fn on(bg: Color) -> Color {
    let dark_text = color!(0x0b0b0c);
    let contrast = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);
    let l = luminance(bg);
    if contrast(l, 1.0) >= contrast(l, luminance(dark_text)) {
        Color::WHITE
    } else {
        dark_text
    }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

impl Tokens {
    /// A full palette from four colours, with T3 Code's proportions: hairlines and fills are
    /// the text colour at low alpha, secondary text is the text mixed into the background.
    pub fn derive(b: Base) -> Tokens {
        let ink = |a: f32| Color { a, ..b.text };
        let popover = if b.dark {
            mix(b.surface, Color::WHITE, 0.02)
        } else {
            mix(b.surface, Color::WHITE, 0.7)
        };
        Tokens {
            dark: b.dark,
            background: b.background,
            card: b.surface,
            popover,
            foreground: b.text,
            muted: mix(b.text, b.background, 0.38),
            subtle: mix(b.text, b.background, 0.56),
            primary: b.accent,
            primary_hover: mix(b.accent, Color::WHITE, 0.12),
            on_primary: on(b.accent),
            link: if b.dark {
                mix(b.accent, Color::WHITE, 0.25)
            } else {
                b.accent
            },
            destructive: if b.dark {
                color!(0xef4444)
            } else {
                color!(0xdc2626)
            },
            mention: if b.dark {
                color!(0xfbbf24)
            } else {
                color!(0xb45309)
            },
            border: ink(if b.dark { 0.09 } else { 0.11 }),
            input: ink(if b.dark { 0.13 } else { 0.18 }),
            hover: ink(if b.dark { 0.05 } else { 0.06 }),
            selected: ink(if b.dark { 0.08 } else { 0.09 }),
            field: if b.dark {
                ink(0.03)
            } else {
                mix(b.background, Color::WHITE, 0.8)
            },
            floating: popover,
            map_bg: mix(b.background, b.text, 0.04),
            backdrop: mix(
                mix(b.background, b.text, 0.04),
                b.accent,
                if b.dark { 0.16 } else { 0.14 },
            ),
            scrim: Color::from_rgba(0.0, 0.0, 0.0, if b.dark { 0.55 } else { 0.28 }),
            shadow: Color::from_rgba(0.0, 0.0, 0.0, if b.dark { 0.5 } else { 0.14 }),
            ink: if b.dark { Color::WHITE } else { Color::BLACK },
        }
    }

    /// The four colours this palette shows in a theme preview and starts an editor from.
    /// Every colour at `a` of its opacity.
    fn faded(self, a: f32) -> Tokens {
        let f = |c: Color| alpha(c, a);
        Tokens {
            dark: self.dark,
            background: f(self.background),
            card: f(self.card),
            popover: f(self.popover),
            foreground: f(self.foreground),
            muted: f(self.muted),
            subtle: f(self.subtle),
            primary: f(self.primary),
            primary_hover: f(self.primary_hover),
            on_primary: f(self.on_primary),
            link: f(self.link),
            destructive: f(self.destructive),
            mention: f(self.mention),
            border: f(self.border),
            input: f(self.input),
            hover: f(self.hover),
            selected: f(self.selected),
            field: f(self.field),
            floating: f(self.floating),
            map_bg: f(self.map_bg),
            backdrop: f(self.backdrop),
            scrim: f(self.scrim),
            shadow: f(self.shadow),
            ink: f(self.ink),
        }
    }

    pub fn base(&self) -> Base {
        Base {
            dark: self.dark,
            background: self.background,
            surface: self.card,
            text: self.foreground,
            accent: self.primary,
        }
    }
}

/// An overlay in the palette's ink: white at `a` on dark, black at `a`·0.8 on light.
pub fn tint(a: f32) -> Color {
    let tk = t();
    Color {
        a: if tk.dark { a } else { a * 0.8 },
        ..tk.ink
    }
}

// Map art (the Floor itself is light in both themes).
pub const FLOOR_BASE: Color = color!(0xd9d4cc);
pub const ZONE_FILL: Color = color!(0xece8e1);
pub const ZONE_EDGE: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.16);
pub const ROOM_LABEL_BG: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.62);
pub const INK: Color = color!(0x18181b);
/// What lights up under the cursor on the Floor (furniture, Doors): the official app's white,
/// laid over at a fraction.
pub const MAP_HOVER: Color = Color::WHITE;
/// The buttons on furniture in build mode (the official app's hover menu): white, with
/// warm-black ink and a black delete button.
pub const MAP_MENU: Color = Color::WHITE;
pub const MAP_MENU_HOT: Color = color!(0xecebe7);
pub const MAP_MENU_INK: Color = color!(0x201f1d);
pub const MAP_MENU_RING: Color = color!(0xadaba5);
pub const MAP_MENU_DELETE: Color = Color::BLACK;
pub const MAP_MENU_DELETE_HOT: Color = color!(0x292929);
/// A room in hand over another room, and touching one (the official app's tints).
pub const MAP_ROOM_OVERLAP: Color = color!(0xe53837);
pub const MAP_ROOM_ADJACENT: Color = color!(0xceffc2);
/// The fog over what you cannot hear (the official app's black, at `FOG_ALPHA`).
pub const MAP_FOG: Color = Color::BLACK;

// ----- Geometry -----

pub const RADIUS: f32 = 8.0;
pub const RADIUS_LG: f32 = 12.0;
pub const RADIUS_XL: f32 = 16.0;
pub const SIDEBAR_WIDTH: f32 = 264.0;
pub const PANEL_WIDTH: f32 = 288.0;
pub const TOPBAR_HEIGHT: f32 = 52.0;

pub fn theme() -> Theme {
    let tk = t();
    Theme::custom(
        if tk.dark { "Kumo Dark" } else { "Kumo Light" }.to_string(),
        theme::Palette {
            background: tk.background,
            text: tk.foreground,
            primary: tk.primary,
            success: color!(0x10b981),
            warning: color!(0xf59e0b),
            danger: tk.destructive,
        },
    )
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

/// Literal colours need this to leave with a fading dialog (tokens fade via [`t`]).
pub fn faded(c: Color) -> Color {
    alpha(c, fade())
}

pub fn availability(a: &str) -> Color {
    match a {
        "available" => color!(0x22c55e),
        "away" => color!(0xf59e0b),
        "focusing" => color!(0x8b5cf6),
        _ => color!(0x8a8a8a),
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

fn soft_shadow(a: f32) -> Shadow {
    Shadow {
        color: alpha(t().shadow, a),
        offset: Vector::new(0.0, 8.0),
        blur_radius: 24.0,
    }
}

// ----- Surfaces -----

pub fn app(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.background.into()),
        text_color: Some(tk.foreground),
        ..container::Style::default()
    }
}

pub fn sidebar(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.card.into()),
        text_color: Some(tk.foreground),
        ..container::Style::default()
    }
}

pub fn panel(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.background.into()),
        text_color: Some(tk.foreground),
        ..container::Style::default()
    }
}

pub fn hairline(_: &Theme) -> container::Style {
    container::Style {
        background: Some(t().border.into()),
        ..container::Style::default()
    }
}

pub fn map_bg(_: &Theme) -> container::Style {
    container::Style {
        background: Some(t().map_bg.into()),
        ..container::Style::default()
    }
}

/// Around the Floor when no picture is chosen: a soft glow of the theme's accent from the top
/// left fading into the map's background.
pub fn map_backdrop(_: &Theme) -> container::Style {
    let tk = t();
    let gradient = iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI * 0.75))
        .add_stop(0.0, tk.backdrop)
        .add_stop(0.65, tk.map_bg)
        .add_stop(1.0, mix(tk.map_bg, tk.backdrop, 0.35));
    container::Style {
        background: Some(Background::Gradient(gradient.into())),
        ..container::Style::default()
    }
}

/// A card with a hairline border.
pub fn card(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.popover.into()),
        text_color: Some(tk.foreground),
        border: border(tk.border, RADIUS_LG),
        ..container::Style::default()
    }
}

/// Popovers, menus, toasts, dialogs; `a` fades them in (0 → 1).
pub fn popover(a: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let tk = t();
        container::Style {
            background: Some(alpha(tk.popover, a).into()),
            text_color: Some(alpha(tk.foreground, a)),
            border: border(alpha(tk.input, a), RADIUS_LG),
            shadow: soft_shadow(a),
            ..container::Style::default()
        }
    }
}

pub fn scrim(a: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(alpha(t().scrim, a).into()),
        ..container::Style::default()
    }
}

/// The official app's floating controls over the map: solid cards with a soft shadow.
pub fn floating(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.floating.into()),
        text_color: Some(tk.foreground),
        border: border(if tk.dark { tk.input } else { tk.border }, RADIUS_LG),
        shadow: Shadow {
            color: alpha(tk.shadow, 0.9),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 10.0,
        },
        ..container::Style::default()
    }
}

pub fn composer(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tk.field.into()),
        text_color: Some(tk.foreground),
        border: border(tk.input, RADIUS_XL),
        shadow: Shadow {
            color: alpha(tk.shadow, 0.4),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 2.0,
        },
        ..container::Style::default()
    }
}

/// A segmented control's track.
pub fn track(_: &Theme) -> container::Style {
    let tk = t();
    container::Style {
        background: Some(tint(0.03).into()),
        border: border(tk.border, RADIUS),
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
        background: Some(tint(0.025).into()),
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
    let tk = t();
    let hi = faded(Color::from_rgba(1.0, 1.0, 1.0, 0.12));
    match status {
        button::Status::Disabled => base(
            Some(alpha(tk.primary, 0.4)),
            alpha(tk.on_primary, 0.7),
            None,
            RADIUS,
        ),
        button::Status::Hovered => base(Some(tk.primary_hover), tk.on_primary, Some(hi), RADIUS),
        button::Status::Pressed => base(Some(alpha(tk.primary, 0.85)), tk.on_primary, None, RADIUS),
        button::Status::Active => base(Some(tk.primary), tk.on_primary, Some(hi), RADIUS),
    }
}

/// A filled button for what cannot be undone (deleting): the theme's destructive colour.
pub fn danger(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    let hi = faded(Color::from_rgba(1.0, 1.0, 1.0, 0.12));
    let white = faded(Color::WHITE);
    match status {
        button::Status::Disabled => base(
            Some(alpha(tk.destructive, 0.4)),
            alpha(white, 0.7),
            None,
            RADIUS,
        ),
        button::Status::Hovered => base(Some(alpha(tk.destructive, 0.9)), white, Some(hi), RADIUS),
        button::Status::Pressed => base(Some(alpha(tk.destructive, 0.8)), white, None, RADIUS),
        button::Status::Active => base(Some(tk.destructive), white, Some(hi), RADIUS),
    }
}

/// The round send button in the composer.
pub fn send(theme: &Theme, status: button::Status) -> button::Style {
    let mut s = primary(theme, status);
    s.border.radius = 999.0.into();
    if matches!(status, button::Status::Disabled) {
        s.background = Some(tint(0.08).into());
        s.text_color = t().subtle;
    }
    s
}

pub fn outline(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    match status {
        button::Status::Disabled => base(Some(tk.field), tk.subtle, Some(tk.border), RADIUS),
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(tk.hover), tk.foreground, Some(tk.input), RADIUS)
        }
        button::Status::Active => base(Some(tk.field), tk.foreground, Some(tk.input), RADIUS),
    }
}

pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    match status {
        button::Status::Disabled => base(None, tk.subtle, None, RADIUS),
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(tk.hover), tk.foreground, None, RADIUS)
        }
        button::Status::Active => base(None, tk.muted, None, RADIUS),
    }
}

pub fn ghost_danger(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    match status {
        button::Status::Hovered | button::Status::Pressed => {
            base(Some(tk.hover), tk.destructive, None, RADIUS)
        }
        _ => base(None, tk.muted, None, RADIUS),
    }
}

/// List rows: transparent, hover and selected fills.
pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let tk = t();
        let bg = match (selected, status) {
            (true, _) => Some(tk.selected),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(tk.hover),
            _ => None,
        };
        base(bg, tk.foreground, None, RADIUS)
    }
}

/// A sidebar conversation's row: `row`, tinted with the accent while it has unread messages.
pub fn conversation_row(
    selected: bool,
    unread: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if selected || !unread {
            return row(selected)(theme, status);
        }
        let tk = t();
        let a = match status {
            button::Status::Hovered | button::Status::Pressed => 0.26,
            _ => 0.18,
        };
        let a = if tk.dark { a } else { a * 0.6 };
        base(Some(Color { a, ..tk.primary }), tk.foreground, None, RADIUS)
    }
}

/// A small rounded choice (the status menu's "Save as").
pub fn chip(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let tk = t();
        let bg = match (selected, status) {
            (true, _) => tk.selected,
            (false, button::Status::Hovered | button::Status::Pressed) => tk.hover,
            _ => tint(0.04),
        };
        let line = if selected { tk.subtle } else { tk.input };
        base(Some(bg), tk.foreground, Some(line), 999.0)
    }
}

/// Segmented-control items.
pub fn segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let tk = t();
        let (bg, fg, line) = match (selected, status) {
            (true, _) => (
                Some(if tk.dark {
                    tint(0.09)
                } else {
                    faded(Color::WHITE)
                }),
                tk.foreground,
                Some(if tk.dark { tint(0.06) } else { tk.border }),
            ),
            (false, button::Status::Hovered) => (Some(tk.hover), tk.foreground, None),
            _ => (None, tk.muted, None),
        };
        base(bg, fg, line, RADIUS - 2.0)
    }
}

/// Square buttons inside the floating map controls.
pub fn floating_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let tk = t();
        let bg = match (selected, status) {
            (true, _) => Some(tk.selected),
            (_, button::Status::Hovered | button::Status::Pressed) => Some(tk.hover),
            _ => None,
        };
        let fg = if matches!(status, button::Status::Disabled) {
            tk.subtle
        } else {
            tk.foreground
        };
        base(bg, fg, None, RADIUS)
    }
}

/// Reaction chips under messages.
pub fn reaction(mine: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let tk = t();
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (bg, line) = if mine {
            (
                alpha(tk.primary, if hovered { 0.24 } else { 0.14 }),
                alpha(tk.primary, 0.5),
            )
        } else {
            (if hovered { tint(0.18) } else { tint(0.12) }, tint(0.24))
        };
        base(Some(bg), tk.foreground, Some(line), 999.0)
    }
}

/// The "Add reaction" button beside the chips: quieter than a reaction.
pub fn reaction_add(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let bg = if hovered { tint(0.08) } else { tint(0.04) };
    base(Some(bg), tk.foreground, Some(tk.border), 999.0)
}

pub fn link(_: &Theme, status: button::Status) -> button::Style {
    let tk = t();
    let fg = match status {
        button::Status::Hovered | button::Status::Pressed => tk.primary_hover,
        _ => tk.link,
    };
    base(None, fg, None, 0.0)
}

/// Plain, borderless buttons wrapping custom content (toasts, avatars).
pub fn plain(_: &Theme, _: button::Status) -> button::Style {
    base(None, t().foreground, None, 0.0)
}

// ----- Inputs -----

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let tk = t();
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(tk.field),
        border: border(
            if focused {
                alpha(tk.primary, 0.7)
            } else {
                tk.input
            },
            RADIUS,
        ),
        icon: tk.subtle,
        placeholder: tk.subtle,
        value: tk.foreground,
        selection: alpha(tk.primary, 0.3),
    }
}

pub fn pick(_: &Theme, status: iced::widget::pick_list::Status) -> iced::widget::pick_list::Style {
    let tk = t();
    let open = matches!(status, iced::widget::pick_list::Status::Opened { .. });
    iced::widget::pick_list::Style {
        text_color: tk.foreground,
        placeholder_color: tk.subtle,
        handle_color: tk.muted,
        background: Background::Color(tk.field),
        border: border(
            if open {
                alpha(tk.primary, 0.7)
            } else {
                tk.input
            },
            RADIUS,
        ),
    }
}

pub fn pick_menu(_: &Theme) -> iced::overlay::menu::Style {
    let tk = t();
    iced::overlay::menu::Style {
        background: Background::Color(tk.popover),
        border: border(tk.border, RADIUS),
        text_color: tk.foreground,
        selected_text_color: tk.foreground,
        selected_background: Background::Color(tk.selected),
        shadow: iced::Shadow::default(),
    }
}

/// A heading that is a field: a box only while hovered or typed in.
#[cfg(not(target_arch = "wasm32"))] // Recordings, its only user, needs the Relay.
pub fn heading_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    match status {
        text_input::Status::Active => bare_input(theme, status),
        _ => input(theme, status),
    }
}

/// The input inside a composer card or search box: no box of its own.
pub fn bare_input(_: &Theme, _: text_input::Status) -> text_input::Style {
    let tk = t();
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: tk.subtle,
        placeholder: tk.subtle,
        value: tk.foreground,
        selection: alpha(tk.primary, 0.3),
    }
}

/// A text editor that looks as [`input`] does.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn editor(_: &Theme, status: text_editor::Status) -> text_editor::Style {
    let tk = t();
    let focused = matches!(status, text_editor::Status::Focused { .. });
    text_editor::Style {
        background: Background::Color(tk.field),
        border: border(
            if focused {
                alpha(tk.primary, 0.7)
            } else {
                tk.input
            },
            RADIUS,
        ),
        placeholder: tk.subtle,
        value: tk.foreground,
        selection: alpha(tk.primary, 0.3),
    }
}

/// The composer's editor: no box of its own, the card around it is the field.
pub fn bare_editor(_: &Theme, _: text_editor::Status) -> text_editor::Style {
    let tk = t();
    text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: tk.subtle,
        value: tk.foreground,
        selection: alpha(tk.primary, 0.3),
    }
}

/// The composer card while files are dragged over the window.
pub fn composer_drop(theme: &Theme) -> container::Style {
    let tk = t();
    let mut s = composer(theme);
    s.border = border(tk.primary, RADIUS_XL);
    s.background = Some(alpha(tk.primary, 0.06).into());
    s
}

pub fn toggle(_: &Theme, status: toggler::Status) -> toggler::Style {
    let tk = t();
    let on = matches!(
        status,
        toggler::Status::Active { is_toggled: true }
            | toggler::Status::Hovered { is_toggled: true }
            | toggler::Status::Disabled { is_toggled: true }
    );
    toggler::Style {
        background: if on { tk.primary } else { tint(0.14) }.into(),
        background_border_width: 0.0,
        background_border_color: Color::TRANSPARENT,
        foreground: faded(Color::WHITE).into(),
        foreground_border_width: 0.0,
        foreground_border_color: Color::TRANSPARENT,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.1,
    }
}

/// A switch's track and knob, `on` and `hover` being how far (0 → 1) each has gone.
pub fn switch(on: f32, hover: f32, enabled: bool) -> (Color, Color) {
    let tk = t();
    let off = mix(tint(0.14), tint(0.2), hover);
    let lit = mix(tk.primary, tk.primary_hover, hover);
    let track = mix(off, lit, on);
    if enabled {
        (track, faded(Color::WHITE))
    } else {
        (alpha(track, 0.5), faded(alpha(Color::WHITE, 0.7)))
    }
}

/// Thin overlay scrollbars like T3 Code's.
pub fn scrollbar(_: &Theme, status: scrollable::Status) -> scrollable::Style {
    let tk = t();
    let active = matches!(
        status,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
    );
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: if active { tint(0.36) } else { tint(0.14) }.into(),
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
            background: tk.popover.into(),
            border: border(tk.input, 999.0),
            shadow: Shadow::default(),
            icon: tk.foreground,
        },
    }
}

pub fn icon_color(c: Color) -> impl Fn(&Theme, svg::Status) -> svg::Style {
    move |_, _| svg::Style { color: Some(c) }
}

// ----- Status banner -----

/// The official app's Away and Focusing colours (`--color-secondary-tangerine` and
/// `-lavender`), behind its "You've been away since …" bar.
pub const AWAY: Color = color!(0xdc8250);
pub const FOCUSING: Color = color!(0xc37fed);

/// The bar across the top while you are away (dark text) or focusing (white text).
pub fn status_banner(away: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(if away { AWAY } else { FOCUSING }.into()),
        text_color: Some(if away { INK } else { Color::WHITE }),
        ..container::Style::default()
    }
}

/// The bar's "Return to available": the official secondary button, white on the colour.
pub fn banner_button(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Color::WHITE,
        _ => alpha(Color::WHITE, 0.9),
    };
    base(Some(bg), INK, None, RADIUS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_the_accent_stays_readable() {
        assert_eq!(on(color!(0x346bf1)), Color::WHITE);
        assert_ne!(
            on(color!(0x2dd4bf)),
            Color::WHITE,
            "light teal takes dark text"
        );
        assert_ne!(on(color!(0xfbbf24)), Color::WHITE);
    }

    #[test]
    fn derived_palettes_keep_contrast() {
        let dark = Tokens::derive(DARK.base());
        assert!(dark.dark);
        assert_eq!(dark.background, DARK.background);
        // Secondary text sits between the text and the background.
        assert!(dark.muted.r < dark.foreground.r && dark.muted.r > dark.background.r);
        let light = Tokens::derive(LIGHT.base());
        assert!(light.subtle.r > light.foreground.r);
        assert_eq!(light.ink, Color::BLACK);
    }
}
