//! mediasoup-client's `Device`: what this client can send and receive against a router.

use crate::ortc::{self, ExtendedRtpCapabilities, OrtcError};
use crate::rtp::{Direction, MediaKind, RtpCapabilities};
use crate::sdp::{SessionDescription, utils::extract_rtp_capabilities};

pub const ABS_CAPTURE_TIME_URI: &str =
    "http://www.webrtc.org/experiments/rtp-hdrext/abs-capture-time";

/// Chrome111's `getLocalRtpCapabilities`: the codecs and header extensions in a local
/// description, normalised, with NACK for Opus and any extra header extensions.
pub fn local_rtp_capabilities(
    sdp: &SessionDescription,
    extra: &[(MediaKind, &str, Direction)],
) -> Result<RtpCapabilities, OrtcError> {
    let mut caps = extract_rtp_capabilities(sdp);
    ortc::validate_rtp_capabilities(&mut caps)?;
    ortc::add_nack_support_for_opus(&mut caps);
    for (kind, uri, direction) in extra {
        ortc::add_header_extension_support(&mut caps, *kind, uri, *direction);
    }
    Ok(caps)
}

#[derive(Debug, Clone)]
pub struct Device {
    /// The router's capabilities; matching may rewrite H.264 parameters in it, and later
    /// matches see that, as in mediasoup-client.
    router: RtpCapabilities,
    recv_rtp_capabilities: RtpCapabilities,
    send_rtp_capabilities: RtpCapabilities,
}

impl Device {
    /// `Device.load()` with the native capabilities from a recvonly and a sendonly offer.
    pub fn load(
        router: &RtpCapabilities,
        mut native_recv: RtpCapabilities,
        mut native_send: RtpCapabilities,
    ) -> Result<Self, OrtcError> {
        let mut router = router.clone();
        ortc::validate_rtp_capabilities(&mut router)?;
        ortc::validate_rtp_capabilities(&mut native_recv)?;
        ortc::validate_rtp_capabilities(&mut native_send)?;
        let recv_ext = ortc::get_extended_rtp_capabilities(&mut native_recv, &mut router, false);
        let mut recv_rtp_capabilities = ortc::get_recv_rtp_capabilities(&recv_ext);
        ortc::validate_rtp_capabilities(&mut recv_rtp_capabilities)?;
        let send_ext = ortc::get_extended_rtp_capabilities(&mut native_send, &mut router, false);
        let mut send_rtp_capabilities = ortc::get_send_rtp_capabilities(&send_ext);
        ortc::validate_rtp_capabilities(&mut send_rtp_capabilities)?;
        Ok(Self {
            router,
            recv_rtp_capabilities,
            send_rtp_capabilities,
        })
    }

    /// What we send to the SFU in `recv-track` (`device.rtpCapabilities`).
    pub fn rtp_capabilities(&self) -> &RtpCapabilities {
        &self.recv_rtp_capabilities
    }

    pub fn send_rtp_capabilities(&self) -> &RtpCapabilities {
        &self.send_rtp_capabilities
    }

    pub fn can_produce(&self, kind: MediaKind) -> bool {
        ortc::can_send(kind, &self.send_rtp_capabilities)
    }

    /// `getSendExtendedRtpCapabilities` for the native capabilities of the current offer.
    pub fn send_extended(&mut self, native: &mut RtpCapabilities) -> ExtendedRtpCapabilities {
        ortc::get_extended_rtp_capabilities(native, &mut self.router, false)
    }
}
