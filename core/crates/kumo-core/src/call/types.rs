use super::network::NetworkQuality;
use crate::desktop::Presence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallSource {
    Office,
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallFailure {
    TakenOver,
    TokenRetriesExhausted,
    DesktopNotInCall,
    RelayUnreachable,
    Media { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallPhase {
    Idle,
    Waiting,
    Joining,
    Joined,
    Failed { reason: CallFailure },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTile {
    pub key: String,
    pub participant_id: Option<String>,
    pub name: String,
    pub avatar: String,
    pub presence: Presence,
    pub is_local: bool,
    pub in_call: bool,
    pub mic_on: bool,
    pub has_camera: bool,
    pub has_screen: bool,
    pub speaking: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallView {
    pub phase: CallPhase,
    pub source: Option<CallSource>,
    pub room_name: String,
    pub mic_on: bool,
    pub camera_on: bool,
    pub tiles: Vec<CallTile>,
    /// Everyone in the call with their microphone off (census keys), not only the people you
    /// hear: the official app marks them all, from the call's presence.
    pub muted: Vec<String>,
    pub active_speaker: Option<String>,
    /// Your connection, from the call's packet loss; `None` until measured.
    pub network: Option<NetworkQuality>,
    /// The official app shows media from people out of earshot too.
    pub beyond: Vec<FarMedia>,
    /// Everyone in the call, near or far, as (call session id, census key): what the call
    /// tells by session (who started a recording) is shown on the person.
    pub sessions: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FarMedia {
    pub key: String,
    pub participant_id: String,
    pub has_camera: bool,
    pub has_screen: bool,
}

impl CallView {
    pub fn idle() -> Self {
        Self {
            phase: CallPhase::Idle,
            source: None,
            room_name: String::new(),
            mic_on: false,
            camera_on: false,
            tiles: Vec::new(),
            muted: Vec::new(),
            active_speaker: None,
            network: None,
            beyond: Vec::new(),
            sessions: Vec::new(),
        }
    }
}

impl Default for CallView {
    fn default() -> Self {
        Self::idle()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mate {
    pub key: String,
    pub name: String,
    pub avatar: String,
    pub presence: Presence,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallZone {
    pub room_name: String,
    pub me: Option<Mate>,
    pub mates: Vec<Mate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub url: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub lease_id: String,
    pub credentials: Credentials,
    pub room_name: String,
    pub peers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffFailure {
    NotInCall,
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenewOutcome {
    Renewed,
    Stale,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaParticipant {
    pub id: String,
    pub user_id: Option<String>,
    pub user_name: Option<String>,
    pub is_local: bool,
    pub mic_on: bool,
    pub has_camera: bool,
    pub has_screen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioLevel {
    pub participant_id: String,
    pub level: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaEvent {
    Joined,
    JoinFailed {
        code: String,
        message: String,
    },
    Left,
    Error {
        message: String,
    },
    Participants(Vec<MediaParticipant>),
    AudioLevels(Vec<AudioLevel>),
    /// Your connection's quality, measured every [`super::NETWORK_SAMPLE_EVERY`].
    Network(NetworkQuality),
}

pub fn is_token_problem(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("exp-token")
        || m.contains("unauthorized")
        || (m.contains("token") && m.contains("invalid"))
}
