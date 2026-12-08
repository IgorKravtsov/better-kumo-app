//! Profile editing as the official web client does it (`ProfilePage`, `SpacePage` bundles, read
//! 2026-12-01; see `docs/kumospace-api.md` §2 "Profile"):
//!
//! - **Name**: `PUT /v1/users/me {displayName}` (1–24 characters), then `updateUser
//!   {displayName}` on the Office socket so the space sees it at once.
//! - **Phone number, job title, about you**: `PUT /v1/users/me/profile/{space}` with all three;
//!   the Office shares profiles as `userProfiles` (`{firebaseUid: profile}`) and
//!   `updateUserProfile` (`{firebaseUid, ...profile}`).
//! - **Time zones** (read only): `userRoles` items carry `spaceMetadata.timeZone`, the
//!   `timeZone` each member's client last connected with.
//! - **Photo**: a 320 × 320 JPEG cropped square, uploaded with the Firebase Storage SDK to
//!   `avatars/{uid}/default.jpg` in `kumospace.appspot.com`; its download URL becomes the
//!   Firebase account's `photoURL` (`accounts:update`). Kumo then sends `updateUser
//!   {avatarUrl}` **(inferred: the web client sends it after its next sign-in refresh)**.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{CoreError, Result};

pub const NAME_MAX: usize = 24;
pub const ABOUT_MAX: usize = 160;
/// The side of the cropped photo, in pixels (the web client's canvas).
pub const PHOTO_SIDE: u32 = 320;
pub const STORAGE_BUCKET: &str = "kumospace.appspot.com";
const STORAGE_HOST: &str = "https://firebasestorage.googleapis.com/v0/b";
const BOUNDARY: &str = "kumo-avatar-3f9c2b7e51d04a68";

/// The per-space profile fields of the web client's "Edit Profile" dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    #[serde(default)]
    pub phone_number: Option<String>,
    #[serde(default)]
    pub job_title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

impl UserProfile {
    /// The request body: every field, empty ones as `""`, as the web form sends them.
    pub fn body(&self) -> Value {
        let f = |v: &Option<String>| v.as_deref().unwrap_or_default().trim().to_string();
        json!({
            "phoneNumber": f(&self.phone_number),
            "jobTitle": f(&self.job_title),
            "description": f(&self.description),
        })
    }

    pub fn check(&self) -> std::result::Result<(), &'static str> {
        if let Some(p) = self.phone_number.as_deref().map(str::trim)
            && !p.is_empty()
            && !p.chars().all(|c| {
                c.is_ascii_digit() || matches!(c, '-' | '\\' | '(' | ')' | '.' | '#' | '+' | ' ')
            })
        {
            return Err("Please use only numbers and the following characters: ( ) . - # +");
        }
        if self
            .description
            .as_deref()
            .is_some_and(|d| d.trim().chars().count() > ABOUT_MAX)
        {
            return Err("\u{201c}About you\u{201d} takes up to 160 characters");
        }
        Ok(())
    }
}

/// A name the web client accepts: trimmed, 1–24 characters.
pub fn check_name(name: &str) -> std::result::Result<String, &'static str> {
    let name = name.trim();
    match name.chars().count() {
        0 => Err("Enter your name"),
        n if n > NAME_MAX => Err("A name takes up to 24 characters"),
        _ => Ok(name.to_string()),
    }
}

/// The Firebase Storage object of a user's photo.
pub fn avatar_path(uid: &str) -> String {
    format!("avatars/{uid}/default.jpg")
}

/// `POST …/o?name=<path>` with `X-Goog-Upload-Protocol: multipart`, as the Storage SDK's
/// `uploadBytes` sends a small file.
pub fn upload_url(bucket: &str, path: &str) -> url::Url {
    let mut url = url::Url::parse(&format!("{STORAGE_HOST}/{bucket}/o")).expect("static url");
    url.query_pairs_mut().append_pair("name", path);
    url
}

/// The `multipart/related` body: the object's metadata as JSON, then the JPEG.
pub fn upload_body(path: &str, jpeg: &[u8]) -> (String, Vec<u8>) {
    let metadata = json!({ "name": path, "fullPath": path, "contentType": "image/jpeg" });
    let mut body = Vec::with_capacity(jpeg.len() + 512);
    body.extend_from_slice(
        format!(
            "--{BOUNDARY}\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{metadata}\r\n\
             --{BOUNDARY}\r\nContent-Type: image/jpeg\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(jpeg);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--").as_bytes());
    (format!("multipart/related; boundary={BOUNDARY}"), body)
}

/// The download URL of an uploaded object, from the upload's answer (`downloadTokens`), as
/// `getDownloadURL` builds it.
pub fn download_url(bucket: &str, answer: &Value) -> Result<String> {
    let path = answer["name"]
        .as_str()
        .ok_or_else(|| CoreError::Decode("no name in the upload answer".into()))?;
    let token = answer["downloadTokens"]
        .as_str()
        .and_then(|t| t.split(',').next())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| CoreError::Decode("no download token in the upload answer".into()))?;
    let mut url = url::Url::parse(&format!("{STORAGE_HOST}/{bucket}/o")).expect("static url");
    url.path_segments_mut().expect("base url").push(path);
    url.query_pairs_mut()
        .append_pair("alt", "media")
        .append_pair("token", token);
    Ok(url.to_string())
}

/// Uploads `jpeg` as the user's photo and returns its download URL.
pub async fn upload_avatar(
    http: &reqwest::Client,
    id_token: &str,
    uid: &str,
    jpeg: Vec<u8>,
) -> Result<String> {
    let path = avatar_path(uid);
    let (content_type, body) = upload_body(&path, &jpeg);
    let res = http
        .post(upload_url(STORAGE_BUCKET, &path))
        .header("Authorization", format!("Firebase {id_token}"))
        .header("X-Goog-Upload-Protocol", "multipart")
        .header("Content-Type", content_type)
        .body(body)
        .send()
        .await?;
    let status = res.status();
    let text = res.text().await?;
    if !status.is_success() {
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(String::from))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
        return Err(CoreError::Storage(message));
    }
    download_url(STORAGE_BUCKET, &serde_json::from_str(&text)?)
}

/// Members' time zones by uid, from `userRoles`' `spaceMetadata.timeZone` (sometimes still
/// URL-encoded); unknown names are dropped.
pub fn member_time_zones(roles: &[Value]) -> std::collections::HashMap<String, jiff::tz::TimeZone> {
    roles
        .iter()
        .filter_map(|r| {
            let uid = r["userId"].as_str()?;
            let raw = r["spaceMetadata"]["timeZone"].as_str()?;
            let name = crate::chat::markdown::percent_decode(raw);
            Some((uid.to_string(), jiff::tz::TimeZone::get(name.trim()).ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_member_time_zones() {
        let roles = [
            json!({"userId": "a", "spaceMetadata": {"timeZone": "America%2FNew_York"}}),
            json!({"userId": "b", "spaceMetadata": {"timeZone": "Asia/Calcutta"}}),
            json!({"userId": "c", "spaceMetadata": {"timeZone": "Mars/Base"}}),
            json!({"userId": "d", "spaceMetadata": {}}),
            json!({"userId": "e"}),
        ];
        let zones = member_time_zones(&roles);
        assert_eq!(zones.len(), 2);
        assert_eq!(zones["a"].iana_name(), Some("America/New_York"));
        assert_eq!(zones["b"].iana_name(), Some("Asia/Calcutta"));
    }

    #[test]
    fn profile_body_has_every_field() {
        let p = UserProfile {
            job_title: Some(" Engineer ".into()),
            ..UserProfile::default()
        };
        assert_eq!(
            p.body(),
            json!({"phoneNumber": "", "jobTitle": "Engineer", "description": ""})
        );
        let parsed: UserProfile =
            serde_json::from_str(r#"{"phoneNumber":"+1 (555) 010-2030","jobTitle":"PM"}"#).unwrap();
        assert_eq!(parsed.phone_number.as_deref(), Some("+1 (555) 010-2030"));
        assert!(parsed.check().is_ok());
    }

    #[test]
    fn checks_like_the_web_form() {
        let phone = |s: &str| UserProfile {
            phone_number: Some(s.into()),
            ..UserProfile::default()
        };
        assert!(phone("").check().is_ok());
        assert!(phone("555.010 #12").check().is_ok());
        assert!(phone("call me").check().is_err());
        let about = UserProfile {
            description: Some("x".repeat(161)),
            ..UserProfile::default()
        };
        assert!(about.check().is_err());
        assert_eq!(check_name("  Amy  "), Ok("Amy".into()));
        assert!(check_name(" ").is_err());
        assert!(check_name(&"a".repeat(25)).is_err());
        assert!(check_name(&"ж".repeat(24)).is_ok());
    }

    #[test]
    fn builds_the_storage_upload() {
        assert_eq!(
            upload_url(STORAGE_BUCKET, &avatar_path("u1")).as_str(),
            "https://firebasestorage.googleapis.com/v0/b/kumospace.appspot.com/o?name=avatars%2Fu1%2Fdefault.jpg"
        );
        let (ct, body) = upload_body("avatars/u1/default.jpg", &[0xff, 0xd8, 0xff]);
        assert!(ct.starts_with("multipart/related; boundary="));
        let boundary = ct.split('=').nth(1).unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains(r#""fullPath":"avatars/u1/default.jpg""#));
        assert!(text.contains("Content-Type: image/jpeg\r\n\r\n"));
        assert!(text.ends_with(&format!("\r\n--{boundary}--")));
        assert!(body.windows(3).any(|w| w == [0xff, 0xd8, 0xff]));
    }

    #[test]
    fn reads_the_download_url() {
        let answer = json!({"name": "avatars/u1/default.jpg", "downloadTokens": "tok-1,tok-2"});
        assert_eq!(
            download_url(STORAGE_BUCKET, &answer).unwrap(),
            "https://firebasestorage.googleapis.com/v0/b/kumospace.appspot.com/o/avatars%2Fu1%2Fdefault.jpg?alt=media&token=tok-1"
        );
        assert!(download_url(STORAGE_BUCKET, &json!({"name": "x"})).is_err());
    }
}
