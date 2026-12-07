//! How avatars and their name plates look: corner rounding, size, the name's font, size,
//! weight and colour, the plate's colour, opacity and rounding, status badges. Saved in
//! `settings.json`; the default is the official app's look (measured on 2026-12-01).
//! Like the theme, the active look is global so the map, lists and the preview agree.

use std::sync::RwLock;

use iced::{Color, Font, font};
use serde::{Deserialize, Serialize};

use crate::theme;
use crate::themes::parse_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NameFont {
    #[default]
    Inter,
    System,
    Mono,
}

impl NameFont {
    pub const ALL: [NameFont; 3] = [NameFont::Inter, NameFont::System, NameFont::Mono];

    pub fn label(self) -> &'static str {
        match self {
            NameFont::Inter => "Inter",
            NameFont::System => "System",
            NameFont::Mono => "Mono",
        }
    }

    pub fn font(self) -> Font {
        match self {
            NameFont::Inter => theme::FONT,
            NameFont::System => Font::with_name(if cfg!(target_os = "macos") {
                "Helvetica Neue"
            } else if cfg!(windows) {
                "Segoe UI"
            } else {
                "Noto Sans"
            }),
            NameFont::Mono => Font::MONOSPACE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NameWeight {
    #[default]
    Regular,
    Medium,
    Bold,
}

impl NameWeight {
    pub const ALL: [NameWeight; 3] = [NameWeight::Regular, NameWeight::Medium, NameWeight::Bold];

    pub fn label(self) -> &'static str {
        match self {
            NameWeight::Regular => "Regular",
            NameWeight::Medium => "Medium",
            NameWeight::Bold => "Bold",
        }
    }
}

/// The saved look. Sizes are in avatar units: the avatar is 160 at `scale` 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AvatarLook {
    /// Corner radius as a fraction of the side: 0 square, 0.25 official, 0.5 round.
    pub corner: f32,
    pub scale: f32,
    pub font: NameFont,
    /// A font family installed on this computer, in place of `font`; one that is not
    /// installed (any more) draws as `font`.
    pub font_family: Option<String>,
    pub weight: NameWeight,
    pub size: f32,
    pub text: String,
    pub plate: String,
    pub plate_opacity: f32,
    pub plate_radius: f32,
    pub badges: bool,
    /// Names stay readable far out (a floor of size, plates wider than small avatars); off,
    /// a plate shrinks with its avatar, as the official app's does.
    pub far_names: bool,
}

impl Default for AvatarLook {
    fn default() -> Self {
        Self::official()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Official,
    Round,
    Square,
    Compact,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::Official,
        Preset::Round,
        Preset::Square,
        Preset::Compact,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Official => "Kumospace",
            Preset::Round => "Round",
            Preset::Square => "Square",
            Preset::Compact => "Compact",
        }
    }

    pub fn look(self) -> AvatarLook {
        match self {
            Preset::Official => AvatarLook::official(),
            Preset::Round => AvatarLook {
                corner: 0.5,
                plate_radius: 16.0,
                ..AvatarLook::official()
            },
            Preset::Square => AvatarLook {
                corner: 0.08,
                plate_radius: 4.0,
                ..AvatarLook::official()
            },
            Preset::Compact => AvatarLook {
                corner: 0.5,
                scale: 0.75,
                size: 13.0,
                weight: NameWeight::Medium,
                plate_opacity: 0.8,
                ..AvatarLook::official()
            },
        }
    }
}

impl AvatarLook {
    /// The official app: 160 square, 40 radius; plate solid black, radius 16; 14 px name in
    /// `#faf9f5` at weight 400 (Akkurat there, Inter here).
    pub fn official() -> Self {
        Self {
            corner: 0.25,
            scale: 1.0,
            font: NameFont::Inter,
            font_family: None,
            weight: NameWeight::Regular,
            size: 14.0,
            text: "#faf9f5".into(),
            plate: "#000000".into(),
            plate_opacity: 1.0,
            plate_radius: 16.0,
            badges: true,
            far_names: false,
        }
    }

    /// Values clamped to what draws sensibly; bad colours fall back to the official ones.
    pub fn resolve(&self) -> Look {
        let weight = match self.weight {
            NameWeight::Regular => font::Weight::Normal,
            NameWeight::Medium => font::Weight::Medium,
            NameWeight::Bold => font::Weight::Bold,
        };
        let family = self
            .font_family
            .as_deref()
            .and_then(crate::fonts::installed)
            .map_or_else(|| self.font.font(), Font::with_name);
        let plate = parse_hex(&self.plate).unwrap_or(Color::BLACK);
        Look {
            corner: self.corner.clamp(0.0, 0.5),
            scale: self.scale.clamp(0.5, 1.5),
            font: Font { weight, ..family },
            size: self.size.clamp(8.0, 28.0),
            text: parse_hex(&self.text).unwrap_or(Color::from_rgb8(0xfa, 0xf9, 0xf5)),
            plate: Color {
                a: self.plate_opacity.clamp(0.0, 1.0),
                ..plate
            },
            plate_radius: self.plate_radius.clamp(0.0, 24.0),
            badges: self.badges,
            far_names: self.far_names,
        }
    }
}

/// The look ready to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub corner: f32,
    pub scale: f32,
    pub font: Font,
    pub size: f32,
    pub text: Color,
    pub plate: Color,
    pub plate_radius: f32,
    pub badges: bool,
    pub far_names: bool,
}

impl Look {
    /// The corner as whole percent, part of avatar texture keys (textures are pre-masked).
    pub fn corner_pct(&self) -> u8 {
        (self.corner * 100.0).round() as u8
    }
}

static CURRENT: RwLock<Option<Look>> = RwLock::new(None);

pub fn set(look: &AvatarLook) {
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(look.resolve());
    }
}

pub fn get() -> Look {
    CURRENT
        .read()
        .ok()
        .and_then(|c| *c)
        .unwrap_or_else(|| AvatarLook::official().resolve())
}

/// One change from the Settings → Avatars controls.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Preset(Preset),
    Corner(f32),
    Scale(f32),
    Font(NameFont),
    /// An installed font family (see `crate::fonts`; the browser has none).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Family(String),
    Weight(NameWeight),
    Size(f32),
    Text(String),
    Plate(String),
    PlateOpacity(f32),
    PlateRadius(f32),
    Badges(bool),
    FarNames(bool),
}

impl Edit {
    /// One step of a change that comes in many (a slider drag, typing a colour): its work
    /// waits until the value settles (see `App::settle_look`).
    pub fn is_continuous(&self) -> bool {
        matches!(
            self,
            Edit::Corner(_)
                | Edit::Scale(_)
                | Edit::Size(_)
                | Edit::Text(_)
                | Edit::Plate(_)
                | Edit::PlateOpacity(_)
                | Edit::PlateRadius(_)
        )
    }
}

impl AvatarLook {
    pub fn apply(&mut self, edit: Edit) {
        match edit {
            Edit::Preset(p) => *self = p.look(),
            Edit::Corner(v) => self.corner = v,
            Edit::Scale(v) => self.scale = v,
            Edit::Font(f) => {
                self.font = f;
                self.font_family = None;
            }
            Edit::Family(name) => {
                self.font = NameFont::Inter;
                self.font_family = Some(name);
            }
            Edit::Weight(w) => self.weight = w,
            Edit::Size(v) => self.size = v,
            Edit::Text(s) => self.text = s,
            Edit::Plate(s) => self.plate = s,
            Edit::PlateOpacity(v) => self.plate_opacity = v,
            Edit::PlateRadius(v) => self.plate_radius = v,
            Edit::Badges(b) => self.badges = b,
            Edit::FarNames(b) => self.far_names = b,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_is_the_default_and_presets_differ() {
        assert_eq!(AvatarLook::default(), Preset::Official.look());
        assert_eq!(Preset::Round.look().resolve().corner_pct(), 50);
        assert_eq!(Preset::Official.look().resolve().corner_pct(), 25);
        let mut l = AvatarLook::default();
        l.apply(Edit::Text("nonsense".into()));
        l.apply(Edit::Corner(3.0));
        let r = l.resolve();
        assert_eq!(r.corner, 0.5, "clamped");
        assert_eq!(
            r.text,
            Color::from_rgb8(0xfa, 0xf9, 0xf5),
            "bad colour falls back"
        );
    }

    #[test]
    fn drags_and_typing_settle_later_picks_at_once() {
        assert!(Edit::Corner(0.3).is_continuous());
        assert!(Edit::Size(15.0).is_continuous());
        assert!(Edit::Text("#fff".into()).is_continuous());
        assert!(!Edit::Preset(Preset::Round).is_continuous());
        assert!(!Edit::Font(NameFont::Mono).is_continuous());
        assert!(!Edit::Badges(false).is_continuous());
    }

    #[test]
    fn a_family_replaces_the_built_in_font_and_a_missing_one_falls_back() {
        let mut l = AvatarLook {
            font: NameFont::Mono,
            ..AvatarLook::default()
        };
        l.apply(Edit::Family("No Such Family 7f3a".into()));
        assert_eq!(l.font, NameFont::Inter);
        assert_eq!(l.font_family.as_deref(), Some("No Such Family 7f3a"));
        assert_eq!(
            l.resolve().font.family,
            theme::FONT.family,
            "not installed: Inter"
        );
        l.apply(Edit::Font(NameFont::Mono));
        assert_eq!(l.font_family, None);
        let saved: AvatarLook = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(saved, l);
        let old: AvatarLook = serde_json::from_str(r#"{"font": "system"}"#).unwrap();
        assert_eq!((old.font, old.font_family), (NameFont::System, None));
    }

    #[test]
    fn old_settings_without_a_look_get_the_official_one() {
        let l: AvatarLook = serde_json::from_str("{}").unwrap();
        assert_eq!(l, AvatarLook::official());
    }
}
