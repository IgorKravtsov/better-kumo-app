//! Kumospace's own recordings, as the official web client does them (`SpacePage`,
//! `permissions`, `useDownloadRecording` and `RecordingDownloadPage` bundles, read
//! 2026-12-01; `docs/kumospace-api.md` "Recordings").
//!
//! A recording is a Daily **cloud recording** of the Floor's call: Record in the dock asks the
//! SFU (`start-cloud-recording`, see `kumo-daily`) to record the people in earshot at
//! 1920×1080, 30 fps, in a grid; Daily answers with a `recordingId`, which the client then
//! registers with `POST /v1/recordings {id, spaceName, roomId, recordingGroupId?}`. Stopping
//! sends `stop-cloud-recording {instanceId}` and `POST /v1/recordings/{id}/stop`. Kumospace
//! keeps the file 30 days; the Recordings tab lists `GET /v1/recordings/spaces/{space}` (the
//! finished ones, newest first) and downloads through a 5-second link from
//! `GET /v1/recordings/{id}/accessLink?valid_for_secs=5`.
//!
//! Recording needs a paid space (the feature `recording`) and a Daily token that may record.

use serde::Deserialize;
use serde_json::{Value, json};

/// One recording from `GET /v1/recordings/spaces/{space}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub id: String,
    #[serde(default)]
    pub status: Option<String>,
    /// Seconds since the epoch.
    #[serde(default)]
    pub start_timestamp: Option<f64>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// The Floor it was made on.
    #[serde(default)]
    pub room_id: Option<String>,
    /// Who recorded it.
    #[serde(default)]
    pub firebase_uid: Option<String>,
    #[serde(default)]
    pub shared_with_firebase_uids: Vec<String>,
    #[serde(default)]
    pub recording_group_id: Option<String>,
}

impl Recording {
    pub fn finished(&self) -> bool {
        self.status.as_deref() == Some("finished")
    }

    /// `mm:ss`, or `HH:mm:ss` from an hour on, as the Recordings tab shows it.
    pub fn duration_label(&self) -> Option<String> {
        let d = self.duration.filter(|d| d.is_finite() && *d >= 0.0)? as u64;
        let (h, m, s) = (d / 3600, d / 60 % 60, d % 60);
        Some(if h > 0 {
            format!("{h:02}:{m:02}:{s:02}")
        } else {
            format!("{m:02}:{s:02}")
        })
    }
}

/// The Recordings tab's list: finished recordings, newest first (by start, else by Floor).
pub fn finished(list: Vec<Recording>) -> Vec<Recording> {
    let mut out: Vec<Recording> = list.into_iter().filter(Recording::finished).collect();
    out.sort_by(|a, b| match (a.start_timestamp, b.start_timestamp) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        _ => b.room_id.cmp(&a.room_id),
    });
    out
}

/// The list from the endpoint: an array, or `{items: [...]}`; entries Kumo cannot read are
/// skipped.
pub fn parse_list(v: Value) -> Vec<Recording> {
    let items = match v {
        Value::Array(a) => a,
        Value::Object(mut o) => match o.remove("items") {
            Some(Value::Array(a)) => a,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    items
        .into_iter()
        .filter_map(|i| serde_json::from_value(i).ok())
        .collect()
}

/// `POST /v1/recordings`'s body, once Daily says the recording started.
pub fn register_body(
    recording_id: &str,
    space_name: &str,
    floor_id: &str,
    group_id: Option<&str>,
) -> Value {
    let mut body = json!({ "id": recording_id, "spaceName": space_name, "roomId": floor_id });
    if let Some(g) = group_id {
        body["recordingGroupId"] = json!(g);
    }
    body
}

/// The download link in `accessLink`'s answer.
pub fn access_link(answer: &Value) -> Option<String> {
    answer["accessLink"]
        .as_str()
        .filter(|s| s.starts_with("https://"))
        .map(String::from)
}

/// The recording's layout for Daily, as the web client's `I(sessionIds, hasScreenshare)`:
/// everyone recorded in a grid (one person alone, a screen share picture-in-picture).
pub fn layout(session_ids: &[String], screen_share: bool) -> Value {
    let single = session_ids.len() == 1;
    let margin = if single || screen_share { 0 } else { 1 };
    let mode = if screen_share {
        "pip"
    } else if single {
        "single"
    } else {
        "grid"
    };
    json!({
        "preset": "custom",
        "participants": { "video": session_ids, "audio": session_ids },
        "composition_params": {
            "mode": mode,
            "videoSettings.showParticipantLabels": true,
            "videoSettings.roundedCorners": true,
            "videoSettings.scaleMode": "fit",
            "videoSettings.placeholder.bgColor": "rgb(0, 0, 0)",
            "videoSettings.preferScreenshare": true,
            "videoSettings.highlight.color": "rgb(146, 219, 123)",
            "videoSettings.margin.left_gu": margin,
            "videoSettings.margin.right_gu": margin,
            "videoSettings.margin.top_gu": margin,
            "videoSettings.margin.bottom_gu": if single || screen_share { 0 } else { 2 },
            "videoSettings.pip.position": "bottom-right",
            "videoSettings.pip.height_gu": 6,
            "videoSettings.pip.margin_gu": 1,
            "videoSettings.pip.sharpCornersOnMain": true,
        }
    })
}

/// What `startRecording` hands Daily: 1920×1080 at 30 fps, the layout, and a new instance id.
pub fn start_settings(instance_id: &str, session_ids: &[String], screen_share: bool) -> Value {
    json!({
        "width": 1920,
        "height": 1080,
        "fps": 30,
        "layout": layout(session_ids, screen_share),
        "instanceId": instance_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_finished_recordings_newest_first() {
        let list = parse_list(json!([
            {"id": "r1", "status": "finished", "startTimestamp": 100.0, "duration": 75, "roomId": "f1",
             "firebaseUid": "u1", "sharedWithFirebaseUids": ["u2"]},
            {"id": "r2", "status": "in-progress", "startTimestamp": 300.0},
            {"id": "r3", "status": "finished", "startTimestamp": 200.0, "duration": 3725},
            {"nope": true}
        ]));
        assert_eq!(list.len(), 3);
        let shown = finished(list);
        assert_eq!(
            shown.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["r3", "r1"]
        );
        assert_eq!(shown[0].duration_label().as_deref(), Some("01:02:05"));
        assert_eq!(shown[1].duration_label().as_deref(), Some("01:15"));
        assert_eq!(shown[1].shared_with_firebase_uids, ["u2"]);
        assert_eq!(parse_list(json!({"items": [{"id": "x"}]})).len(), 1);
    }

    #[test]
    fn requests_match_the_web_client() {
        assert_eq!(
            register_body("rec-1", "acme", "f1", None),
            json!({"id": "rec-1", "spaceName": "acme", "roomId": "f1"})
        );
        assert_eq!(
            register_body("rec-1", "acme", "f1", Some("g"))["recordingGroupId"],
            "g"
        );
        assert_eq!(
            access_link(&json!({"accessLink": "https://dl.example/x"})).as_deref(),
            Some("https://dl.example/x")
        );
        assert_eq!(access_link(&json!({"accessLink": "file:///etc"})), None);
        let one = layout(&["s1".into()], false);
        assert_eq!(one["composition_params"]["mode"], "single");
        assert_eq!(
            one["composition_params"]["videoSettings.margin.bottom_gu"],
            0
        );
        let grid = layout(&["s1".into(), "s2".into()], false);
        assert_eq!(grid["composition_params"]["mode"], "grid");
        assert_eq!(
            grid["composition_params"]["videoSettings.margin.left_gu"],
            1
        );
        assert_eq!(grid["participants"]["audio"], json!(["s1", "s2"]));
        assert_eq!(
            layout(&["s1".into(), "s2".into()], true)["composition_params"]["mode"],
            "pip"
        );
        let s = start_settings("inst", &["s1".into()], false);
        assert_eq!(
            (s["width"].clone(), s["fps"].clone()),
            (json!(1920), json!(30))
        );
        assert_eq!(s["instanceId"], "inst");
    }
}
