//! The font families installed on this computer, for Settings → Avatars' name font. They come
//! from the font database iced's text engine (cosmic-text) already loaded. The browser cannot
//! list its fonts: there the list is empty.

/// A face as the list sees it.
struct Face {
    family: String,
    /// The text engine can draw with it: one without horizontal metrics (some system fonts
    /// have none) makes it panic in a debug build.
    drawable: bool,
    /// It can write plain Latin text (see [`BASIC_LATIN`]); fonts for other scripts and
    /// symbol fonts draw names as boxes.
    latin: bool,
    /// It has a glyph for every letter of its family's name (symbol and non-Latin fonts do
    /// not): the list can show the name in it.
    shows_name: bool,
}

struct Catalog {
    families: Vec<&'static str>,
    /// Families whose name is shown in Kumo's font: none of their faces can write it.
    plain: std::collections::HashSet<&'static str>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: std::sync::OnceLock<Catalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = Catalog {
            families: Vec::new(),
            plain: Default::default(),
        };
        for (name, shows_name) in family_list(system_faces()) {
            // Leaked once: iced names fonts by `&'static str`.
            let name: &'static str = Box::leak(name.into_boxed_str());
            catalog.families.push(name);
            if !shows_name {
                catalog.plain.insert(name);
            }
        }
        catalog
    })
}

/// Installed families, sorted ignoring case.
pub fn families() -> &'static [&'static str] {
    &catalog().families
}

/// Whether the family can write its own name (else the list writes it in Kumo's font).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn shows_own_name(family: &str) -> bool {
    !catalog().plain.contains(family)
}

/// `name` as an installed family (`None`: not installed here).
pub fn installed(name: &str) -> Option<&'static str> {
    families().iter().copied().find(|f| *f == name)
}

#[cfg(not(target_arch = "wasm32"))]
fn system_faces() -> Vec<Face> {
    let Ok(mut system) = iced::advanced::graphics::text::font_system().write() else {
        return Vec::new();
    };
    let db = system.raw().db();
    db.faces()
        .filter_map(|face| {
            // The English name where a font has several (any of them finds it).
            let family = face
                .families
                .iter()
                .find(|(_, lang)| *lang == ttf_parser::Language::English_UnitedStates)
                .or(face.families.first())?
                .0
                .clone();
            let (drawable, latin, shows_name) = db
                .with_face_data(face.id, |data, index| {
                    let Ok(f) = ttf_parser::Face::parse(data, index) else {
                        return (false, false, false);
                    };
                    let shows_name = family
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .all(|c| f.glyph_index(c).is_some());
                    let latin = writes_latin(|c| {
                        // Mapped to a glyph with an outline (or a bitmap): not an empty one.
                        f.glyph_index(c).is_some_and(|g| {
                            f.glyph_bounding_box(g).is_some()
                                || f.glyph_raster_image(g, u16::MAX).is_some()
                        })
                    });
                    (f.tables().hhea.number_of_metrics > 0, latin, shows_name)
                })
                .unwrap_or((false, false, false));
            Some(Face {
                family,
                drawable,
                latin,
                shows_name,
            })
        })
        .collect()
}

/// What a name font must have: the letters and digits of plain English text.
const BASIC_LATIN: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// Whether a font with these glyphs (`has`) writes every character of [`BASIC_LATIN`].
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn writes_latin(has: impl Fn(char) -> bool) -> bool {
    BASIC_LATIN.chars().all(has)
}

#[cfg(target_arch = "wasm32")]
fn system_faces() -> Vec<Face> {
    Vec::new()
}

/// One entry per family, sorted ignoring case, with whether a face can write its name;
/// without the system's hidden ones (`.SF NS`), Kumo's own Inter (the picker offers it first
/// anyway), families with a face that cannot be drawn and families none of whose faces write
/// plain Latin text.
fn family_list(faces: impl IntoIterator<Item = Face>) -> Vec<(String, bool)> {
    let mut broken = std::collections::HashSet::new();
    let mut list: Vec<(String, bool)> = Vec::new();
    for face in faces {
        let name = face.family.trim().to_string();
        if !face.drawable {
            broken.insert(name);
        } else if face.latin && !name.is_empty() && !name.starts_with('.') && name != "Inter" {
            list.push((name, face.shows_name));
        }
    }
    list.retain(|(n, _)| !broken.contains(n));
    list.sort_by(|a, b| {
        (a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            .then(a.0.cmp(&b.0))
            .then(b.1.cmp(&a.1))
    });
    list.dedup_by(|later, first| later.0 == first.0);
    list
}

/// The families whose name contains every word of `query`, ignoring case.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn matching<'a>(families: &[&'a str], query: &str) -> Vec<&'a str> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    families
        .iter()
        .copied()
        .filter(|f| {
            let f = f.to_lowercase();
            words.iter().all(|w| f.contains(w.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_are_listed_once_sorted_without_hidden_ones() {
        let face = |family: &str, drawable, shows_name| Face {
            family: family.into(),
            drawable,
            latin: true,
            shows_name,
        };
        let faces = vec![
            face("Helvetica", true, true),
            face(".SF NS", true, true),
            face("arial", true, true),
            face("Helvetica", true, true),
            face("Inter", true, true),
            face(" ", true, true),
            face("Webdings", true, false),
            face("Zapfino", true, false),
            face("Zapfino", true, true),
            face("Broken Sans", true, true),
            face("Broken Sans", false, true),
            Face {
                latin: false,
                ..face("Al Bayan", true, true)
            },
            Face {
                latin: false,
                ..face("Mixed", true, true)
            },
            face("Mixed", true, true),
        ];
        assert_eq!(
            family_list(faces),
            [
                ("arial".to_string(), true),
                ("Helvetica".into(), true),
                ("Mixed".into(), true),
                ("Webdings".into(), false),
                ("Zapfino".into(), true),
            ]
        );
    }

    #[test]
    fn a_name_font_needs_every_latin_letter_and_digit() {
        assert!(writes_latin(|c| c.is_ascii_alphanumeric()));
        assert!(!writes_latin(|c| c.is_ascii_alphabetic()), "no digits");
        assert!(!writes_latin(|c| "Al Bayan".contains(c)));
        assert!(!writes_latin(|_| false));
    }

    #[test]
    fn search_matches_every_word_ignoring_case() {
        let list = ["Fira Code", "Fira Sans", "Noto Sans Mono", "Menlo"];
        assert_eq!(matching(&list, "sans"), ["Fira Sans", "Noto Sans Mono"]);
        assert_eq!(matching(&list, "MONO noto"), ["Noto Sans Mono"]);
        assert_eq!(matching(&list, "  "), list);
        assert!(matching(&list, "comic").is_empty());
    }
}
