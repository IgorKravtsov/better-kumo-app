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

/// The addresses in a CSV file for "Upload .csv": the official app takes "a new line
/// delimited list of email addresses" or "a spreadsheet with email address as its only
/// column". Kumo reads the first cell of each row (`,`, `;` or tab separated, quotes
/// dropped), skips a header row that is not an address and blank rows, and de-duplicates.
/// `Err` names the first cell that is not an address; an empty file is an error too.
pub fn parse_csv_emails(csv: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for (i, line) in csv.trim_start_matches('\u{feff}').lines().enumerate() {
        let cell = line
            .split([',', ';', '\t'])
            .next()
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .trim();
        if cell.is_empty() {
            continue;
        }
        match parse_emails(cell) {
            Ok(found) if found.len() == 1 => {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&found[0])) {
                    out.extend(found);
                }
            }
            _ if i == 0 => {}
            _ => return Err(cell.to_string()),
        }
    }
    if out.is_empty() {
        return Err("This file doesn't look valid".into());
    }
    Ok(out)
}

/// `usedCsv` tells the server the list came from a CSV file.
pub fn bulk_invite_body(space_name: &str, emails: &[String], used_csv: bool) -> Value {
    json!({ "emails": emails, "spaceName": space_name, "usedCsv": used_csv })
}

/// The domain of an address, lower-cased (the web client's `common` helper).
pub fn email_domain(email: &str) -> Option<String> {
    email
        .split_once('@')
        .map(|(_, d)| d.trim().to_ascii_lowercase())
        .filter(|d| !d.is_empty())
}

/// Mail services anyone can sign up to: the web client offers "only my email domain" only for
/// other domains **(inferred: its check is not in the bundles read; these are the common
/// ones)**.
pub fn is_public_email_domain(domain: &str) -> bool {
    const PUBLIC: &[&str] = &[
        "gmail.com",
        "googlemail.com",
        "yahoo.com",
        "hotmail.com",
        "outlook.com",
        "live.com",
        "msn.com",
        "icloud.com",
        "me.com",
        "mac.com",
        "aol.com",
        "proton.me",
        "protonmail.com",
        "gmx.com",
        "gmx.net",
        "yandex.ru",
        "mail.ru",
        "ukr.net",
        "zoho.com",
    ];
    PUBLIC.contains(&domain)
}

/// The most addresses a Guest List takes.
pub const GUEST_LIST_MAX: usize = 2000;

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
    /// The Guest List (`guestList`), or who may bypass single sign-on (JWT and SAML).
    pub guest_list: Vec<String>,
    /// The allowed domains of an `emailDomain` space.
    pub allowed_domains: Vec<String>,
    /// A JWT space's `issuerId` or a SAML space's `providerId`, kept as they are.
    pub sso_id: Option<String>,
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
            guest_list: strings(&v["privacySettings"]["data"]["guestList"]),
            allowed_domains: strings(&v["privacySettings"]["data"]["allowedDomains"]),
            sso_id: ["issuerId", "providerId"]
                .iter()
                .find_map(|k| v["privacySettings"]["data"][k].as_str())
                .map(String::from),
        }
    }

    /// The kinds an admin can pick, as the web client offers them: the simple ones, "only my
    /// email domain" for an address that is not a public mail service, the Guest List, and a
    /// JWT or SAML setup only while the space has it (Kumospace sets those up).
    pub fn choices(&self, my_email: Option<&str>) -> Vec<Privacy> {
        let mut out = vec![Privacy::Public, Privacy::RegisteredUsers, Privacy::Password];
        if my_email
            .and_then(email_domain)
            .is_some_and(|d| !is_public_email_domain(&d))
            || self.privacy == Some(Privacy::EmailDomain)
        {
            out.push(Privacy::EmailDomain);
        }
        out.push(Privacy::GuestList);
        if let Some(p @ (Privacy::Jwt | Privacy::Saml)) = self.privacy {
            out.push(p);
        }
        out.push(Privacy::Closed);
        out
    }

    /// The `PUT /v1/spaces/{space}` body, as `SettingsAndPrivacyPage` builds it:
    /// `{type}` for public, registered users and members only; `{type: "password", data:
    /// {password}}` with a new password; `{type: "emailDomain", data: {allowedDomains:
    /// [<your domain>]}}`; `{type: "guestList", data: {guestList}}`; and for a JWT or SAML
    /// space its `issuerId` / `providerId` kept with the new `guestList`. A kind that did not
    /// change and has nothing new is left out, so the space keeps it as it is. `loaded` is
    /// what the space had (`from_space`).
    pub fn body(
        &self,
        loaded: &SpaceSettings,
        password: &str,
        my_email: Option<&str>,
    ) -> Result<Value, String> {
        let was = loaded.privacy;
        let name = self.display_name.trim();
        if name.is_empty() {
            return Err("The space needs a name".into());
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
                return Err("Enter a password for the space".into());
            }
            Some(p @ (Privacy::Public | Privacy::RegisteredUsers | Privacy::Closed))
                if Some(p) != was =>
            {
                body["privacySettings"] = json!({ "type": p.wire() });
            }
            Some(Privacy::EmailDomain) if was != Some(Privacy::EmailDomain) => {
                let domain = my_email
                    .and_then(email_domain)
                    .filter(|d| !is_public_email_domain(d))
                    .ok_or(
                        "Only an address at your own company's domain can limit the space to it",
                    )?;
                body["privacySettings"] =
                    json!({ "type": "emailDomain", "data": { "allowedDomains": [domain] } });
            }
            Some(p @ (Privacy::GuestList | Privacy::Jwt | Privacy::Saml)) => {
                if self.guest_list.len() > GUEST_LIST_MAX {
                    return Err("Email list may not exceed 2,000 emails".into());
                }
                if let Some(bad) = self
                    .guest_list
                    .iter()
                    .find(|e| parse_emails(e).map(|v| v.len()) != Ok(1))
                {
                    return Err(format!("Invalid email: {bad}"));
                }
                if Some(p) == was && self.guest_list == loaded.guest_list {
                    return Ok(body);
                }
                body["privacySettings"] = match p {
                    Privacy::GuestList => {
                        json!({ "type": "guestList", "data": { "guestList": self.guest_list } })
                    }
                    _ if Some(p) != was => return Err("Kumospace sets up single sign-on".into()),
                    Privacy::Jwt => json!({ "type": "jwt", "data": {
                        "issuerId": self.sso_id, "guestList": self.guest_list } }),
                    _ => json!({ "type": "saml", "data": {
                        "providerId": self.sso_id, "guestList": self.guest_list } }),
                };
            }
            _ => {}
        }
        Ok(body)
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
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
            bulk_invite_body("acme", &["a@x.io".into()], false),
            json!({"emails": ["a@x.io"], "spaceName": "acme", "usedCsv": false})
        );
        assert_eq!(
            bulk_invite_body("acme", &["a@x.io".into()], true)["usedCsv"],
            json!(true)
        );
    }

    #[test]
    fn reads_csv_invites() {
        assert_eq!(
            parse_csv_emails("\u{feff}Email,Name\r\n\"a@x.io\",Amy\r\n\r\nb@y.com;Bo\nA@X.io\n")
                .unwrap(),
            vec!["a@x.io", "b@y.com"]
        );
        assert_eq!(parse_csv_emails("a@x.io\nb@y.com").unwrap().len(), 2);
        assert_eq!(
            parse_csv_emails("a@x.io\nnot one\n").unwrap_err(),
            "not one"
        );
        assert!(parse_csv_emails("Email\n").is_err());
        assert!(parse_csv_emails("").is_err());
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
        let loaded = SpaceSettings::from_space(&space);
        let mut s = loaded.clone();
        assert_eq!(s.privacy, Some(Privacy::GuestList));
        assert_eq!(s.guest_list, vec!["a@x.io"]);
        assert!(!s.allow_guests_present);
        // An untouched kind is left alone.
        assert_eq!(
            s.body(&loaded, "", None).unwrap(),
            json!({"displayName": "Acme", "spaceDescription": "HQ", "disableGuestPresent": true, "requireDesktopApp": false})
        );
        s.guest_list.push("b@y.com".into());
        assert_eq!(
            s.body(&loaded, "", None).unwrap()["privacySettings"],
            json!({"type": "guestList", "data": {"guestList": ["a@x.io", "b@y.com"]}})
        );
        s.guest_list.push("nope".into());
        assert_eq!(
            s.body(&loaded, "", None).unwrap_err(),
            "Invalid email: nope"
        );
        s.privacy = Some(Privacy::Closed);
        assert_eq!(
            s.body(&loaded, "", None).unwrap()["privacySettings"],
            json!({"type": "closed"})
        );
        s.privacy = Some(Privacy::Password);
        assert!(s.body(&loaded, "", None).is_err());
        assert_eq!(
            s.body(&loaded, "pw", None).unwrap()["privacySettings"],
            json!({"type": "password", "data": {"password": "pw"}})
        );
        s.privacy = Some(Privacy::EmailDomain);
        assert!(s.body(&loaded, "", Some("me@gmail.com")).is_err());
        assert_eq!(
            s.body(&loaded, "", Some("Me@Acme.IO")).unwrap()["privacySettings"],
            json!({"type": "emailDomain", "data": {"allowedDomains": ["acme.io"]}})
        );
        // Single sign-on cannot be picked, only kept.
        s.privacy = Some(Privacy::Saml);
        s.guest_list = vec![];
        assert!(s.body(&loaded, "", None).is_err());
        // Keeping a password space without a new password changes nothing about it.
        let pw = SpaceSettings {
            privacy: Some(Privacy::Password),
            ..loaded.clone()
        };
        assert!(pw.body(&pw, "", None).unwrap()["privacySettings"].is_null());
        s.display_name = " ".into();
        assert!(s.body(&loaded, "", None).is_err());
    }

    #[test]
    fn keeps_single_sign_on() {
        let space = json!({
            "displayName": "Acme",
            "privacySettings": {"type": "saml", "data": {"providerId": "saml.okta", "guestList": []}}
        });
        let loaded = SpaceSettings::from_space(&space);
        assert_eq!(loaded.sso_id.as_deref(), Some("saml.okta"));
        let mut s = loaded.clone();
        assert!(s.choices(Some("me@gmail.com")).contains(&Privacy::Saml));
        assert!(
            !s.choices(Some("me@gmail.com"))
                .contains(&Privacy::EmailDomain)
        );
        assert!(
            s.choices(Some("me@acme.io"))
                .contains(&Privacy::EmailDomain)
        );
        s.guest_list = vec!["vendor@x.io".into()];
        assert_eq!(
            s.body(&loaded, "", None).unwrap()["privacySettings"],
            json!({"type": "saml", "data": {"providerId": "saml.okta", "guestList": ["vendor@x.io"]}})
        );
        let jwt = SpaceSettings::from_space(&json!({
            "displayName": "Acme",
            "privacySettings": {"type": "jwt", "data": {"issuerId": "iss-1", "guestList": ["a@x.io"]}}
        }));
        let mut j = jwt.clone();
        j.guest_list.clear();
        assert_eq!(
            j.body(&jwt, "", None).unwrap()["privacySettings"],
            json!({"type": "jwt", "data": {"issuerId": "iss-1", "guestList": []}})
        );
    }

    #[test]
    fn roles() {
        assert!(is_admin(Some("owner")) && is_admin(Some("admin")));
        assert!(!is_admin(Some("member")) && !is_admin(None));
        assert!(can_invite(Some("member")) && !can_invite(Some("guest")));
    }
}
