//! mediasoup-client's send and receive transports with the Chrome111 (Unified Plan) handler,
//! over any WebRTC engine that implements [`PeerConnection`].
//! Ported from mediasoup-client 3.21.0 (ISC License, Copyright © 2015, Iñaki Baz Castillo).

use std::collections::HashMap;
use std::future::Future;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::device::{ABS_CAPTURE_TIME_URI, Device, local_rtp_capabilities};
use crate::ortc;
use crate::rtp::{
    Direction, DtlsParameters, DtlsRole, IceCandidate, IceParameters, MediaKind,
    RtpCodecCapability, RtpEncodingParameters, RtpParameters,
};
use crate::sdp::remote::{CodecOptions, RemoteSdp};
use crate::sdp::utils::{
    apply_codec_parameters, extract_dtls_parameters, get_cname, get_rtp_encodings, msid_stream_id,
};
use crate::sdp::{self};

#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum TransportError {
    #[error("webrtc: {0}")]
    Engine(String),
    #[error("ortc: {0}")]
    Ortc(#[from] ortc::OrtcError),
    #[error("sdp: {0}")]
    Sdp(#[from] sdp::utils::SdpError),
    #[error("{0}")]
    State(String),
    #[error("cannot consume this producer")]
    Unsupported,
    #[error("signalling: {0}")]
    Signal(String),
}

pub type Result<T> = std::result::Result<T, TransportError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdpType {
    Offer,
    Answer,
}

/// `transportOptions` from `create-transport`, plus our ICE servers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportOptions {
    pub id: String,
    pub ice_parameters: IceParameters,
    pub ice_candidates: Vec<IceCandidate>,
    pub dtls_parameters: DtlsParameters,
}

/// The parts of `RTCPeerConnection` mediasoup-client's Chrome111 handler uses.
/// Transceivers are addressed by the index `add_send_transceiver` returns, or by mid.
pub trait PeerConnection: Send + Sync {
    type Track: Clone + Send + Sync;
    type RemoteTrack: Clone + Send + Sync;

    fn add_send_transceiver(
        &self,
        track: &Self::Track,
        stream_id: &str,
        encodings: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize>;
    /// `addTransceiver(kind, {direction: "recvonly"})`, for clients that offer to receive
    /// (Agora's gateway); mediasoup's flow never needs it.
    fn add_recv_transceiver(&self, kind: MediaKind) -> Result<()> {
        let _ = kind;
        Err(TransportError::Unsupported)
    }
    fn create_offer(&self) -> impl Future<Output = Result<String>> + Send;
    fn create_answer(&self) -> impl Future<Output = Result<String>> + Send;
    fn set_local_description(
        &self,
        kind: SdpType,
        sdp: String,
    ) -> impl Future<Output = Result<()>> + Send;
    fn set_remote_description(
        &self,
        kind: SdpType,
        sdp: String,
    ) -> impl Future<Output = Result<()>> + Send;
    fn local_description(&self) -> Option<String>;
    fn transceiver_mid(&self, index: usize) -> Option<String>;
    fn remote_track(&self, mid: &str) -> Option<Self::RemoteTrack>;
    fn set_direction(&self, mid: &str, direction: Direction) -> Result<()>;
    /// `sender.replaceTrack(null)` and `pc.removeTrack(sender)`.
    fn remove_sender(&self, mid: &str) -> Result<()>;
    fn stop_transceiver(&self, mid: &str) -> Result<()>;
    fn close(&self);
    /// The connection failed (ICE or DTLS gave up); `false` when the engine cannot tell.
    fn failed(&self) -> bool {
        false
    }
    /// RTP counters summed over the connection's streams (`getStats()`), for the network
    /// quality; `None` when the engine has none.
    fn packet_counts(&self) -> impl Future<Output = Option<PacketCounts>> + Send {
        async { None }
    }
}

/// Cumulative RTP counters of a connection (WebRTC's `inbound-rtp`, `outbound-rtp` and
/// `remote-inbound-rtp` stats summed over its streams).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketCounts {
    pub received: u64,
    /// Lost on the way to us (may go negative with duplicates, as in WebRTC).
    pub lost: i64,
    pub sent: u64,
    /// Lost on the way from us, as the far end reports it.
    pub remote_lost: i64,
}

/// `connect-transport`: sends our DTLS parameters to the SFU.
pub trait Connector: Send + Sync {
    fn connect(&self, transport_id: String, dtls: DtlsParameters)
    -> BoxFuture<'static, Result<()>>;
}

async fn setup_transport(
    id: &str,
    remote: &mut RemoteSdp,
    forced: Option<DtlsRole>,
    local: &sdp::SessionDescription,
    connector: &dyn Connector,
) -> Result<()> {
    let mut dtls = extract_dtls_parameters(local)?;
    let role = forced.unwrap_or(DtlsRole::Client);
    dtls.role = Some(role);
    remote.update_dtls_role(if role == DtlsRole::Client {
        DtlsRole::Server
    } else {
        DtlsRole::Client
    });
    connector.connect(id.to_string(), dtls).await
}

fn forced_role(dtls: &DtlsParameters) -> Option<DtlsRole> {
    match dtls.role {
        Some(DtlsRole::Server) => Some(DtlsRole::Client),
        Some(DtlsRole::Client) => Some(DtlsRole::Server),
        _ => None,
    }
}

/// What to produce.
pub struct ProduceOptions<'a, T> {
    pub track: &'a T,
    pub track_id: &'a str,
    pub kind: MediaKind,
    pub encodings: Option<Vec<RtpEncodingParameters>>,
    pub codec_options: Option<CodecOptions>,
    pub codec: Option<RtpCodecCapability>,
}

/// A producer's local result: its mid and the RTP parameters for `send-track`.
#[derive(Debug, Clone, PartialEq)]
pub struct Produced {
    pub local_id: String,
    pub rtp_parameters: RtpParameters,
}

pub struct SendTransport<P: PeerConnection> {
    id: String,
    pc: P,
    remote: RemoteSdp,
    ready: bool,
    forced: Option<DtlsRole>,
    stream_id: String,
    senders: HashMap<String, usize>,
    broken: bool,
}

impl<P: PeerConnection> SendTransport<P> {
    pub fn new(options: TransportOptions, pc: P, stream_id: impl Into<String>) -> Self {
        let forced = forced_role(&options.dtls_parameters);
        Self {
            id: options.id,
            pc,
            remote: RemoteSdp::new(
                options.ice_parameters,
                options.ice_candidates,
                options.dtls_parameters,
            ),
            ready: false,
            forced,
            stream_id: stream_id.into(),
            senders: HashMap::new(),
            broken: false,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn pc(&self) -> &P {
        &self.pc
    }

    /// A [`Self::produce`] failed half way: the connection may hold a sender, and a local
    /// m-section, that the remote SDP lacks, so a later `produce` would misread its offer.
    /// Close the transport and make a new one.
    pub fn is_broken(&self) -> bool {
        self.broken
    }

    /// Chrome111 `send()` followed by Transport's normalisation; the caller then sends
    /// `send-track` with the returned parameters.
    pub async fn produce(
        &mut self,
        device: &mut Device,
        mut opts: ProduceOptions<'_, P::Track>,
        connector: &dyn Connector,
    ) -> Result<Produced> {
        for e in opts.encodings.iter_mut().flatten() {
            e.active = Some(e.active != Some(false));
        }
        if let Some(encodings) = opts.encodings.as_mut().filter(|e| e.len() > 1) {
            let max_temporal = encodings
                .iter()
                .map(|e| {
                    e.scalability_mode
                        .as_deref()
                        .map(temporal_layers)
                        .unwrap_or(3)
                })
                .max()
                .unwrap_or(1)
                .max(1);
            for (idx, e) in encodings.iter_mut().enumerate() {
                e.rid = Some(format!("r{idx}"));
                e.scalability_mode = Some(format!("L1T{max_temporal}"));
            }
        }
        let next = self.remote.next_media_section_idx();
        let index =
            self.pc
                .add_send_transceiver(opts.track, &self.stream_id, opts.encodings.as_deref())?;
        let result: Result<Produced> = async {
            let offer = self.pc.create_offer().await?;
            let local = sdp::parse(&offer);
            if local.extmap_allow_mixed.is_some() {
                self.remote.set_session_extmap_allow_mixed();
            }
            let mut native = local_rtp_capabilities(
                &local,
                &[(opts.kind, ABS_CAPTURE_TIME_URI, Direction::Sendonly)],
            )?;
            let ext = device.send_extended(&mut native);
            let mut sending = ortc::get_sending_rtp_parameters(opts.kind, &ext);
            sending.codecs = ortc::reduce_codecs(&sending.codecs, opts.codec.as_ref())?;
            let mut sending_remote = ortc::get_sending_remote_rtp_parameters(opts.kind, &ext);
            sending_remote.codecs =
                ortc::reduce_codecs(&sending_remote.codecs, opts.codec.as_ref())?;
            if !self.ready {
                setup_transport(&self.id, &mut self.remote, self.forced, &local, connector).await?;
                self.ready = true;
            }
            self.pc.set_local_description(SdpType::Offer, offer).await?;
            let mid = self
                .pc
                .transceiver_mid(index)
                .ok_or_else(|| TransportError::State("transceiver has no mid".into()))?;
            sending.mid = Some(mid.clone());
            let local = sdp::parse(&self.pc.local_description().unwrap_or_default());
            let offer_media = local.media.get(next.idx).cloned().ok_or_else(|| {
                TransportError::State("no local m-section for the new sender".into())
            })?;
            sending.rtcp.cname = Some(get_cname(&offer_media));
            sending.msid = Some(format!("{} {}", self.stream_id, opts.track_id));
            sending.encodings = match opts.encodings {
                None => get_rtp_encodings(&offer_media, sending.codecs.len())?,
                Some(given) if given.len() == 1 => {
                    let mut parsed = get_rtp_encodings(&offer_media, sending.codecs.len())?;
                    merge_encoding(&mut parsed[0], &given[0]);
                    parsed
                }
                Some(given) => given,
            };
            self.remote
                .send(
                    &offer_media,
                    next.reuse_mid.as_deref(),
                    &mut sending,
                    &sending_remote,
                    opts.codec_options.as_ref(),
                )
                .map_err(TransportError::State)?;
            let answer = self.remote.get_sdp();
            self.pc
                .set_remote_description(SdpType::Answer, answer)
                .await?;
            self.senders.insert(mid.clone(), index);
            ortc::validate_rtp_parameters(&mut sending)?;
            Ok(Produced {
                local_id: mid,
                rtp_parameters: sending,
            })
        }
        .await;
        if result.is_err() {
            self.broken = true;
            if let Some(mid) = self.pc.transceiver_mid(index) {
                let _ = self.pc.stop_transceiver(&mid);
            }
        }
        result
    }

    async fn renegotiate(&mut self) -> Result<()> {
        let offer = self.pc.create_offer().await?;
        self.pc.set_local_description(SdpType::Offer, offer).await?;
        let answer = self.remote.get_sdp();
        self.pc
            .set_remote_description(SdpType::Answer, answer)
            .await
    }

    /// `pauseSending`.
    pub async fn pause(&mut self, local_id: &str) -> Result<()> {
        self.pc.set_direction(local_id, Direction::Inactive)?;
        self.remote
            .pause_media_section(local_id)
            .map_err(TransportError::State)?;
        self.renegotiate().await
    }

    /// `resumeSending`.
    pub async fn resume(&mut self, local_id: &str) -> Result<()> {
        self.remote
            .resume_media_section(local_id)
            .map_err(TransportError::State)?;
        self.pc.set_direction(local_id, Direction::Sendonly)?;
        self.renegotiate().await
    }

    /// `stopSending`.
    pub async fn stop(&mut self, local_id: &str) -> Result<()> {
        self.pc.remove_sender(local_id)?;
        if self
            .remote
            .close_media_section(local_id)
            .map_err(TransportError::State)?
        {
            let _ = self.pc.stop_transceiver(local_id);
        }
        self.renegotiate().await?;
        self.senders.remove(local_id);
        Ok(())
    }

    pub fn close(&self) {
        self.pc.close();
    }
}

fn temporal_layers(mode: &str) -> u32 {
    // `parseScalabilityMode`: L<s>T<t>, default 1.
    mode.split_once('T')
        .and_then(|(_, t)| {
            t.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .unwrap_or(1)
}

fn merge_encoding(into: &mut RtpEncodingParameters, from: &RtpEncodingParameters) {
    macro_rules! take {
        ($($f:ident),*) => { $( if from.$f.is_some() { into.$f = from.$f.clone(); } )* };
    }
    take!(
        ssrc,
        rid,
        codec_payload_type,
        rtx,
        dtx,
        scalability_mode,
        active,
        max_bitrate,
        max_framerate,
        scale_resolution_down_by
    );
}

/// What the SFU says to consume (`consumerParameters` of `recv-track`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsumerParameters {
    pub id: String,
    pub producer_id: String,
    pub kind: MediaKind,
    pub rtp_parameters: RtpParameters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Consumed<T> {
    pub local_id: String,
    pub track: Option<T>,
    pub rtp_parameters: RtpParameters,
}

pub struct RecvTransport<P: PeerConnection> {
    id: String,
    pc: P,
    remote: RemoteSdp,
    ready: bool,
    forced: Option<DtlsRole>,
    receivers: HashMap<String, String>,
    probator_created: bool,
}

impl<P: PeerConnection> RecvTransport<P> {
    pub fn new(options: TransportOptions, pc: P) -> Self {
        let forced = forced_role(&options.dtls_parameters);
        Self {
            id: options.id,
            pc,
            remote: RemoteSdp::new(
                options.ice_parameters,
                options.ice_candidates,
                options.dtls_parameters,
            ),
            ready: false,
            forced,
            receivers: HashMap::new(),
            probator_created: false,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn pc(&self) -> &P {
        &self.pc
    }

    /// `Transport.consume()` → Chrome111 `receive()`, then the RTP probator after the first
    /// video consumer.
    pub async fn consume(
        &mut self,
        device: &Device,
        params: &ConsumerParameters,
        connector: &dyn Connector,
    ) -> Result<Consumed<P::RemoteTrack>> {
        let mut rtp = params.rtp_parameters.clone();
        ortc::validate_rtp_parameters(&mut rtp)?;
        if !ortc::can_receive(&rtp, device.rtp_capabilities()) {
            return Err(TransportError::Unsupported);
        }
        let local_id = self
            .receive(
                params.kind,
                &rtp,
                &params.id,
                params.stream_id.as_deref(),
                connector,
            )
            .await?;
        let track = self.pc.remote_track(&local_id);
        if params.kind == MediaKind::Video
            && !self.probator_created
            && let Ok(probator) = ortc::generate_probator_rtp_parameters(&rtp)
            && self
                .receive(MediaKind::Video, &probator, "probator", None, connector)
                .await
                .is_ok()
        {
            self.probator_created = true;
        }
        Ok(Consumed {
            local_id,
            track,
            rtp_parameters: rtp,
        })
    }

    async fn receive(
        &mut self,
        kind: MediaKind,
        rtp: &RtpParameters,
        track_id: &str,
        stream_id: Option<&str>,
        connector: &dyn Connector,
    ) -> Result<String> {
        let local_id = rtp
            .mid
            .clone()
            .unwrap_or_else(|| self.receivers.len().to_string());
        let stream = stream_id
            .map(str::to_string)
            .or_else(|| msid_stream_id(rtp.msid.as_deref()))
            .or_else(|| rtp.rtcp.cname.clone())
            .unwrap_or_else(|| "-".into());
        self.remote
            .receive(&local_id, kind, rtp, &stream, track_id)
            .map_err(TransportError::State)?;
        let offer = self.remote.get_sdp();
        self.pc
            .set_remote_description(SdpType::Offer, offer)
            .await?;
        let answer = self.pc.create_answer().await?;
        let answer = apply_codec_parameters(&answer, &local_id, rtp)?;
        if !self.ready {
            let local = sdp::parse(&answer);
            setup_transport(&self.id, &mut self.remote, self.forced, &local, connector).await?;
            self.ready = true;
        }
        self.pc
            .set_local_description(SdpType::Answer, answer)
            .await?;
        self.receivers
            .insert(local_id.clone(), track_id.to_string());
        Ok(local_id)
    }

    async fn renegotiate(&mut self) -> Result<()> {
        let offer = self.remote.get_sdp();
        self.pc
            .set_remote_description(SdpType::Offer, offer)
            .await?;
        let answer = self.pc.create_answer().await?;
        self.pc.set_local_description(SdpType::Answer, answer).await
    }

    /// `pauseReceiving`.
    pub async fn pause(&mut self, local_id: &str) -> Result<()> {
        self.pc.set_direction(local_id, Direction::Inactive)?;
        self.remote
            .pause_media_section(local_id)
            .map_err(TransportError::State)?;
        self.renegotiate().await
    }

    /// `resumeReceiving`.
    pub async fn resume(&mut self, local_id: &str) -> Result<()> {
        self.pc.set_direction(local_id, Direction::Recvonly)?;
        self.remote
            .resume_media_section(local_id)
            .map_err(TransportError::State)?;
        self.renegotiate().await
    }

    /// `stopReceiving`.
    pub async fn stop(&mut self, local_id: &str) -> Result<()> {
        self.remote
            .close_media_section(local_id)
            .map_err(TransportError::State)?;
        self.renegotiate().await?;
        self.receivers.remove(local_id);
        Ok(())
    }

    pub fn close(&self) {
        self.pc.close();
    }
}
