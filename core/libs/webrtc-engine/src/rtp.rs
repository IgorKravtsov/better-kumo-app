//! The RTP types the engine interface uses, serialised as mediasoup-client and the WebRTC
//! JavaScript API name them (camelCase, absent fields omitted).

use std::fmt;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// A codec or header-extension parameter: SDP fmtp values are numbers when they look like one
/// (sdp-transform's `toIntIfInt`), strings otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Int(i64),
    Float(f64),
    Str(String),
}

impl ParamValue {
    /// sdp-transform's `toIntIfInt`: a number only when `String(Number(v)) === v`.
    pub fn from_sdp(v: &str) -> Self {
        if let Ok(n) = v.parse::<i64>()
            && n.to_string() == v
        {
            return ParamValue::Int(n);
        }
        if let Ok(f) = v.parse::<f64>()
            && f.is_finite()
            && js_number(f) == v
        {
            return ParamValue::Float(f);
        }
        ParamValue::Str(v.to_string())
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            ParamValue::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            ParamValue::Str(s) => Some(s),
            _ => None,
        }
    }

    /// JavaScript truthiness of `Number(value)`.
    pub fn truthy_number(&self) -> bool {
        match self {
            ParamValue::Int(n) => *n != 0,
            ParamValue::Float(f) => *f != 0.0 && !f.is_nan(),
            ParamValue::Str(s) => s.trim().parse::<f64>().map(|f| f != 0.0).unwrap_or(false),
        }
    }
}

fn js_number(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e21 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

impl fmt::Display for ParamValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParamValue::Int(n) => write!(f, "{n}"),
            ParamValue::Float(x) => write!(f, "{}", js_number(*x)),
            ParamValue::Str(s) => write!(f, "{s}"),
        }
    }
}

impl From<i64> for ParamValue {
    fn from(n: i64) -> Self {
        ParamValue::Int(n)
    }
}

impl From<&str> for ParamValue {
    fn from(s: &str) -> Self {
        ParamValue::Str(s.to_string())
    }
}

/// Ordered like a JavaScript object: fmtp lines are written in insertion order.
pub type Parameters = IndexMap<String, ParamValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Audio => "audio",
            MediaKind::Video => "video",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "audio" => Some(MediaKind::Audio),
            "video" => Some(MediaKind::Video),
            _ => None,
        }
    }

    /// The kind of a `audio/...` or `video/...` MIME type.
    pub fn of_mime(mime: &str) -> Option<Self> {
        mime.split_once('/')
            .and_then(|(k, rest)| (!rest.is_empty()).then_some(k))
            .and_then(Self::parse)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Sendrecv,
    Sendonly,
    Recvonly,
    Inactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtxParameters {
    pub ssrc: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RtpEncodingParameters {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssrc: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_payload_type: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtx: Option<RtxParameters>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dtx: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scalability_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bitrate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_framerate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_resolution_down_by: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn param_values_follow_to_int_if_int() {
        assert_eq!(ParamValue::from_sdp("1"), ParamValue::Int(1));
        assert_eq!(
            ParamValue::from_sdp("42e01f"),
            ParamValue::Str("42e01f".into())
        );
        assert_eq!(ParamValue::from_sdp("640032"), ParamValue::Int(640032));
        assert_eq!(ParamValue::from_sdp("007"), ParamValue::Str("007".into()));
        assert_eq!(ParamValue::from_sdp("0.5"), ParamValue::Float(0.5));
        assert_eq!(ParamValue::Int(10).to_string(), "10");
    }

    #[test]
    fn parameters_keep_insertion_order_in_json() {
        let mut p = Parameters::new();
        p.insert("minptime".into(), 10.into());
        p.insert("useinbandfec".into(), 1.into());
        p.insert("a".into(), "x".into());
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"minptime":10,"useinbandfec":1,"a":"x"}"#
        );
    }
}
