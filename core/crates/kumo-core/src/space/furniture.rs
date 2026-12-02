//! What a click on furniture does, as the web client decides it (`SpacePage`, 2026-12-01 and
//! 2026-12-02): each `behavior.type` has its own component. Kumo shows what it can natively:
//! links open in the browser, pictures and text (custom text, sticky notes, a kiosk's
//! tutorial) in a panel, sound effects go to the server (`interactFurniture`), trays fill your
//! hand (`fillDrink`), and music furniture (`staticMusic`) plays to whoever is near it. Games
//! and players that the web client embeds (chess, Tetris, whiteboards, YouTube, …) are not
//! built in; when their data has a link it opens instead.

use serde_json::Value;

use super::floor::{Avatar, Furniture};

#[derive(Debug, Clone, PartialEq)]
pub enum Interaction {
    /// A web page to open in the browser.
    Link { url: String },
    /// A picture to show.
    Image { url: String },
    /// Text to show: custom text, a sticky note.
    Text { text: String },
    /// A kiosk's onboarding tutorial (`behavior.data.tutorial`), shown to hosts.
    Kiosk { tutorial: String },
    /// The server does it all (sound effects).
    Server,
    /// A drink or food tray: what it offers (`allowedDrinks`).
    Drink { allowed: Vec<String> },
    /// A Broadcast stage: starts a Broadcast in the web client.
    Broadcast,
    /// An app Kumo does not have.
    Unsupported,
    /// Plain furniture.
    Nothing,
}

/// The web client sends `interactFurniture` on a click only for the games it names in its
/// activity line (`eh`: chess, crosswords, Codenames, Tetris) and as a sound effect's whole
/// action. Trays send `fillDrink` instead; everything else is handled in the client.
pub fn sends_interact(behavior: &str) -> bool {
    matches!(
        behavior,
        "soundEffect" | "chess" | "crossword" | "horsepaste" | "jstris"
    )
}

/// The web client's own sound when a tray fills your hand: drinks pour, champagne pops, food
/// is silent (`FU`).
pub fn drink_sound(kind: &str) -> Option<&'static str> {
    match kind {
        "champagne" => Some("https://assets.kumospace.com/audio/champagne.mp3"),
        "beer" | "boba" | "coffee" | "cola" | "juice" | "margarita" | "redWine" | "water"
        | "whiskey" => Some("https://assets.kumospace.com/audio/drink-pour-02.mp3"),
        _ => None,
    }
}

/// What a tray puts in your hand: one of its items other than the one you hold, at random
/// (`pick(n)` chooses an index below `n`). `None` when there is no other.
pub fn pick_drink(
    allowed: &[String],
    holding: Option<&str>,
    pick: impl FnOnce(usize) -> usize,
) -> Option<String> {
    let choices: Vec<&String> = allowed
        .iter()
        .filter(|d| Some(d.as_str()) != holding)
        .collect();
    if choices.is_empty() {
        return None;
    }
    choices
        .get(pick(choices.len()).min(choices.len() - 1))
        .map(|d| (*d).clone())
}

/// Where music furniture is heard (`behavior.data.audioRange`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicRange {
    /// In its room, or within [`MUSIC_REACH`] of it in the common area.
    Nearby,
    /// Everywhere on the Floor.
    Floor,
}

/// `staticMusic` furniture: a sound that loops while you are near it (a campfire, a stereo,
/// a piano). The web client plays it with Howler, `loop: true`, at `volume` while you are in
/// range and your sound is on, and at 0 otherwise: no fall-off with distance (`dQ`, `zZ`,
/// `pQ`).
#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    pub url: String,
    pub volume: f32,
    /// Start at a random point of the file (`randomizeStart`), so two of them do not play in
    /// step.
    pub random_start: bool,
    pub range: MusicRange,
}

/// How far a `nearby` sound reaches in the common area: from the furniture's footprint, in
/// world pixels (`kh`).
pub const MUSIC_REACH: f64 = 560.0;

/// The volume of music without a genre's own (`volumeModifier ?? .2`).
pub const MUSIC_VOLUME: f32 = 0.2;

/// The tracks of the web client's music lists (`uQ`) that do not play at [`MUSIC_VOLUME`]:
/// genre, file, volume.
const TRACK_VOLUMES: [(&str, &str, f32); 4] = [
    (
        "piano",
        "https://assets.kumospace.com/audio/moonlight1.mp3",
        0.5,
    ),
    (
        "piano",
        "https://assets.kumospace.com/audio/nocturne-chopin.mp3",
        0.3,
    ),
    (
        "piano",
        "https://assets.kumospace.com/audio/maple-leaf-rag.mp3",
        0.4,
    ),
    (
        "stereo",
        "https://assets.kumospace.com/audio/music_01_sanctuary.mp3",
        0.4,
    ),
];

/// The music a `staticMusic` item plays; `None` without a link or a range (the web client
/// leaves those silent).
pub fn music(f: &Furniture) -> Option<Music> {
    if f.behavior != "staticMusic" {
        return None;
    }
    let d = &f.data;
    let url = web_url(text_of(d, "url"))?;
    let range = match d["audioRange"].as_str() {
        Some("nearby") => MusicRange::Nearby,
        Some("room") => MusicRange::Floor,
        _ => return None,
    };
    let volume = d["genre"]
        .as_str()
        .and_then(|g| {
            TRACK_VOLUMES
                .iter()
                .find(|(genre, file, _)| *genre == g && *file == url)
        })
        .map_or(MUSIC_VOLUME, |t| t.2);
    Some(Music {
        url,
        volume,
        random_start: d["randomizeStart"].as_bool().unwrap_or(false),
        range,
    })
}

/// Whether `me` hears music furniture of this range: in the same room as it, or both in the
/// common area within [`MUSIC_REACH`] of its footprint; anywhere for a Floor-wide one.
pub fn hears(f: &Furniture, range: MusicRange, me: &Avatar) -> bool {
    match range {
        MusicRange::Floor => true,
        MusicRange::Nearby => {
            me.zone_id == f.zone_id
                && (f.zone_id.is_some() || footprint_distance(f, me.x, me.y) <= MUSIC_REACH)
        }
    }
}

/// From a point to the nearest edge of the footprint (0 inside it).
fn footprint_distance(f: &Furniture, x: f64, y: f64) -> f64 {
    let dx = ((x - f.x).abs() - f.width / 2.0).max(0.0);
    let dy = ((y - f.y).abs() - f.height / 2.0).max(0.0);
    dx.hypot(dy)
}

fn text_of(data: &Value, key: &str) -> Option<String> {
    data[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn web_url(s: Option<String>) -> Option<String> {
    s.filter(|u| u.starts_with("https://") || u.starts_with("http://"))
}

pub fn interaction(f: &Furniture) -> Interaction {
    let d = &f.data;
    match f.behavior.as_str() {
        "" | "none" => Interaction::Nothing,
        "link" => {
            web_url(text_of(d, "url")).map_or(Interaction::Nothing, |url| Interaction::Link { url })
        }
        // A picture with a link opens the link; without one Kumo shows the picture (the web
        // client then does nothing on a click).
        "customImage" | "pictureFrame" | "gif" | "giphy" => match web_url(text_of(d, "href")) {
            Some(url) => Interaction::Link { url },
            None => web_url(text_of(d, "imageUrl"))
                .map_or(Interaction::Nothing, |url| Interaction::Image { url }),
        },
        "customText" | "stickyNote" => text_of(d, "text")
            .or_else(|| f.text.clone())
            .map_or(Interaction::Nothing, |text| Interaction::Text { text }),
        "kiosk" => Interaction::Kiosk {
            tutorial: text_of(d, "tutorial").unwrap_or_default(),
        },
        "soundEffect" => Interaction::Server,
        "drink" => {
            let allowed: Vec<String> = d["allowedDrinks"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            if allowed.is_empty() {
                Interaction::Nothing
            } else {
                Interaction::Drink { allowed }
            }
        }
        // It plays by itself to whoever is near it; the web client's click only manages it.
        "staticMusic" => Interaction::Nothing,
        "broadcast" => Interaction::Broadcast,
        _ => web_url(text_of(d, "url").or_else(|| text_of(d, "href")))
            .map_or(Interaction::Unsupported, |url| Interaction::Link { url }),
    }
}

/// Whether "Open for everyone nearby" (`pushApp`) makes sense: the web client offers it in the
/// windows of links and linked pictures.
pub fn can_push(f: &Furniture) -> bool {
    matches!(f.behavior.as_str(), "link" | "customImage" | "pictureFrame")
        && matches!(interaction(f), Interaction::Link { .. })
}

/// What a click on a sound effect does (`behavior.data.action`), with the web client's labels,
/// in its order (its sound effect settings, `SpacePage`, 2026-12-02).
pub const SOUND_ACTIONS: [(&str, &str); 3] = [
    ("playSound", "Play sound"),
    ("showConfetti", "Show confetti"),
    ("none", "Do nothing"),
];

/// Who hears a sound effect played (`behavior.data.audioRange`), with the web client's labels.
pub const SOUND_RANGES: [(&str, &str); 2] = [
    ("nearby", "Only those nearby"),
    ("room", "Everyone on the current Floor"),
];

/// A sound effect's settings, as its settings window (a right-click on it) shows and changes
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundSettings {
    pub action: String,
    pub audio_range: String,
}

impl SoundSettings {
    /// `None` for furniture that is not a sound effect. The web client's defaults: play the
    /// sound; to those nearby (Kumo's choice when the data has no range).
    pub fn of(f: &Furniture) -> Option<Self> {
        if f.behavior != "soundEffect" {
            return None;
        }
        let field = |key: &str, default: &str| {
            f.data[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(default)
                .to_string()
        };
        Some(Self {
            action: field("action", "playSound"),
            audio_range: field("audioRange", "nearby"),
        })
    }

    /// The furniture's new `behavior`, for `PUT …/furniture/{id} {behavior}`. The web client
    /// sends `{...behavior, data: {audioRange, action}}`, leaving the rest of `data` (the
    /// sound's `url`) to the server; Kumo keeps it in, so nothing can be lost.
    pub fn behavior(&self, f: &Furniture) -> Value {
        let mut data = match &f.data {
            Value::Object(m) => m.clone(),
            _ => serde_json::Map::new(),
        };
        data.insert("action".into(), Value::String(self.action.clone()));
        data.insert("audioRange".into(), Value::String(self.audio_range.clone()));
        serde_json::json!({"type": f.behavior, "data": data})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sound_effect_settings_read_and_write_its_data() {
        assert_eq!(SoundSettings::of(&item("drink", json!({}))), None);
        let cat = item(
            "soundEffect",
            json!({"url": "https://assets.kumospace.com/audio/cat.mp3", "audioRange": "room"}),
        );
        let s = SoundSettings::of(&cat).unwrap();
        assert_eq!(
            (s.action.as_str(), s.audio_range.as_str()),
            ("playSound", "room")
        );
        let changed = SoundSettings {
            action: "showConfetti".into(),
            audio_range: "nearby".into(),
        };
        assert_eq!(
            changed.behavior(&cat),
            json!({"type": "soundEffect", "data": {"url": "https://assets.kumospace.com/audio/cat.mp3",
                "action": "showConfetti", "audioRange": "nearby"}})
        );
    }

    fn item(behavior: &str, data: Value) -> Furniture {
        Furniture {
            behavior: behavior.into(),
            data,
            ..Furniture::default()
        }
    }

    #[test]
    fn decides_like_the_web_client() {
        assert_eq!(
            interaction(&item(
                "link",
                json!({"url": "https://a.b/c", "openInNewTab": true})
            )),
            Interaction::Link {
                url: "https://a.b/c".into()
            }
        );
        assert_eq!(
            interaction(&item("link", json!({"url": "javascript:alert(1)"}))),
            Interaction::Nothing,
            "only web links open"
        );
        assert_eq!(
            interaction(&item("customImage", json!({"imageUrl": "https://i/x.png"}))),
            Interaction::Image {
                url: "https://i/x.png".into()
            }
        );
        assert_eq!(
            interaction(&item(
                "pictureFrame",
                json!({"imageUrl": "https://i/x.png", "href": "https://h"})
            )),
            Interaction::Link {
                url: "https://h".into()
            }
        );
        assert_eq!(
            interaction(&item("stickyNote", json!({"text": " Buy milk "}))),
            Interaction::Text {
                text: "Buy milk".into()
            }
        );
        assert_eq!(
            interaction(&item("kiosk", json!({"tutorial": "chat"}))),
            Interaction::Kiosk {
                tutorial: "chat".into()
            }
        );
        assert_eq!(
            interaction(&item("soundEffect", json!({}))),
            Interaction::Server
        );
        assert_eq!(
            interaction(&item("chess", json!({}))),
            Interaction::Unsupported
        );
        assert_eq!(
            interaction(&item("youtube", json!({"url": "https://youtu.be/x"}))),
            Interaction::Link {
                url: "https://youtu.be/x".into()
            }
        );
        assert_eq!(interaction(&item("none", json!({}))), Interaction::Nothing);
    }

    #[test]
    fn interact_and_push_rules() {
        assert!(sends_interact("soundEffect"));
        assert!(sends_interact("chess"));
        assert!(!sends_interact("link"), "the web client opens links itself");
        assert!(!sends_interact("drink"), "trays send fillDrink");
        assert!(!sends_interact("customImage"));
        assert!(!sends_interact("pictureFrame"));
        assert!(!sends_interact("none"));
        assert!(can_push(&item("link", json!({"url": "https://a"}))));
        assert!(!can_push(&item(
            "customImage",
            json!({"imageUrl": "https://a"})
        )));
        assert!(!can_push(&item("youtube", json!({"url": "https://a"}))));
    }

    #[test]
    fn trays_offer_another_item_and_pour_it() {
        let tray = item(
            "drink",
            json!({"allowedDrinks": ["beer", "margarita", "redWine", "whiskey"]}),
        );
        let Interaction::Drink { allowed } = interaction(&tray) else {
            panic!("a tray")
        };
        assert_eq!(allowed.len(), 4);
        assert_eq!(
            pick_drink(&allowed, Some("beer"), |n| {
                assert_eq!(n, 3, "not the one in hand");
                0
            }),
            Some("margarita".into())
        );
        assert_eq!(
            pick_drink(&allowed, None, |n| n + 5),
            Some("whiskey".into()),
            "an index past the end takes the last"
        );
        let coffee = vec!["coffee".to_string()];
        assert_eq!(pick_drink(&coffee, Some("coffee"), |_| 0), None);
        assert_eq!(
            pick_drink(&coffee, Some("tea"), |_| 0),
            Some("coffee".into())
        );
        assert_eq!(
            interaction(&item("drink", json!({"allowedDrinks": []}))),
            Interaction::Nothing
        );
        assert!(
            drink_sound("coffee")
                .unwrap()
                .ends_with("drink-pour-02.mp3")
        );
        assert!(drink_sound("champagne").unwrap().ends_with("champagne.mp3"));
        assert_eq!(drink_sound("pepperoniPizza"), None, "food is silent");
    }

    fn music_item(data: Value, zone: Option<&str>) -> Furniture {
        Furniture {
            behavior: "staticMusic".into(),
            data,
            x: 1000.0,
            y: 1000.0,
            width: 200.0,
            height: 100.0,
            zone_id: zone.map(String::from),
            ..Furniture::default()
        }
    }

    fn me_at(x: f64, y: f64, zone: Option<&str>) -> Avatar {
        Avatar {
            x,
            y,
            zone_id: zone.map(String::from),
            ..Avatar::default()
        }
    }

    #[test]
    fn music_plays_in_its_room_or_near_it() {
        let fire = music_item(
            json!({"url": "https://assets.kumospace.com/audio/fire.mp3", "audioRange": "nearby",
                   "randomizeStart": true}),
            None,
        );
        let m = music(&fire).unwrap();
        assert_eq!(m.volume, MUSIC_VOLUME);
        assert!(m.random_start);
        assert_eq!(m.range, MusicRange::Nearby);
        // 560 px from the footprint's edge, not its centre.
        assert!(hears(&fire, m.range, &me_at(1100.0 + 560.0, 1000.0, None)));
        assert!(!hears(&fire, m.range, &me_at(1100.0 + 561.0, 1000.0, None)));
        assert!(hears(&fire, m.range, &me_at(1000.0, 1000.0, None)));
        assert!(
            !hears(&fire, m.range, &me_at(1000.0, 1000.0, Some("z1"))),
            "not from inside a room"
        );

        let in_room = music_item(fire.data.clone(), Some("z1"));
        assert!(hears(&in_room, m.range, &me_at(9000.0, 9000.0, Some("z1"))));
        assert!(!hears(&in_room, m.range, &me_at(1000.0, 1000.0, None)));
        assert!(!hears(
            &in_room,
            m.range,
            &me_at(1000.0, 1000.0, Some("z2"))
        ));

        let floor = music_item(
            json!({"url": "https://a/x.mp3", "audioRange": "room"}),
            Some("z1"),
        );
        let m = music(&floor).unwrap();
        assert!(hears(&floor, m.range, &me_at(0.0, 0.0, None)));

        let piano = music_item(
            json!({"url": "https://assets.kumospace.com/audio/moonlight1.mp3",
                   "audioRange": "nearby", "genre": "piano"}),
            None,
        );
        assert_eq!(music(&piano).unwrap().volume, 0.5, "its track's own volume");
        assert!(music(&music_item(json!({"url": "https://a/x.mp3"}), None)).is_none());
        assert!(
            music(&music_item(
                json!({"url": "javascript:x", "audioRange": "room"}),
                None
            ))
            .is_none()
        );
        assert!(music(&item("soundEffect", json!({"url": "https://a/x.mp3"}))).is_none());
        assert_eq!(interaction(&fire), Interaction::Nothing);
    }
}
