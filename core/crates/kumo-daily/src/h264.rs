//! H.264 `profile-level-id` negotiation, ported from `h264-profile-level-id` 2.3.3
//! (ISC, © José Luis Millán / Iñaki Baz Castillo), itself a port of libwebrtc's
//! `h264_profile_level_id.cc`. Used by ortc codec matching.

use crate::rtp::{ParamValue, Parameters};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    ConstrainedBaseline = 1,
    Baseline = 2,
    Main = 3,
    ConstrainedHigh = 4,
    High = 5,
    PredictiveHigh444 = 6,
}

/// Levels; `L1b` is encoded as 0 like the original.
pub type Level = u8;
pub const L1_B: Level = 0;
const L1: Level = 10;
const L3_1: Level = 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfileLevelId {
    pub profile: Profile,
    pub level: Level,
}

const DEFAULT: ProfileLevelId = ProfileLevelId {
    profile: Profile::ConstrainedBaseline,
    level: L3_1,
};

struct BitPattern {
    mask: u8,
    masked_value: u8,
}

impl BitPattern {
    const fn new(s: &[u8; 8]) -> Self {
        Self {
            mask: !byte_mask(b'x', s),
            masked_value: byte_mask(b'1', s),
        }
    }

    fn is_match(&self, value: u8) -> bool {
        self.masked_value == (value & self.mask)
    }
}

const fn byte_mask(c: u8, s: &[u8; 8]) -> u8 {
    let mut out = 0u8;
    let mut i = 0;
    while i < 8 {
        if s[i] == c {
            out |= 1 << (7 - i);
        }
        i += 1;
    }
    out
}

const PATTERNS: [(u8, BitPattern, Profile); 9] = [
    (
        0x42,
        BitPattern::new(b"x1xx0000"),
        Profile::ConstrainedBaseline,
    ),
    (
        0x4d,
        BitPattern::new(b"1xxx0000"),
        Profile::ConstrainedBaseline,
    ),
    (
        0x58,
        BitPattern::new(b"11xx0000"),
        Profile::ConstrainedBaseline,
    ),
    (0x42, BitPattern::new(b"x0xx0000"), Profile::Baseline),
    (0x58, BitPattern::new(b"10xx0000"), Profile::Baseline),
    (0x4d, BitPattern::new(b"0x0x0000"), Profile::Main),
    (0x64, BitPattern::new(b"00000000"), Profile::High),
    (0x64, BitPattern::new(b"00001100"), Profile::ConstrainedHigh),
    (
        0xf4,
        BitPattern::new(b"00000000"),
        Profile::PredictiveHigh444,
    ),
];

pub fn parse_profile_level_id(s: &str) -> Option<ProfileLevelId> {
    const CONSTRAINT_SET3_FLAG: u32 = 0x10;
    if s.len() != 6 {
        return None;
    }
    let numeric = u32::from_str_radix(s, 16).ok()?;
    if numeric == 0 {
        return None;
    }
    let level_idc = (numeric & 0xff) as u8;
    let profile_iop = ((numeric >> 8) & 0xff) as u8;
    let profile_idc = ((numeric >> 16) & 0xff) as u8;
    let level = match level_idc {
        11 => {
            if u32::from(profile_iop) & CONSTRAINT_SET3_FLAG != 0 {
                L1_B
            } else {
                11
            }
        }
        10 | 12 | 13 | 20 | 21 | 22 | 30 | 31 | 32 | 40 | 41 | 42 | 50 | 51 | 52 => level_idc,
        _ => return None,
    };
    PATTERNS
        .iter()
        .find(|(idc, iop, _)| *idc == profile_idc && iop.is_match(profile_iop))
        .map(|(_, _, profile)| ProfileLevelId {
            profile: *profile,
            level,
        })
}

pub fn profile_level_id_to_string(id: ProfileLevelId) -> Option<String> {
    if id.level == L1_B {
        return match id.profile {
            Profile::ConstrainedBaseline => Some("42f00b".into()),
            Profile::Baseline => Some("42100b".into()),
            Profile::Main => Some("4d100b".into()),
            _ => None,
        };
    }
    let prefix = match id.profile {
        Profile::ConstrainedBaseline => "42e0",
        Profile::Baseline => "4200",
        Profile::Main => "4d00",
        Profile::ConstrainedHigh => "640c",
        Profile::High => "6400",
        Profile::PredictiveHigh444 => "f400",
    };
    Some(format!("{prefix}{:02x}", id.level))
}

/// `parseSdpProfileLevelId`: the default (Constrained Baseline 3.1) when absent; `None` when
/// present but invalid. Non-string values are invalid, as in JavaScript.
pub fn parse_sdp_profile_level_id(params: &Parameters) -> Option<ProfileLevelId> {
    match params.get("profile-level-id") {
        None => Some(DEFAULT),
        Some(ParamValue::Str(s)) if s.is_empty() => Some(DEFAULT),
        Some(ParamValue::Str(s)) => parse_profile_level_id(s),
        Some(ParamValue::Int(0)) => Some(DEFAULT),
        Some(_) => None,
    }
}

pub fn is_same_profile(a: &Parameters, b: &Parameters) -> bool {
    match (parse_sdp_profile_level_id(a), parse_sdp_profile_level_id(b)) {
        (Some(x), Some(y)) => x.profile == y.profile,
        _ => false,
    }
}

fn present(params: &Parameters) -> bool {
    match params.get("profile-level-id") {
        None => false,
        Some(ParamValue::Str(s)) => !s.is_empty(),
        Some(ParamValue::Int(n)) => *n != 0,
        Some(ParamValue::Float(f)) => *f != 0.0,
    }
}

fn level_asymmetry_allowed(params: &Parameters) -> bool {
    matches!(
        params.get("level-asymmetry-allowed"),
        Some(ParamValue::Int(1))
    ) || matches!(params.get("level-asymmetry-allowed"), Some(ParamValue::Str(s)) if s == "1")
}

fn is_less_level(a: Level, b: Level) -> bool {
    if a == L1_B {
        return b != L1 && b != L1_B;
    }
    if b == L1_B {
        return a != L1;
    }
    a < b
}

/// `generateProfileLevelIdStringForAnswer`: `Ok(None)` when neither side has a
/// profile-level-id, `Err` on an invalid or mismatching profile.
pub fn generate_profile_level_id_string_for_answer(
    local: &Parameters,
    remote: &Parameters,
) -> Result<Option<String>, &'static str> {
    if !present(local) && !present(remote) {
        return Ok(None);
    }
    let l = parse_sdp_profile_level_id(local).ok_or("invalid local_profile_level_id")?;
    let r = parse_sdp_profile_level_id(remote).ok_or("invalid remote_profile_level_id")?;
    if l.profile != r.profile {
        return Err("H264 Profile mismatch");
    }
    let asymmetry = level_asymmetry_allowed(local) && level_asymmetry_allowed(remote);
    let min = if is_less_level(l.level, r.level) {
        l.level
    } else {
        r.level
    };
    let level = if asymmetry { l.level } else { min };
    Ok(profile_level_id_to_string(ProfileLevelId {
        profile: l.profile,
        level,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, ParamValue)]) -> Parameters {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn parses_known_profiles() {
        assert_eq!(
            parse_profile_level_id("42e01f"),
            Some(ProfileLevelId {
                profile: Profile::ConstrainedBaseline,
                level: 31
            })
        );
        assert_eq!(
            parse_profile_level_id("4d001f").unwrap().profile,
            Profile::Main
        );
        assert_eq!(
            parse_profile_level_id("640c1f").unwrap().profile,
            Profile::ConstrainedHigh
        );
        assert_eq!(parse_profile_level_id("42f00b").unwrap().level, L1_B);
        assert_eq!(parse_profile_level_id("000000"), None);
        assert_eq!(parse_profile_level_id("42e0ff"), None);
    }

    #[test]
    fn answer_takes_min_level_without_asymmetry() {
        let local = params(&[("profile-level-id", "42e01f".into())]);
        let remote = params(&[("profile-level-id", "42e015".into())]);
        assert_eq!(
            generate_profile_level_id_string_for_answer(&local, &remote)
                .unwrap()
                .as_deref(),
            Some("42e015")
        );
        let local = params(&[
            ("profile-level-id", "42e01f".into()),
            ("level-asymmetry-allowed", 1.into()),
        ]);
        let remote = params(&[
            ("profile-level-id", "42e015".into()),
            ("level-asymmetry-allowed", 1.into()),
        ]);
        assert_eq!(
            generate_profile_level_id_string_for_answer(&local, &remote)
                .unwrap()
                .as_deref(),
            Some("42e01f")
        );
        let main = params(&[("profile-level-id", "4d001f".into())]);
        assert!(generate_profile_level_id_string_for_answer(&main, &remote).is_err());
        assert_eq!(
            generate_profile_level_id_string_for_answer(&Parameters::new(), &Parameters::new()),
            Ok(None)
        );
    }
}
