pub mod audio;
pub mod config;
pub mod detector;
mod list;
pub mod model;
pub mod module;
pub mod page;
pub mod pcm;
pub mod recording;
mod service;
pub mod storage;
pub mod title;
pub mod transcript;

pub use config::MeetingsConfig;
pub use list::{MAX_LABEL_CHARS, MeetingEntry, MeetingState, STOPPED_FILE, label_text};
pub use module::{Module, ModuleState, ProcessTranscriber, Transcribe};
pub use page::MeetingPage;
pub use service::{
    ANNOUNCEMENT, Activity, Meetings, MeetingsDeps, MeetingsStatus, PAUSE_FILE, PauseFor,
    Transcription, eta_text,
};
pub use storage::AudioUsage;
pub use title::{TitleConfig, TitleProvider};
