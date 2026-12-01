//! Joining through an invite link, as the official web client does it (`InvitePage`,
//! `SpacePage` and `WebSocketProvider` bundles, read 2026-12-01; `docs/kumospace-api.md`
//! "Invite links and guests").
//!
//! - `https://www.kumospace.com/invite/{id}`: `GET /v1/invitations/{id}` answers `{id,
//!   spaceName, roomId?, zoneId?, expiresAt}` (`expiresAt` in ms). Past it the page says "This
//!   link is no longer active." Otherwise the client opens `/{spaceName}?roomId&zoneId` and
//!   keeps the invitation: `GET /v1/spaces/{space}` carries the header `inviteToken: {id}`,
//!   the Office socket the parameter `inviteToken={id}`, and `join` the field `inviteToken`.
//! - `https://www.kumospace.com/{space}?inviteSource=modal[&roomId&zoneId]` (a link that
//!   never expires) opens the space itself.
//! - Someone without an account joins as a guest: Firebase signs them in anonymously and the
//!   socket gets `name` (`firstname` and `lastname` from the link). Guests have a time limit
//!   (`guestTimeLimitReached`, `GUEST_TIME_LIMIT_REACHED`) and wait at the door of a closed
//!   space until a member lets them in.

use serde::Deserialize;

/// Where an invite link leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteLink {
    /// An expiring invitation, `…/invite/{id}`; its space comes from `GET /v1/invitations/{id}`.
    Invitation { id: String },
    /// A space (and maybe a Floor and a room on it).
    Space {
        space_name: String,
        floor_id: Option<String>,
        zone_id: Option<String>,
        first_name: Option<String>,
        last_name: Option<String>,
    },
}

/// Reads a link pasted into Kumo: `kumospace.com/invite/{id}`, `kumospace.com/{space}?…`,
/// with or without `https://` and `www.`. `None` for anything else.
pub fn parse_link(input: &str) -> Option<InviteLink> {
    let input = input.trim();
    let with_scheme = if input.contains("://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };
    let url = url::Url::parse(&with_scheme).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.trim_start_matches("www.");
    if host != "kumospace.com" && host != "app.kumospace.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let param = |k: &str| {
        url.query_pairs()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    match segs.as_slice() {
        ["invite", id] => Some(InviteLink::Invitation { id: (*id).into() }),
        [space] if valid_space_name(space) => Some(InviteLink::Space {
            space_name: (*space).into(),
            floor_id: param("roomId"),
            zone_id: param("zoneId"),
            first_name: param("firstname"),
            last_name: param("lastname"),
        }),
        _ => None,
    }
}

/// Paths of kumospace.com that are pages, not spaces.
const NOT_SPACES: &[&str] = &[
    "signin",
    "signup",
    "login",
    "profile",
    "auth",
    "help",
    "pricing",
    "blog",
    "invite",
    "recordings",
    "download",
    "about",
    "careers",
    "privacy",
    "terms",
];

fn valid_space_name(s: &str) -> bool {
    !NOT_SPACES.contains(&s)
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `GET /v1/invitations/{id}`'s answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    #[serde(default)]
    pub id: String,
    pub space_name: String,
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub zone_id: Option<String>,
    /// Milliseconds since the epoch.
    #[serde(default)]
    pub expires_at: Option<f64>,
}

impl Invitation {
    pub fn expired(&self, now_ms: f64) -> bool {
        self.expires_at.is_some_and(|t| t < now_ms)
    }
}

/// The name a guest gives (`name` on the socket): first and last name, trimmed.
pub fn guest_name(first: &str, last: &str) -> Option<String> {
    let name = [first.trim(), last.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_invite_links() {
        assert_eq!(
            parse_link("https://www.kumospace.com/invite/abc123"),
            Some(InviteLink::Invitation {
                id: "abc123".into()
            })
        );
        assert_eq!(
            parse_link(" kumospace.com/acme?inviteSource=modal&roomId=f1&zoneId=z1 "),
            Some(InviteLink::Space {
                space_name: "acme".into(),
                floor_id: Some("f1".into()),
                zone_id: Some("z1".into()),
                first_name: None,
                last_name: None,
            })
        );
        let Some(InviteLink::Space { first_name, .. }) =
            parse_link("https://www.kumospace.com/acme-hq?firstname=Amy&lastname=")
        else {
            panic!()
        };
        assert_eq!(first_name.as_deref(), Some("Amy"));
        assert_eq!(parse_link("https://evil.example/invite/x"), None);
        assert_eq!(parse_link("https://www.kumospace.com/profile"), None);
        assert_eq!(parse_link("https://www.kumospace.com/a/b"), None);
        assert_eq!(parse_link("kumospace://login?token=x"), None);
        assert_eq!(parse_link(""), None);
    }

    #[test]
    fn invitations_expire() {
        let inv: Invitation = serde_json::from_str(
            r#"{"id":"i1","spaceName":"acme","roomId":"f1","expiresAt":1000}"#,
        )
        .unwrap();
        assert!(!inv.expired(999.0));
        assert!(inv.expired(1001.0));
        assert_eq!(inv.zone_id, None);
        assert_eq!(guest_name(" Amy ", ""), Some("Amy".into()));
        assert_eq!(guest_name("Amy", "Lee"), Some("Amy Lee".into()));
        assert_eq!(guest_name(" ", ""), None);
    }
}
