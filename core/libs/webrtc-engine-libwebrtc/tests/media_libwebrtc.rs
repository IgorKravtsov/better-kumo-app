//! The libwebrtc engine offline: libwebrtc itself must accept the remote descriptions the
//! mediasoup port synthesises (send: our answer to its offer; receive: our offers), and give
//! us remote tracks. Nothing connects (the SFU candidates are fake), nothing is captured from
//! devices (the camera track is fed frames).

mod common;

use std::sync::Mutex;

use common::data;
use futures_util::future::BoxFuture;
use libwebrtc::media_stream_track::MediaStreamTrack;
use mediasoup_client_port::device::{Device, local_rtp_capabilities};
use mediasoup_client_port::rtp::{DtlsParameters, MediaKind, RtpCapabilities};
use mediasoup_client_port::sdp;
use mediasoup_client_port::sdp::remote::CodecOptions;
use mediasoup_client_port::transport::{
    Connector, ConsumerParameters, ProduceOptions, RecvTransport, Result, SendTransport,
    TransportOptions,
};
use webrtc_engine::{IceConfig, LocalSource, MediaEngine};
use webrtc_engine_libwebrtc::WebRtcEngine;

#[derive(Default)]
struct Connects(Mutex<Vec<DtlsParameters>>);

impl Connector for Connects {
    fn connect(&self, _: String, dtls: DtlsParameters) -> BoxFuture<'static, Result<()>> {
        self.0.lock().unwrap().push(dtls);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn libwebrtc_accepts_the_synthesised_sdp() {
    let input = data("mediasoup-inputs.json");
    let engine = WebRtcEngine::new(tokio::runtime::Handle::current());
    println!("recording devices: {:?}", engine.recording_devices());
    println!("playout devices: {:?}", engine.playout_devices());

    let (recv_offer, send_offer) = engine.capability_offers().await.unwrap();
    let router: RtpCapabilities =
        serde_json::from_value(input["routerRtpCapabilities"].clone()).unwrap();
    let mut device = Device::load(
        &router,
        local_rtp_capabilities(&sdp::parse(&recv_offer), &[]).unwrap(),
        local_rtp_capabilities(&sdp::parse(&send_offer), &[]).unwrap(),
    )
    .unwrap();
    assert!(device.can_produce(MediaKind::Audio) && device.can_produce(MediaKind::Video));
    let recv_mimes: Vec<&str> = device
        .rtp_capabilities()
        .codecs
        .iter()
        .map(|c| c.mime_type.as_str())
        .collect();
    assert!(
        recv_mimes.contains(&"audio/opus") && recv_mimes.contains(&"video/VP8"),
        "{recv_mimes:?}"
    );

    // Send a camera track.
    let mut options: TransportOptions = serde_json::from_value(input["transport"].clone()).unwrap();
    // The fixture's last fingerprint is a deliberately short sha-512; libwebrtc wants a real one.
    options.dtls_parameters.fingerprints.truncate(1);
    let ice = IceConfig {
        ice_servers: vec![],
        ice_transport_policy: None,
        exp: None,
    };
    let connects = Connects::default();
    let mut send = SendTransport::new(
        options.clone(),
        engine.create_peer_connection(&ice).unwrap(),
        "stream-0",
    );
    let camera = engine.open_source(LocalSource::Camera).unwrap();
    assert!(engine.push_camera_frame(4, 4, &[128u8; 64]));
    let produced = send
        .produce(
            &mut device,
            ProduceOptions {
                track: &camera,
                track_id: &engine.track_id(&camera),
                kind: MediaKind::Video,
                encodings: None,
                codec_options: Some(CodecOptions {
                    video_google_start_bitrate: Some(1000),
                    ..Default::default()
                }),
                codec: None,
            },
            &connects,
        )
        .await
        .unwrap();
    assert_eq!(produced.local_id, "0");
    assert_eq!(produced.rtp_parameters.codecs[0].mime_type, "video/VP8");
    assert!(produced.rtp_parameters.encodings[0].ssrc.is_some());
    assert_eq!(connects.0.lock().unwrap().len(), 1);
    // `create_offer` leaves `offerToReceive*` unset: the send transport's offer still only sends.
    let directions = |d: &str| -> Vec<String> {
        d.lines()
            .filter(|l| {
                ["a=sendonly", "a=recvonly", "a=sendrecv", "a=inactive"].contains(&l.trim())
            })
            .map(|l| l.trim().to_string())
            .collect()
    };
    let sent = webrtc_engine::PeerConnection::local_description(send.pc()).unwrap();
    assert_eq!(directions(&sent), ["a=sendonly"], "{sent}");

    // Receive audio and video (plus the probator).
    let mut recv = RecvTransport::new(
        options.clone(),
        engine.create_peer_connection(&ice).unwrap(),
    );
    let audio: ConsumerParameters = serde_json::from_value(input["consumerAudio"].clone()).unwrap();
    let video: ConsumerParameters = serde_json::from_value(input["consumerVideo"].clone()).unwrap();
    let a = recv.consume(&device, &audio, &connects).await.unwrap();
    let v = recv.consume(&device, &video, &connects).await.unwrap();
    assert!(matches!(a.track, Some(MediaStreamTrack::Audio(_))));
    assert!(matches!(v.track, Some(MediaStreamTrack::Video(_))));
    let received = webrtc_engine::PeerConnection::local_description(recv.pc()).unwrap();
    assert!(
        directions(&received).iter().all(|d| d == "a=recvonly"),
        "{received}"
    );
    engine.remote_track_added("peer-a", "cam-video", v.track.unwrap());
    recv.stop(&v.local_id).await.unwrap();
    engine.remote_track_removed("peer-a", "cam-video");
    send.stop(&produced.local_id).await.unwrap();
    engine.close_source(&engine.track_id(&camera));
    send.close();

    // A camera in three simulcast layers, as an SFU client sends it. libwebrtc must take the
    // rids into its offer and accept the answer with `a=simulcast:recv r0;r1;r2`.
    let simulcast = engine.open_source(LocalSource::Camera).unwrap();
    let mut send = SendTransport::new(
        options.clone(),
        engine.create_peer_connection(&ice).unwrap(),
        "stream-1",
    );
    let layers = common::simulcast_layers();
    let produced_simulcast = send
        .produce(
            &mut device,
            ProduceOptions {
                track: &simulcast,
                track_id: &engine.track_id(&simulcast),
                kind: MediaKind::Video,
                encodings: Some(layers),
                codec_options: Some(CodecOptions {
                    video_google_start_bitrate: Some(1000),
                    ..Default::default()
                }),
                codec: None,
            },
            &connects,
        )
        .await
        .unwrap();
    let rids: Vec<_> = produced_simulcast
        .rtp_parameters
        .encodings
        .iter()
        .map(|e| e.rid.clone().unwrap_or_default())
        .collect();
    assert_eq!(rids, ["r0", "r1", "r2"]);
    let local = webrtc_engine::PeerConnection::local_description(send.pc()).unwrap_or_default();
    assert!(
        local.contains("a=simulcast:send r0;r1;r2"),
        "libwebrtc's offer has no simulcast:\n{local}"
    );
    send.stop(&produced_simulcast.local_id).await.unwrap();
    engine.close_source(&engine.track_id(&simulcast));
    send.close();
    recv.close();
}

/// One engine serves every call attempt: a late teardown of the old call closes only the
/// tracks that call opened.
#[tokio::test(flavor = "multi_thread")]
async fn closing_an_old_calls_tracks_leaves_the_new_calls_open() {
    let engine = WebRtcEngine::new(tokio::runtime::Handle::current());
    let old = engine.open_source(LocalSource::Camera).unwrap();
    let new = engine.open_source(LocalSource::Camera).unwrap();
    let (old_id, new_id) = (engine.track_id(&old), engine.track_id(&new));
    assert_ne!(old_id, new_id);
    engine.close_source(&old_id);
    assert!(new.enabled());
    assert!(engine.push_camera_frame(4, 4, &[128u8; 64]));
    engine.set_source_enabled(&old_id, false);
    assert!(new.enabled());
    engine.close_source(&new_id);
    assert!(!engine.push_camera_frame(4, 4, &[128u8; 64]));
}

/// The microphone and then the camera on one send transport, as a call sends them: the second
/// offer is read while it still waits for its answer, so it must be the pending description.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_sender_on_one_transport_is_produced() {
    let input = data("mediasoup-inputs.json");
    let engine = WebRtcEngine::new(tokio::runtime::Handle::current());
    let (recv_offer, send_offer) = engine.capability_offers().await.unwrap();
    let router: RtpCapabilities =
        serde_json::from_value(input["routerRtpCapabilities"].clone()).unwrap();
    let mut device = Device::load(
        &router,
        local_rtp_capabilities(&sdp::parse(&recv_offer), &[]).unwrap(),
        local_rtp_capabilities(&sdp::parse(&send_offer), &[]).unwrap(),
    )
    .unwrap();
    let mut options: TransportOptions = serde_json::from_value(input["transport"].clone()).unwrap();
    options.dtls_parameters.fingerprints.truncate(1);
    let ice = IceConfig {
        ice_servers: vec![],
        ice_transport_policy: None,
        exp: None,
    };
    let connects = Connects::default();
    let mut send = SendTransport::new(
        options,
        engine.create_peer_connection(&ice).unwrap(),
        "stream-0",
    );
    let mic = engine.open_source(LocalSource::Microphone).unwrap();
    let camera = engine.open_source(LocalSource::Camera).unwrap();
    let mut produced = Vec::new();
    for (track, kind, encodings) in [
        (&mic, MediaKind::Audio, None),
        (&camera, MediaKind::Video, Some(common::simulcast_layers())),
    ] {
        let p = send
            .produce(
                &mut device,
                ProduceOptions {
                    track,
                    track_id: &engine.track_id(track),
                    kind,
                    encodings,
                    codec_options: None,
                    codec: None,
                },
                &connects,
            )
            .await
            .unwrap();
        produced.push((p.local_id, p.rtp_parameters.codecs[0].mime_type.clone()));
    }
    assert_eq!(
        produced,
        [
            ("0".to_string(), "audio/opus".to_string()),
            ("1".to_string(), "video/VP8".to_string())
        ]
    );
    assert!(!send.is_broken());
    engine.close_source(&engine.track_id(&mic));
    engine.close_source(&engine.track_id(&camera));
    send.close();
}
