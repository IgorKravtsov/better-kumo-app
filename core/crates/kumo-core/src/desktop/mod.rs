mod agents;
mod api;
mod client;
pub mod control;
mod framing;
mod local_mcp;
mod nearby;
mod page;
mod state;

pub use crate::chat::notifications::{
    KindsRequest, MyStatus, NotificationKinds, NotificationProfile, NotificationsRequest,
    StatusSignals,
};
pub use agents::{
    AGENT_ACCESS_FILE, AI_NOTE_FILE, AUTO_UPDATE_FILE, AgentAccess, AiNote, AutoUpdate,
    DEFAULT_AI_NOTE,
};
pub(crate) use agents::{config_path, save_atomically};
pub use api::{
    AgentsRequest, DEFAULT_NTFY_SERVER, DeviceRequest, Diagnostics, FloorRequest, FollowRequest,
    Handoff, JoinPersonRequest, LeaseRequest, MAX_WEBHOOK_URLS, MediaRequest, MirroringRequest,
    MoveRequest, NtfyRequest, NtfyTarget, NudgeRequest, OkReply, RELAY_API, RelayCompatibility,
    RelayError, RelayStatus, StatusRequest, ViewingRequest, WebhookInfo, WebhookRequest,
    ZoneRequest, ntfy_server_from_input, routes,
};
pub use client::{RelayClient, RelayPairing};
pub use framing::Rect;
pub use local_mcp::{
    LOCAL_MCP_FILE, LOCAL_MCP_LISTEN, LOCAL_MCP_SERVER_FILE, LocalMcp, LocalMcpServer,
};
pub use nearby::{NearbyChat, NearbyChatRequest, NearbyMessage, NearbyRoom};
pub use page::PageError;
pub use state::{
    DesktopCall, DesktopFloor, DesktopPerson, DesktopRoomCall, DesktopSelf, DesktopState,
    DesktopTarget, DesktopZone, Presence,
};
