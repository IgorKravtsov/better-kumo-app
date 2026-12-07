//! The theme catalog: "System", the built-in themes, and the user's own, saved in
//! `settings.json` as four hex colours each (see `theme::Base`).

use iced::{Color, color};
use serde::{Deserialize, Serialize};

use crate::theme::{Base, DARK, LIGHT, Tokens};

pub const SYSTEM: &str = "system";
const CUSTOM_PREFIX: &str = "custom-";

/// A theme the user made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomTheme {
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub background: String,
    pub surface: String,
    pub text: String,
    pub accent: String,
}

impl CustomTheme {
    pub fn base(&self) -> Option<Base> {
        Some(Base {
            dark: self.dark,
            background: parse_hex(&self.background)?,
            surface: parse_hex(&self.surface)?,
            text: parse_hex(&self.text)?,
            accent: parse_hex(&self.accent)?,
        })
    }

    pub fn from_base(id: String, name: String, b: Base) -> Self {
        Self {
            id,
            name,
            dark: b.dark,
            background: to_hex(b.background),
            surface: to_hex(b.surface),
            text: to_hex(b.text),
            accent: to_hex(b.accent),
        }
    }
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    tokens: fn() -> Tokens,
}

fn derived(dark: bool, background: Color, surface: Color, text: Color, accent: Color) -> Tokens {
    Tokens::derive(Base {
        dark,
        background,
        surface,
        text,
        accent,
    })
}

/// The built-in themes. Kumo Light and Kumo Dark are T3 Code's palettes; the rest are derived.
pub const PRESETS: [Preset; 8] = [
    Preset {
        id: "light",
        name: "Kumo Light",
        tokens: || LIGHT,
    },
    Preset {
        id: "dark",
        name: "Kumo Dark",
        tokens: || DARK,
    },
    Preset {
        id: "kumospace",
        name: "Office",
        tokens: || {
            derived(
                false,
                color!(0xf6f5f1),
                color!(0xedebe4),
                color!(0x1f2a29),
                color!(0x2f7a55),
            )
        },
    },
    Preset {
        id: "paper",
        name: "Paper",
        tokens: || {
            derived(
                false,
                color!(0xfbf8f1),
                color!(0xf2ecdf),
                color!(0x2b2925),
                color!(0xc2410c),
            )
        },
    },
    Preset {
        id: "forest",
        name: "Forest",
        tokens: || {
            derived(
                true,
                color!(0x0e1716),
                color!(0x152220),
                color!(0xe7efed),
                color!(0x7fd18f),
            )
        },
    },
    Preset {
        id: "midnight",
        name: "Midnight",
        tokens: || {
            derived(
                true,
                color!(0x0a0f1e),
                color!(0x10172a),
                color!(0xe4e8f3),
                color!(0x7c9cff),
            )
        },
    },
    Preset {
        id: "arctic",
        name: "Arctic",
        tokens: || {
            derived(
                true,
                color!(0x2b303b),
                color!(0x323844),
                color!(0xeceff4),
                color!(0x88c0d0),
            )
        },
    },
    Preset {
        id: "rose",
        name: "Rose",
        tokens: || {
            derived(
                true,
                color!(0x17141f),
                color!(0x1e1a29),
                color!(0xe6e1f2),
                color!(0xeb6f92),
            )
        },
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

impl Preset {
    pub fn tokens(&self) -> Tokens {
        (self.tokens)()
    }
}

/// The palette for a theme id: "system" follows the OS between Kumo Light and Kumo Dark;
/// an unknown id (a deleted theme) falls back to the same.
pub fn resolve(id: &str, custom: &[CustomTheme], system_dark: bool) -> Tokens {
    if let Some(p) = preset(id) {
        return p.tokens();
    }
    if let Some(base) = custom
        .iter()
        .find(|c| c.id == id)
        .and_then(CustomTheme::base)
    {
        return Tokens::derive(base);
    }
    if system_dark { DARK } else { LIGHT }
}

/// A fresh id for a new custom theme.
pub fn new_id(existing: &[CustomTheme]) -> String {
    (1..)
        .map(|n| format!("{CUSTOM_PREFIX}{n}"))
        .find(|id| !existing.iter().any(|c| &c.id == id))
        .unwrap_or_default()
}

/// `#rrggbb` or `rrggbb`.
pub fn parse_hex(s: &str) -> Option<Color> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(Color::from_rgb8(
        (v >> 16) as u8,
        (v >> 8 & 0xff) as u8,
        (v & 0xff) as u8,
    ))
}

pub fn to_hex(c: Color) -> String {
    let [r, g, b, _] = c.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        let c = parse_hex("#346bf1").unwrap();
        assert_eq!(to_hex(c), "#346bf1");
        assert_eq!(parse_hex("346BF1").map(to_hex).as_deref(), Some("#346bf1"));
        assert_eq!(parse_hex("#34"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn resolves_presets_custom_and_system() {
        assert_eq!(resolve("dark", &[], false), DARK);
        assert_eq!(resolve(SYSTEM, &[], false), LIGHT);
        assert_eq!(resolve(SYSTEM, &[], true), DARK);
        let mine = CustomTheme::from_base("custom-1".into(), "Mine".into(), DARK.base());
        let tokens = resolve("custom-1", std::slice::from_ref(&mine), false);
        assert!(tokens.dark);
        assert_eq!(tokens.primary, DARK.primary);
        assert_eq!(
            resolve("custom-9", std::slice::from_ref(&mine), true),
            DARK,
            "a deleted theme falls back"
        );
        assert_eq!(new_id(&[mine]), "custom-2");
    }
}
