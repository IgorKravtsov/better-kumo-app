//! Daily cloud recording over the SFU, as daily-js 0.92.2's call machine does it
//! (`startCloudMP4Recording` / `stopCloudMP4Recording`, read 2026-12-01): a soup request
//! `start-cloud-recording {joinToken, width, height, fps, layout, instanceId, …}`, and
//! `stop-cloud-recording {instanceId}`. The SFU then reports, as a soup notification with
//! `action`: `start-cloud-recording {recordingId, layout, startedBy, instanceId}` once it
//! records, `stop-cloud-recording {instanceId}` when it stopped, and
//! `cloud-recording-error {errorMsg, instanceId, recordingId}`. Whether a token may record is
//! Daily's (`enable_recording` on the room or token); Kumospace's web client registers the
//! recording with its own API afterwards.

use serde_json::{Value, json};

pub const START_CLOUD_RECORDING: &str = "start-cloud-recording";
pub const STOP_CLOUD_RECORDING: &str = "stop-cloud-recording";
pub const CLOUD_RECORDING_ERROR: &str = "cloud-recording-error";

/// What the SFU says about a recording.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordingEvent {
    Started {
        recording_id: String,
        instance_id: String,
        /// The Daily session id of whoever started it.
        started_by: Option<String>,
        /// The Daily session ids whose video is recorded (`layout.participants.video`).
        recorded: Vec<String>,
    },
    Stopped {
        instance_id: String,
    },
    Error {
        instance_id: Option<String>,
        message: String,
    },
}

/// A soup notification's recording news, if it is one.
pub fn parse(data: &Value) -> Option<RecordingEvent> {
    let s = |k: &str| data.get(k).and_then(Value::as_str).map(String::from);
    match data.get("action")?.as_str()? {
        START_CLOUD_RECORDING => Some(RecordingEvent::Started {
            recording_id: s("recordingId")?,
            instance_id: s("instanceId").unwrap_or_default(),
            started_by: s("startedBy"),
            recorded: data
                .pointer("/layout/participants/video")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default(),
        }),
        STOP_CLOUD_RECORDING => Some(RecordingEvent::Stopped {
            instance_id: s("instanceId").unwrap_or_default(),
        }),
        CLOUD_RECORDING_ERROR => Some(RecordingEvent::Error {
            instance_id: s("instanceId"),
            message: s("errorMsg").unwrap_or_else(|| "recording failed".into()),
        }),
        _ => None,
    }
}

/// `start-cloud-recording`'s data: the caller's settings (size, fps, layout, `instanceId`)
/// with the meeting token.
pub fn start_request(join_token: &str, settings: Value) -> Value {
    let mut body = settings;
    body["joinToken"] = json!(join_token);
    body
}

pub fn stop_request(instance_id: &str) -> Value {
    json!({ "instanceId": instance_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_recording_notifications() {
        let started = json!({"action": "start-cloud-recording", "recordingId": "rec-1",
            "instanceId": "i1", "startedBy": "s-me",
            "layout": {"preset": "custom", "participants": {"video": ["s-me", "s-amy"]}}});
        assert_eq!(
            parse(&started),
            Some(RecordingEvent::Started {
                recording_id: "rec-1".into(),
                instance_id: "i1".into(),
                started_by: Some("s-me".into()),
                recorded: vec!["s-me".into(), "s-amy".into()],
            })
        );
        assert_eq!(
            parse(&json!({"action": "stop-cloud-recording", "instanceId": "i1"})),
            Some(RecordingEvent::Stopped {
                instance_id: "i1".into()
            })
        );
        assert!(matches!(
            parse(&json!({"action": "cloud-recording-error", "errorMsg": "nope"})),
            Some(RecordingEvent::Error { message, .. }) if message == "nope"
        ));
        assert_eq!(parse(&json!({"action": "start-rtmp-streaming"})), None);
        assert_eq!(parse(&json!({"tracks": []})), None);
    }

    #[test]
    fn requests_match_daily_js() {
        let settings = json!({"width": 1920, "instanceId": "i1",
            "layout": {"participants": {"video": ["s1"]}}});
        let r = start_request("tok", settings);
        assert_eq!(r["joinToken"], "tok");
        assert_eq!(r["instanceId"], "i1");
        assert_eq!(r["width"], 1920);
        assert_eq!(r["layout"]["participants"]["video"], json!(["s1"]));
        assert_eq!(stop_request("i1"), json!({"instanceId": "i1"}));
    }
}
