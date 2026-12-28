use serde::Deserialize;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    RecentSpaces,
    DefaultSpace,
    SelfSpaces,
    Space {
        space_name: String,
    },
    SpaceChatConfig {
        space_name: String,
    },
    SpaceUserRoles {
        space_name: String,
        next: Option<String>,
    },
    Recording {
        recording_id: String,
    },
    /// `GET /v1/recordings/spaces/{space}`: the space's recordings you may see.
    SpaceRecordings {
        space_name: String,
    },
    /// `GET /v1/recordings/{id}/accessLink?valid_for_secs=5`: `{accessLink}`, a short-lived
    /// download link.
    RecordingAccessLink {
        recording_id: String,
    },
    /// `POST /v1/recordings {id, spaceName, roomId, recordingGroupId?}`: tells Kumospace about
    /// a recording you started, once Daily reports its id.
    CreateRecording,
    /// `POST /v1/recordings/{id}/stop`: the recording you started ended.
    StopRecording {
        recording_id: String,
    },
    /// `GET /v1/invitations/{id}`: an invite link's space, Floor, room and expiry.
    Invitation {
        id: String,
    },
    CreateChatChannel,
    SoftDeleteFileMessage {
        channel_url: String,
        message_id: String,
    },
    ResetPassword,
    DesktopLoginToken,
    DeleteChatMessage {
        channel_url: String,
        message_id: String,
    },
    /// `PUT /v1/users/me {displayName}`: the account's name.
    UpdateMe,
    /// `PUT /v1/users/me/profile/{space} {phoneNumber, jobTitle, description}`.
    UpdateMyProfile {
        space_name: String,
    },
    /// `GET /v1/calendar/events?startDateTime&endDateTime`: the user's own events, from the
    /// calendar they connected on kumospace.com.
    CalendarEvents {
        start: String,
        end: String,
    },
    /// `POST /v1/userInvitations/bulk {emails, spaceName, usedCsv}`: invite by email.
    BulkInvite,
    /// `POST /v1/invitations {spaceName, expiringTimeSelected, roomId?, zoneId?}`: an expiring
    /// invite link, `https://www.kumospace.com/invite/{id}`.
    CreateInvitation,
    /// `PUT /v1/spaces/{space}`: Settings and Privacy.
    UpdateSpace {
        space_name: String,
    },
    /// Build mode's catalogs, `GET /v1/{stockFurniture|zoneTemplates|stockWalls}?limit=200`,
    /// paged with `next`.
    StockCatalog {
        catalog: Catalog,
        next: Option<String>,
    },
    /// `POST /v1/spaces/{space}/rooms/{floor}/furniture/` (with the web client's trailing
    /// slash).
    CreateFurniture {
        space_name: String,
        floor_id: String,
    },
    UpdateFurniture {
        space_name: String,
        floor_id: String,
        furniture_id: String,
    },
    DeleteFurniture {
        space_name: String,
        floor_id: String,
        furniture_id: String,
    },
    /// `POST /v1/spaces/{space}/rooms/{floor}/zones`.
    CreateZone {
        space_name: String,
        floor_id: String,
    },
    UpdateZone {
        space_name: String,
        floor_id: String,
        zone_id: String,
    },
    /// `DELETE …/zones/{zone}`, with `?deleteFurniture=true` to take its furniture too.
    DeleteZone {
        space_name: String,
        floor_id: String,
        zone_id: String,
        delete_furniture: bool,
    },
    /// `PUT /v1/spaces/{space}/rooms/{floor}`: the Floor's own settings (its flooring).
    UpdateFloor {
        space_name: String,
        floor_id: String,
    },
    /// `PUT …/zones/{zone}/walls/{segment} {stockWallId}`.
    UpdateWall {
        space_name: String,
        floor_id: String,
        zone_id: String,
        wall_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catalog {
    Furniture,
    /// The colours and other variants of furniture.
    VariantGroups,
    Zones,
    Walls,
    /// Floorings.
    Backgrounds,
}

impl Catalog {
    fn path(self) -> &'static str {
        match self {
            Catalog::Furniture => "stockFurniture",
            Catalog::VariantGroups => "stockFurnitureVariantGroups",
            Catalog::Zones => "zoneTemplates",
            Catalog::Walls => "stockWalls",
            Catalog::Backgrounds => "stockBackgrounds",
        }
    }
}

impl Endpoint {
    pub fn method(&self) -> HttpMethod {
        match self {
            Endpoint::CreateChatChannel
            | Endpoint::ResetPassword
            | Endpoint::DesktopLoginToken
            | Endpoint::BulkInvite
            | Endpoint::CreateInvitation
            | Endpoint::CreateRecording
            | Endpoint::StopRecording { .. }
            | Endpoint::CreateFurniture { .. }
            | Endpoint::CreateZone { .. } => HttpMethod::Post,
            Endpoint::UpdateMe
            | Endpoint::UpdateMyProfile { .. }
            | Endpoint::UpdateSpace { .. }
            | Endpoint::UpdateFurniture { .. }
            | Endpoint::UpdateZone { .. }
            | Endpoint::UpdateFloor { .. }
            | Endpoint::UpdateWall { .. } => HttpMethod::Put,
            Endpoint::SoftDeleteFileMessage { .. }
            | Endpoint::DeleteChatMessage { .. }
            | Endpoint::DeleteFurniture { .. }
            | Endpoint::DeleteZone { .. } => HttpMethod::Delete,
            _ => HttpMethod::Get,
        }
    }

    pub fn segments(&self) -> Vec<String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            Endpoint::RecentSpaces => s(&["users", "me", "recentSpaces"]),
            Endpoint::DefaultSpace => s(&["users", "me", "defaultSpace"]),
            Endpoint::SelfSpaces => s(&["spaces"]),
            Endpoint::Space { space_name } => s(&["spaces", space_name]),
            Endpoint::SpaceChatConfig { space_name } => s(&["spaces", space_name, "chatConfig"]),
            Endpoint::SpaceUserRoles { space_name, .. } => s(&["spaces", space_name, "userRoles"]),
            Endpoint::Recording { recording_id } => s(&["recordings", recording_id]),
            Endpoint::SpaceRecordings { space_name } => s(&["recordings", "spaces", space_name]),
            Endpoint::RecordingAccessLink { recording_id } => {
                s(&["recordings", recording_id, "accessLink"])
            }
            Endpoint::CreateRecording => s(&["recordings"]),
            Endpoint::StopRecording { recording_id } => s(&["recordings", recording_id, "stop"]),
            Endpoint::Invitation { id } => s(&["invitations", id]),
            Endpoint::CreateChatChannel => s(&["chat", "channel"]),
            Endpoint::SoftDeleteFileMessage {
                channel_url,
                message_id,
            } => s(&["chat", "channel", channel_url, "file-messages", message_id]),
            Endpoint::ResetPassword => s(&["account", "resetPassword"]),
            Endpoint::DesktopLoginToken => s(&["account", "desktop", "token"]),
            Endpoint::DeleteChatMessage {
                channel_url,
                message_id,
            } => s(&["chat", "channel", channel_url, "messages", message_id]),
            Endpoint::UpdateMe => s(&["users", "me"]),
            Endpoint::UpdateMyProfile { space_name } => s(&["users", "me", "profile", space_name]),
            Endpoint::CalendarEvents { .. } => s(&["calendar", "events"]),
            Endpoint::BulkInvite => s(&["userInvitations", "bulk"]),
            Endpoint::CreateInvitation => s(&["invitations"]),
            Endpoint::UpdateSpace { space_name } => s(&["spaces", space_name]),
            Endpoint::StockCatalog { catalog, .. } => s(&[catalog.path()]),
            Endpoint::CreateFurniture {
                space_name,
                floor_id,
            } => s(&["spaces", space_name, "rooms", floor_id, "furniture", ""]),
            Endpoint::UpdateFurniture {
                space_name,
                floor_id,
                furniture_id,
            }
            | Endpoint::DeleteFurniture {
                space_name,
                floor_id,
                furniture_id,
            } => s(&[
                "spaces",
                space_name,
                "rooms",
                floor_id,
                "furniture",
                furniture_id,
            ]),
            Endpoint::CreateZone {
                space_name,
                floor_id,
            } => s(&["spaces", space_name, "rooms", floor_id, "zones"]),
            Endpoint::UpdateZone {
                space_name,
                floor_id,
                zone_id,
            }
            | Endpoint::DeleteZone {
                space_name,
                floor_id,
                zone_id,
                ..
            } => s(&["spaces", space_name, "rooms", floor_id, "zones", zone_id]),
            Endpoint::UpdateFloor {
                space_name,
                floor_id,
            } => s(&["spaces", space_name, "rooms", floor_id]),
            Endpoint::UpdateWall {
                space_name,
                floor_id,
                zone_id,
                wall_id,
            } => s(&[
                "spaces", space_name, "rooms", floor_id, "zones", zone_id, "walls", wall_id,
            ]),
        }
    }

    pub fn query(&self) -> Vec<(String, String)> {
        let q = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(k, val)| (k.to_string(), val.to_string()))
                .collect::<Vec<_>>()
        };
        match self {
            Endpoint::RecentSpaces => q(&[("excludeDemo", "true")]),
            Endpoint::RecordingAccessLink { .. } => q(&[("valid_for_secs", "5")]),
            Endpoint::SelfSpaces => q(&[("members", "true"), ("excludeDemo", "true")]),
            Endpoint::SpaceUserRoles { next, .. } => {
                let mut params = q(&[("includeSpaceMetadata", "true")]);
                if let Some(cursor) = next {
                    params.push(("next".into(), cursor.clone()));
                }
                params
            }
            Endpoint::CalendarEvents { start, end } => {
                q(&[("startDateTime", start), ("endDateTime", end)])
            }
            // The furniture and its variants come 200 a page; the web client asks for the room
            // templates, walls and floorings with no parameters (30 a page), and a `limit`
            // over 30 there is a ValidateError.
            Endpoint::StockCatalog { catalog, next } => {
                let mut params = if matches!(catalog, Catalog::Furniture | Catalog::VariantGroups) {
                    q(&[("limit", "200")])
                } else {
                    Vec::new()
                };
                if let Some(cursor) = next {
                    params.push(("next".into(), cursor.clone()));
                }
                params
            }
            Endpoint::DeleteZone {
                delete_furniture: true,
                ..
            } => q(&[("deleteFurniture", "true")]),
            _ => Vec::new(),
        }
    }

    pub fn url(&self, api_base_url: &str) -> Result<Url, url::ParseError> {
        let mut url = Url::parse(api_base_url)?;
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| url::ParseError::RelativeUrlWithCannotBeABaseBase)?;
            // Not clear(): the base may carry a path (a test server's `/api`).
            path.pop_if_empty().push("v1");
            for segment in self.segments() {
                path.push(&segment);
            }
        }
        let query = self.query();
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PaginationMetadata {
    pub count: u64,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Paginated<T> {
    pub items: Vec<T>,
    pub metadata: PaginationMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiErrorReason {
    Unauthorized,
    Forbidden,
    BadRequest,
    InternalServerError,
    NetworkFailure,
    Unknown,
}

impl ApiErrorReason {
    pub fn from_status(status: u16) -> Self {
        match status {
            400 => Self::BadRequest,
            401 => Self::Unauthorized,
            403 => Self::Forbidden,
            500 => Self::InternalServerError,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{title}: {detail}")]
pub struct ApiError {
    pub title: String,
    pub detail: String,
    pub reason: ApiErrorReason,
    pub status: i32,
}

#[derive(Deserialize)]
struct ErrorBody {
    title: Option<String>,
    detail: Option<String>,
}

impl ApiError {
    pub fn from_response(status: u16, body: &str) -> Self {
        let parsed = serde_json::from_str::<ErrorBody>(body).ok();
        let (title, detail) = parsed.map(|b| (b.title, b.detail)).unwrap_or((None, None));
        Self {
            title: title.unwrap_or_else(|| "Non-successful response".into()),
            detail: detail.unwrap_or_else(|| "Response was not successful".into()),
            reason: ApiErrorReason::from_status(status),
            status: status.into(),
        }
    }

    pub fn network_failure() -> Self {
        Self {
            title: "Network failure".into(),
            detail: "Could not connect; please try again later.".into(),
            reason: ApiErrorReason::NetworkFailure,
            status: -1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://api.kumospace.com";

    #[test]
    fn builds_paths_like_the_official_client() {
        assert_eq!(
            Endpoint::RecentSpaces.url(BASE).unwrap().as_str(),
            "https://api.kumospace.com/v1/users/me/recentSpaces?excludeDemo=true"
        );
        assert_eq!(
            Endpoint::SpaceChatConfig {
                space_name: "acme-office".into()
            }
            .url(BASE)
            .unwrap()
            .as_str(),
            "https://api.kumospace.com/v1/spaces/acme-office/chatConfig"
        );
    }

    #[test]
    fn builds_build_mode_requests() {
        let url = |e: Endpoint| (e.method(), e.url(BASE).unwrap().to_string());
        let (space_name, floor_id) = ("acme".to_string(), "f1".to_string());
        assert_eq!(
            url(Endpoint::StockCatalog {
                catalog: Catalog::Furniture,
                next: Some("n2".into())
            }),
            (
                HttpMethod::Get,
                "https://api.kumospace.com/v1/stockFurniture?limit=200&next=n2".into()
            )
        );
        assert_eq!(
            url(Endpoint::StockCatalog {
                catalog: Catalog::Zones,
                next: None
            })
            .1,
            "https://api.kumospace.com/v1/zoneTemplates"
        );
        assert_eq!(
            url(Endpoint::StockCatalog {
                catalog: Catalog::VariantGroups,
                next: None
            })
            .1,
            "https://api.kumospace.com/v1/stockFurnitureVariantGroups?limit=200"
        );
        assert_eq!(
            url(Endpoint::StockCatalog {
                catalog: Catalog::Backgrounds,
                next: None
            })
            .1,
            "https://api.kumospace.com/v1/stockBackgrounds",
            "30 a page: a limit is refused"
        );
        assert_eq!(
            url(Endpoint::UpdateFloor {
                space_name: space_name.clone(),
                floor_id: floor_id.clone()
            }),
            (
                HttpMethod::Put,
                "https://api.kumospace.com/v1/spaces/acme/rooms/f1".into()
            )
        );
        assert_eq!(
            url(Endpoint::CreateFurniture {
                space_name: space_name.clone(),
                floor_id: floor_id.clone()
            }),
            (
                HttpMethod::Post,
                "https://api.kumospace.com/v1/spaces/acme/rooms/f1/furniture/".into()
            )
        );
        assert_eq!(
            url(Endpoint::DeleteFurniture {
                space_name: space_name.clone(),
                floor_id: floor_id.clone(),
                furniture_id: "x".into()
            }),
            (
                HttpMethod::Delete,
                "https://api.kumospace.com/v1/spaces/acme/rooms/f1/furniture/x".into()
            )
        );
        assert_eq!(
            url(Endpoint::DeleteZone {
                space_name: space_name.clone(),
                floor_id: floor_id.clone(),
                zone_id: "z".into(),
                delete_furniture: true
            }),
            (
                HttpMethod::Delete,
                "https://api.kumospace.com/v1/spaces/acme/rooms/f1/zones/z?deleteFurniture=true"
                    .into()
            )
        );
        assert_eq!(
            url(Endpoint::UpdateWall {
                space_name,
                floor_id,
                zone_id: "z".into(),
                wall_id: "w".into()
            }),
            (
                HttpMethod::Put,
                "https://api.kumospace.com/v1/spaces/acme/rooms/f1/zones/z/walls/w".into()
            )
        );
    }

    #[test]
    fn paginated_user_roles_carry_cursor() {
        let url = Endpoint::SpaceUserRoles {
            space_name: "acme-office".into(),
            next: Some("abc".into()),
        }
        .url(BASE)
        .unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.kumospace.com/v1/spaces/acme-office/userRoles?includeSpaceMetadata=true&next=abc"
        );
    }

    #[test]
    fn channel_urls_are_escaped_as_one_segment() {
        let url = Endpoint::SoftDeleteFileMessage {
            channel_url: "space_a/b".into(),
            message_id: "42".into(),
        }
        .url(BASE)
        .unwrap();
        assert_eq!(url.path(), "/v1/chat/channel/space_a%2Fb/file-messages/42");
        for base in ["http://h:1/api", "http://h:1/api/"] {
            let url = Endpoint::SoftDeleteFileMessage {
                channel_url: "x".into(),
                message_id: "1".into(),
            }
            .url(base)
            .unwrap();
            assert_eq!(
                url.path(),
                "/api/v1/chat/channel/x/file-messages/1",
                "{base}"
            );
        }
        assert_eq!(
            Endpoint::SoftDeleteFileMessage {
                channel_url: "x".into(),
                message_id: "1".into()
            }
            .method(),
            HttpMethod::Delete
        );
    }

    #[test]
    fn builds_profile_calendar_and_admin_requests() {
        let profile = Endpoint::UpdateMyProfile {
            space_name: "acme".into(),
        };
        assert_eq!(profile.method(), HttpMethod::Put);
        assert_eq!(
            profile.url(BASE).unwrap().as_str(),
            "https://api.kumospace.com/v1/users/me/profile/acme"
        );
        assert_eq!(Endpoint::UpdateMe.method(), HttpMethod::Put);
        assert_eq!(Endpoint::UpdateMe.url(BASE).unwrap().path(), "/v1/users/me");
        let events = Endpoint::CalendarEvents {
            start: "2026-11-30T23:00:00.000Z".into(),
            end: "2026-12-01T22:59:59.999Z".into(),
        };
        assert_eq!(events.method(), HttpMethod::Get);
        assert_eq!(
            events.url(BASE).unwrap().as_str(),
            "https://api.kumospace.com/v1/calendar/events?startDateTime=2026-11-30T23%3A00%3A00.000Z&endDateTime=2026-12-01T22%3A59%3A59.999Z"
        );
        assert_eq!(Endpoint::BulkInvite.method(), HttpMethod::Post);
        assert_eq!(
            Endpoint::BulkInvite.url(BASE).unwrap().path(),
            "/v1/userInvitations/bulk"
        );
        assert_eq!(
            Endpoint::CreateInvitation.url(BASE).unwrap().path(),
            "/v1/invitations"
        );
        let space = Endpoint::UpdateSpace {
            space_name: "acme".into(),
        };
        assert_eq!(space.method(), HttpMethod::Put);
        assert_eq!(space.url(BASE).unwrap().path(), "/v1/spaces/acme");
    }

    #[test]
    fn parses_pagination_and_errors() {
        let page: Paginated<serde_json::Value> =
            serde_json::from_str(r#"{"items":[1,2],"metadata":{"count":2,"next":null}}"#).unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.metadata.next, None);

        let err = ApiError::from_response(403, r#"{"title":"Nope","detail":"No access"}"#);
        assert_eq!(err.reason, ApiErrorReason::Forbidden);
        assert_eq!(err.title, "Nope");
        let fallback = ApiError::from_response(502, "<html>");
        assert_eq!(fallback.title, "Non-successful response");
        assert_eq!(fallback.reason, ApiErrorReason::Unknown);
    }
}
