//! The mediasoup-client port against the real mediasoup-client 3.21.0: `tests/data/
//! mediasoup-expected.json` was recorded by `gen-mediasoup-fixtures.cjs`, which drives
//! mediasoup-client's Device, Transport and Chrome111 handler on the inputs in
//! `mediasoup-inputs.json` with a scripted RTCPeerConnection. This test scripts the same
//! PeerConnection behaviour and expects the same SDPs and parameters.

use std::collections::VecDeque;
use std::sync::Mutex;

use futures_util::future::BoxFuture;
use kumo_daily::device::{Device, local_rtp_capabilities};
use kumo_daily::rtp::{
    Direction, DtlsParameters, MediaKind, RtpCapabilities, RtpEncodingParameters,
};
use kumo_daily::sdp;
use kumo_daily::sdp::remote::CodecOptions;
use kumo_daily::transport::{
    Connector, ConsumerParameters, PeerConnection, ProduceOptions, RecvTransport, Result, SdpType,
    SendTransport, TransportOptions,
};
use serde_json::Value;

fn data(name: &str) -> Value {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[derive(Default)]
struct Script {
    offers: VecDeque<String>,
    answers: VecDeque<String>,
    remote: Vec<String>,
    local: Option<String>,
    transceivers: Vec<Option<String>>,
}

#[derive(Default)]
struct FakePc(Mutex<Script>);

impl PeerConnection for FakePc {
    type Track = ();
    type RemoteTrack = String;

    fn add_send_transceiver(
        &self,
        _: &(),
        _: &str,
        _: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize> {
        let mut s = self.0.lock().unwrap();
        s.transceivers.push(None);
        Ok(s.transceivers.len() - 1)
    }
    async fn create_offer(&self) -> Result<String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .offers
            .pop_front()
            .expect("scripted offer"))
    }
    async fn create_answer(&self) -> Result<String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .answers
            .pop_front()
            .expect("scripted answer"))
    }
    async fn set_local_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if kind == SdpType::Offer {
            let mids: Vec<String> = sdp::parse(&sdp)
                .media
                .iter()
                .filter_map(|m| m.mid.clone())
                .collect();
            for (i, t) in s.transceivers.iter_mut().enumerate() {
                if t.is_none() {
                    *t = mids.get(i).cloned();
                }
            }
        }
        s.local = Some(sdp);
        Ok(())
    }
    async fn set_remote_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if kind == SdpType::Offer {
            for m in sdp::parse(&sdp).media {
                if !s.transceivers.contains(&m.mid) {
                    s.transceivers.push(m.mid);
                }
            }
        }
        s.remote.push(sdp);
        Ok(())
    }
    fn local_description(&self) -> Option<String> {
        self.0.lock().unwrap().local.clone()
    }
    fn transceiver_mid(&self, index: usize) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .transceivers
            .get(index)
            .cloned()
            .flatten()
    }
    fn remote_track(&self, mid: &str) -> Option<String> {
        Some(format!("track-{mid}"))
    }
    fn set_direction(&self, _: &str, _: Direction) -> Result<()> {
        Ok(())
    }
    fn remove_sender(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn stop_transceiver(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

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
