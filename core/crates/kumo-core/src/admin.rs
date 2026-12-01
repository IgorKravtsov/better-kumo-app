//! Space administration as the official web client does it (`BulkInvite`, `SpacePage`,
//! `SettingsAndPrivacyPage` and `hooks` bundles, read 2026-12-01; see `docs/kumospace-api.md`
//! §2 "Space administration"):
//!
//! - **Invite by email**: `POST /v1/userInvitations/bulk {emails, spaceName, usedCsv}`; the
//!   inviter's email must be verified.
//! - **Invite link**: never expiring, a plain link to the space (`?inviteSource=modal`, with
//!   `roomId`/`zoneId` for a Floor or a room); expiring ones come from `POST /v1/invitations
//!   {spaceName, expiringTimeSelected, roomId?, zoneId?}` as `https://www.kumospace.com/invite/{id}`.
//! - **Settings and Privacy**: `PUT /v1/spaces/{space} {displayName, spaceDescription,
//!   disableGuestPresent, requireDesktopApp, privacySettings?}`, 204 on success.
//! - **Access requests**: people waiting to be let in are census entries with
//!   `connectionStatus: "pendingApproval"`; `handlePendingAccessRequest {action: "approve" |
//!   "deny", userId: <census id>}` answers them (see `ws::ClientOp`).

use serde_json::{Value, json};

const SITE: &str = "https://www.kumospace.com/";

/// Roles that may change the space's settings and answer access requests **(inferred from the
/// web client's admin checks: `owner` and `admin`)**.
pub fn is_admin(role: Option<&str>) -> bool {
    matches!(role, Some("owner" | "admin"))
}

/// Roles that may mute someone else's microphone (`muteParticipant`): the web client offers
/// "Mute" to members and up.
pub fn can_mute_others(role: Option<&str>) -> bool {
    can_invite(role)
}

/// Roles that may invite (everyone but guests and banned users).
pub fn can_invite(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("owner" | "admin" | "floorManager" | "member" | "cohost")
    )
}

/// The addresses typed into "Invite by email": split on commas, semicolons, spaces and line
/// breaks, de-duplicated. `Err` names the first one that is not an address.
pub fn parse_emails(input: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for e in input.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let e = e.trim().trim_matches(|c| c == '<' || c == '>');
        if e.is_empty() {
            continue;
        }
        let ok = e.split_once('@').is_some_and(|(user, host)| {
            !user.is_empty() && host.contains('.') && !host.starts_with('.') && !host.ends_with('.')
        });
        if !ok {
            return Err(e.to_string());
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(e)) {
            out.push(e.to_string());
        }
    }
    Ok(out)
}

pub fn bulk_invite_body(space_name: &str, emails: &[String]) -> Value {
    json!({ "emails": emails, "spaceName": space_name, "usedCsv": false })
}

/// How long an invite link works (`expiringTimeSelected`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InviteExpiry {
    Hour,
    Day,
    Week,
    #[default]
    TwoWeeks,
    Month,
    Never,
}

impl InviteExpiry {
    pub const ALL: [InviteExpiry; 6] = [
        Self::Hour,
        Self::Day,
        Self::Week,
        Self::TwoWeeks,
        Self::Month,
        Self::Never,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::TwoWeeks => "twoWeeks",
            Self::Month => "oneMonth",
            Self::Never => "indefinitely",
        }
    }
}

impl std::fmt::Display for InviteExpiry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Hour => "Expires in 1 hour",
            Self::Day => "Expires in 1 day",
            Self::Week => "Expires in 7 days",
            Self::TwoWeeks => "Expires in 14 days",
            Self::Month => "Expires in 30 days",
            Self::Never => "Never expires",
        })
    }
}

/// Where an invite link leads: the Lobby, a Floor, or a room on a Floor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InvitePlace {
    pub floor: Option<String>,
    pub zone: Option<String>,
}

/// The never-expiring link: the space itself.
pub fn open_link(space_name: &str, place: &InvitePlace) -> String {
    let mut url = url::Url::parse(SITE).expect("static url");
    url.path_segments_mut()
        .expect("base url")
        .clear()
        .push(space_name);
    url.query_pairs_mut().append_pair("inviteSource", "modal");
    if let Some(f) = &place.floor {
        url.query_pairs_mut().append_pair("roomId", f);
        if let Some(z) = &place.zone {
            url.query_pairs_mut().append_pair("zoneId", z);
        }
    }
    url.to_string()
}

/// The body of `POST /v1/invitations`; `None` for a link that never expires (no request).
pub fn invitation_body(
    space_name: &str,
    expiry: InviteExpiry,
    place: &InvitePlace,
) -> Option<Value> {
    if expiry == InviteExpiry::Never {
        return None;
    }
    let mut body = json!({ "spaceName": space_name, "expiringTimeSelected": expiry.wire() });
    if let Some(f) = &place.floor {
        body["roomId"] = json!(f);
        if let Some(z) = &place.zone {
            body["zoneId"] = json!(z);
        }
    }
    Some(body)
}

/// The link from `POST /v1/invitations`'s answer (`{id}`).
pub fn invitation_link(answer: &Value) -> Option<String> {
    let id = answer["id"].as_str().filter(|s| !s.is_empty())?;
    let mut url = url::Url::parse(SITE).expect("static url");
    url.path_segments_mut()
        .expect("base url")
        .clear()
        .push("invite")
        .push(id);
    Some(url.to_string())
}

/// Who may enter the space (`privacySettings.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privacy {
    Public,
    RegisteredUsers,
    Password,
    EmailDomain,
    GuestList,
    Jwt,
    Saml,
    Closed,
}

impl Privacy {
    /// The kinds Kumo can switch to without more data than a password.
    pub const SIMPLE: [Privacy; 4] = [
        Self::Public,
        Self::RegisteredUsers,
        Self::Password,
        Self::Closed,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::RegisteredUsers => "registeredUsers",
            Self::Password => "password",
            Self::EmailDomain => "emailDomain",
            Self::GuestList => "guestList",
            Self::Jwt => "jwt",
            Self::Saml => "saml",
            Self::Closed => "closed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "public" => Self::Public,
            "registeredUsers" => Self::RegisteredUsers,
            "password" => Self::Password,
            "emailDomain" => Self::EmailDomain,
            "guestList" => Self::GuestList,
            "jwt" => Self::Jwt,
            "saml" => Self::Saml,
            "closed" => Self::Closed,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Privacy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Public => "Anyone with the link",
            Self::RegisteredUsers => "Anyone signed in to Kumospace",
            Self::Password => "Anyone with the password",
            Self::EmailDomain => "Your email domain",
            Self::GuestList => "Guest list",
            Self::Jwt => "JWT",
            Self::Saml => "SSO (SAML)",
            Self::Closed => "Members only",
        })
    }
}

/// The space's Settings and Privacy, read from the space (`GET /v1/spaces/{space}` or the
/// Office's `config`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpaceSettings {
    pub display_name: String,
    pub description: String,
    pub privacy: Option<Privacy>,
    pub allow_guests_present: bool,
    pub require_desktop_app: bool,
}

impl SpaceSettings {
    pub fn from_space(v: &Value) -> Self {
        Self {
            display_name: v["displayName"].as_str().unwrap_or_default().to_string(),
            description: v["description"].as_str().unwrap_or_default().to_string(),
            privacy: v["privacySettings"]["type"]
                .as_str()
                .and_then(Privacy::parse),
            allow_guests_present: !v["disableGuestPresent"].as_bool().unwrap_or(false),
            require_desktop_app: v["requireDesktopApp"].as_bool().unwrap_or(false),
        }
    }

    /// The `PUT /v1/spaces/{space}` body. `privacySettings` is sent only for a simple kind the
    /// admin picked (a password one needs `password`); other kinds stay as they are.
    pub fn body(&self, was: Option<Privacy>, password: &str) -> Result<Value, &'static str> {
        let name = self.display_name.trim();
        if name.is_empty() {
            return Err("The space needs a name");
        }
        let mut body = json!({
            "displayName": name,
            "spaceDescription": self.description.trim(),
            "disableGuestPresent": !self.allow_guests_present,
            "requireDesktopApp": self.require_desktop_app,
        });
        match self.privacy {
            Some(Privacy::Password) if !password.is_empty() => {
                body["privacySettings"] =
                    json!({ "type": "password", "data": { "password": password } });
            }
            Some(Privacy::Password) if was != Some(Privacy::Password) => {
                return Err("Enter a password for the space");
            }
            Some(p @ (Privacy::Public | Privacy::RegisteredUsers | Privacy::Closed))
                if Some(p) != was =>
            {
                body["privacySettings"] = json!({ "type": p.wire() });
            }
            _ => {}
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_invite_emails() {
        assert_eq!(
            parse_emails("a@x.io, b@y.com;\nA@X.io  <c@z.org>").unwrap(),
            vec!["a@x.io", "b@y.com", "c@z.org"]
        );
        assert_eq!(parse_emails("a@x.io, nope").unwrap_err(), "nope");
        assert_eq!(parse_emails("x@y").unwrap_err(), "x@y");
        assert!(parse_emails("  ").unwrap().is_empty());
        assert_eq!(
            bulk_invite_body("acme", &["a@x.io".into()]),
            json!({"emails": ["a@x.io"], "spaceName": "acme", "usedCsv": false})
        );
    }

    #[test]
    fn builds_invite_links() {
        let lobby = InvitePlace::default();
        assert_eq!(
            open_link("acme", &lobby),
            "https://www.kumospace.com/acme?inviteSource=modal"
        );
        let room = InvitePlace {
            floor: Some("f1".into()),
            zone: Some("z1".into()),
        };
        assert_eq!(
            open_link("acme", &room),
            "https://www.kumospace.com/acme?inviteSource=modal&roomId=f1&zoneId=z1"
        );
        assert_eq!(invitation_body("acme", InviteExpiry::Never, &room), None);
        assert_eq!(
            invitation_body("acme", InviteExpiry::TwoWeeks, &room),
            Some(
                json!({"spaceName": "acme", "expiringTimeSelected": "twoWeeks", "roomId": "f1", "zoneId": "z1"})
            )
        );
        assert_eq!(
            invitation_body("acme", InviteExpiry::Month, &lobby),
            Some(json!({"spaceName": "acme", "expiringTimeSelected": "oneMonth"}))
        );
        assert_eq!(
            invitation_link(&json!({"id": "inv123"})).as_deref(),
            Some("https://www.kumospace.com/invite/inv123")
        );
        assert_eq!(invitation_link(&json!({})), None);
    }

    #[test]
    fn space_settings_round_trip() {
        let space = json!({
            "displayName": "Acme", "description": "HQ",
            "privacySettings": {"type": "guestList", "data": {"guestList": ["a@x.io"]}},
            "disableGuestPresent": true
        });
        let mut s = SpaceSettings::from_space(&space);
        assert_eq!(s.privacy, Some(Privacy::GuestList));
        assert!(!s.allow_guests_present);
        // An untouched advanced kind is left alone.
        assert_eq!(
            s.body(s.privacy, "").unwrap(),
            json!({"displayName": "Acme", "spaceDescription": "HQ", "disableGuestPresent": true, "requireDesktopApp": false})
        );
        s.privacy = Some(Privacy::Closed);
        assert_eq!(
            s.body(Some(Privacy::GuestList), "").unwrap()["privacySettings"],
            json!({"type": "closed"})
        );
        s.privacy = Some(Privacy::Password);
        assert!(s.body(Some(Privacy::GuestList), "").is_err());
        assert_eq!(
            s.body(Some(Privacy::GuestList), "pw").unwrap()["privacySettings"],
            json!({"type": "password", "data": {"password": "pw"}})
        );
        // Keeping a password space without a new password changes nothing about it.
        assert!(s.body(Some(Privacy::Password), "").unwrap()["privacySettings"].is_null());
        s.display_name = " ".into();
        assert!(s.body(None, "").is_err());
    }

    #[test]
    fn roles() {
        assert!(is_admin(Some("owner")) && is_admin(Some("admin")));
        assert!(!is_admin(Some("member")) && !is_admin(None));
        assert!(can_invite(Some("member")) && !can_invite(Some("guest")));
    }
}
