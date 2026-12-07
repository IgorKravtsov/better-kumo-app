//! The mediasoup-client port against the real mediasoup-client 3.21.0: `tests/data/
//! mediasoup-expected.json` was recorded by `gen-mediasoup-fixtures.cjs`, which drives
//! mediasoup-client's Device, Transport and Chrome111 handler on the inputs in
//! `mediasoup-inputs.json` with a scripted RTCPeerConnection. This test scripts the same
//! PeerConnection behaviour and expects the same SDPs and parameters.

use std::sync::Mutex;

use futures_util::future::BoxFuture;
use mediasoup_client_port::device::{Device, local_rtp_capabilities};
use mediasoup_client_port::rtp::{DtlsParameters, MediaKind, RtpCapabilities};
use mediasoup_client_port::sdp;
use mediasoup_client_port::sdp::remote::CodecOptions;
use mediasoup_client_port::transport::{
    Connector, ConsumerParameters, ProduceOptions, RecvTransport, Result, SendTransport,
    TransportOptions,
};
use serde_json::Value;

mod common;

use common::{FakePc, data};

#[derive(Default)]
struct Connects(Mutex<Vec<Value>>);

impl Connector for Connects {
    fn connect(&self, _: String, dtls: DtlsParameters) -> BoxFuture<'static, Result<()>> {
        self.0
            .lock()
            .unwrap()
            .push(serde_json::to_value(dtls).unwrap());
        Box::pin(async { Ok(()) })
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

fn numbers(v: Value) -> Value {
    match v {
        Value::Number(n) => serde_json::json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.into_iter().map(numbers).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, numbers(v))).collect()),
        v => v,
    }
}

fn codec_options(v: &Value) -> CodecOptions {
    CodecOptions {
        opus_fec: v.get("opusFec").and_then(Value::as_bool),
        opus_ptime: v.get("opusPtime").and_then(Value::as_u64).map(|n| n as u32),
        video_google_start_bitrate: v
            .get("videoGoogleStartBitrate")
            .and_then(Value::as_u64)
            .map(|n| n as u32),
        ..Default::default()
    }
}

#[tokio::test]
async fn matches_mediasoup_client() {
    let input = data("mediasoup-inputs.json");
    let expected = data("mediasoup-expected.json");
    let router: RtpCapabilities =
        serde_json::from_value(input["routerRtpCapabilities"].clone()).unwrap();
    let native = s(&input["nativeOffer"]);
    let recv_caps = local_rtp_capabilities(
        &sdp::parse(&native.replace("a=sendonly", "a=recvonly")),
        &[],
    )
    .unwrap();
    let send_caps = local_rtp_capabilities(&sdp::parse(&native), &[]).unwrap();
    let mut device = Device::load(&router, recv_caps, send_caps).unwrap();
    assert_eq!(
        serde_json::to_value(device.rtp_capabilities()).unwrap(),
        expected["recvRtpCapabilities"]
    );
    assert_eq!(
        serde_json::to_value(device.send_rtp_capabilities()).unwrap(),
        expected["sendRtpCapabilities"]
    );
    assert_eq!(
        device.can_produce(MediaKind::Audio),
        expected["canProduceAudio"].as_bool().unwrap()
    );
    assert_eq!(
        device.can_produce(MediaKind::Video),
        expected["canProduceVideo"].as_bool().unwrap()
    );

    // Send: microphone, then camera.
    let options: TransportOptions = serde_json::from_value(input["transport"].clone()).unwrap();
    let pc = FakePc::default();
    pc.0.lock()
        .unwrap()
        .offers
        .extend([s(&input["sendOfferAudio"]), s(&input["sendOfferVideo"])]);
    let connects = Connects::default();
    let mut send = SendTransport::new(options.clone(), pc, "stream-0");
    let mut produced = Vec::new();
    for (kind, track_id, opts) in [
        (MediaKind::Audio, "track-mic", &input["audioCodecOptions"]),
        (MediaKind::Video, "track-cam", &input["videoCodecOptions"]),
    ] {
        let p = send
            .produce(
                &mut device,
                ProduceOptions {
                    track: &(),
                    track_id,
                    kind,
                    encodings: None,
                    codec_options: Some(codec_options(opts)),
                    codec: None,
                },
                &connects,
            )
            .await
            .unwrap();
        produced.push(serde_json::to_value(p.rtp_parameters).unwrap());
    }
    for (i, p) in produced.iter().enumerate() {
        assert_eq!(
            p, &expected["produced"][i]["rtpParameters"],
            "produced[{i}]"
        );
    }
    assert_eq!(
        Value::Array(connects.0.lock().unwrap().clone()),
        expected["sendConnect"]
    );
    let remote = send.pc().0.lock().unwrap().remote.clone();
    for (i, sdp) in remote.iter().enumerate() {
        assert_eq!(
            sdp,
            expected["sendRemoteSdps"][i].as_str().unwrap(),
            "sendRemoteSdps[{i}]"
        );
    }
    assert_eq!(
        remote.len(),
        expected["sendRemoteSdps"].as_array().unwrap().len()
    );

    // A simulcast camera in three layers, as a Daily client sends its camera.
    {
        let mut pc = send.pc().0.lock().unwrap();
        pc.offers.clear();
        pc.offers.push_back(s(&input["sendOfferVideoSimulcast"]));
    }
    let layers: Vec<mediasoup_client_port::rtp::RtpEncodingParameters> =
        serde_json::from_value(input["cameraEncodings"].clone()).unwrap();
    assert_eq!(
        layers,
        common::simulcast_layers(),
        "the simulcast layers are the fixture's"
    );
    let p = send
        .produce(
            &mut device,
            ProduceOptions {
                track: &(),
                track_id: "track-cam-simulcast",
                kind: MediaKind::Video,
                encodings: Some(layers),
                codec_options: Some(codec_options(&input["videoCodecOptions"])),
                codec: None,
            },
            &connects,
        )
        .await
        .unwrap();
    // Numbers compared as numbers: Rust writes `15.0` where JavaScript writes `15`.
    assert_eq!(
        numbers(serde_json::to_value(p.rtp_parameters).unwrap()),
        numbers(expected["produced"][2]["rtpParameters"].clone()),
        "simulcast produce"
    );
    let remote = send.pc().0.lock().unwrap().remote.clone();
    let simulcast = &remote[expected["sendRemoteSdps"].as_array().unwrap().len()..];
    assert_eq!(
        simulcast.len(),
        expected["sendRemoteSdpsSimulcast"]
            .as_array()
            .unwrap()
            .len()
    );
    for (i, sdp) in simulcast.iter().enumerate() {
        assert_eq!(
            sdp,
            expected["sendRemoteSdpsSimulcast"][i].as_str().unwrap(),
            "sendRemoteSdpsSimulcast[{i}]"
        );
    }

    // Receive: audio, then video (plus the probator); then pause and close the audio consumer.
    let pc = FakePc::default();
    pc.0.lock()
        .unwrap()
        .answers
        .extend(input["recvAnswers"].as_array().unwrap().iter().map(s));
    let connects = Connects::default();
    let mut recv = RecvTransport::new(options, pc);
    let audio: ConsumerParameters = serde_json::from_value(input["consumerAudio"].clone()).unwrap();
    let video: ConsumerParameters = serde_json::from_value(input["consumerVideo"].clone()).unwrap();
    let a = recv.consume(&device, &audio, &connects).await.unwrap();
    let v = recv.consume(&device, &video, &connects).await.unwrap();
    assert_eq!(
        serde_json::json!([a.local_id, v.local_id]),
        expected["consumerLocalIds"],
    );
    assert_eq!(a.track.as_deref(), Some("track-0"));
    assert_eq!(
        Value::Array(connects.0.lock().unwrap().clone()),
        expected["recvConnect"]
    );
    let remote = std::mem::take(&mut recv.pc().0.lock().unwrap().remote);
    assert_eq!(
        remote.len(),
        expected["recvRemoteSdps"].as_array().unwrap().len()
    );
    for (i, sdp) in remote.iter().enumerate() {
        assert_eq!(
            sdp,
            expected["recvRemoteSdps"][i].as_str().unwrap(),
            "recvRemoteSdps[{i}]"
        );
    }
    let last = s(&input["recvAnswers"][2]);
    recv.pc()
        .0
        .lock()
        .unwrap()
        .answers
        .extend([last.clone(), last]);
    recv.pause(&a.local_id).await.unwrap();
    recv.stop(&a.local_id).await.unwrap();
    let remote = recv.pc().0.lock().unwrap().remote.clone();
    for (i, sdp) in remote.iter().enumerate() {
        assert_eq!(
            sdp,
            expected["recvRemoteSdpsAfterPauseClose"][i]
                .as_str()
                .unwrap(),
            "after[{i}]"
        );
    }
}
