//! What a click on furniture does, as the web client decides it (`SpacePage`, 2026-12-01):
//! each `behavior.type` has its own component. Kumo shows what it can natively: links open in
//! the browser, pictures and text (custom text, sticky notes, a kiosk's tutorial) in a panel,
//! and the server's own interactions (sound effects, drinks) are sent as
//! `interactFurniture`. Games and players that the web client embeds (chess, Tetris,
//! whiteboards, YouTube, …) are not built in; when their data has a link it opens instead.

use serde_json::Value;

use super::floor::Furniture;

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
    /// The server does it all (sound effects, drinks).
    Server,
    /// A Broadcast stage: starts a Broadcast in the web client.
    Broadcast,
    /// An app Kumo does not have.
    Unsupported,
    /// Plain furniture.
    Nothing,
}

/// The web client sends `interactFurniture` for every type but these (`Jm`).
pub fn sends_interact(behavior: &str) -> bool {
    !matches!(behavior, "" | "none" | "customImage" | "pictureFrame")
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
        "soundEffect" | "drink" => Interaction::Server,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert!(sends_interact("link"));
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
}
