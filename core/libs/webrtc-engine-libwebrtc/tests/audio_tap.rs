//! A tap hears a remote microphone: two local peer connections (loopback, no server) carry a
//! synthetic tone; the engine taps the received track as 16 kHz mono, only while the tap is
//! active. No device is captured: nobody's microphone is on in the engine, so it is never opened.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libwebrtc::audio_frame::AudioFrame;
use libwebrtc::audio_source::AudioSourceOptions;
use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{PeerConnectionFactory, RtcConfiguration};
use tokio::sync::mpsc;
use webrtc_engine::MediaEngine;
use webrtc_engine_libwebrtc::{AudioTap, WebRtcEngine};

fn trickle(from: &PeerConnection, to: PeerConnection, rt: tokio::runtime::Handle) {
    from.on_ice_candidate(Some(Box::new(move |c| {
        let to = to.clone();
        rt.spawn(async move {
            let _ = to.add_ice_candidate(c).await;
        });
    })));
}

/// 100 ms at 16 kHz.
const CHUNK: usize = 1_600;

#[derive(Default)]
struct Collect {
    active: AtomicBool,
    started: Mutex<Vec<String>>,
    /// (peer, samples) as they came, at 16 kHz mono.
    heard: Mutex<Vec<(String, Vec<i16>)>>,
}

impl AudioTap for Collect {
    fn wants(&self, _: &str, media_tag: &str) -> bool {
        media_tag == "cam-audio"
    }
    fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    fn started(&self, peer_id: &str, _: &str) {
        self.started.lock().unwrap().push(peer_id.to_string());
    }
    fn frame(&self, peer_id: &str, _: &str, samples: &[i16], sample_rate: u32, channels: u16) {
        assert_eq!((sample_rate, channels), (16_000, 1));
        self.heard
            .lock()
            .unwrap()
            .push((peer_id.to_string(), samples.to_vec()));
    }
}

impl Collect {
    fn take(&self) -> Vec<(String, Vec<i16>)> {
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
}

/// The newest 100 ms of `peer`'s samples heard, if there are that many.
fn last_chunk(heard: &[(String, Vec<i16>)]) -> Vec<i16> {
    let all: Vec<i16> = heard.iter().flat_map(|(_, s)| s.iter().copied()).collect();
    all[all.len().saturating_sub(CHUNK)..].to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tap_hears_a_remote_microphone_at_16khz() {
    let rt = tokio::runtime::Handle::current();
    let factory = PeerConnectionFactory::default();
    let sender = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let receiver = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    trickle(&sender, receiver.clone(), rt.clone());
    trickle(&receiver, sender.clone(), rt.clone());
    let (tracks, mut received) = mpsc::unbounded_channel();
    receiver.on_track(Some(Box::new(move |e| {
        let _ = tracks.send(e.track);
    })));

    let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 100);
    let track = factory.create_audio_track("tone", source.clone());
    sender
        .add_track(MediaStreamTrack::Audio(track), &["s"])
        .unwrap();
    let offer = sender.create_offer(OfferOptions::default()).await.unwrap();
    sender.set_local_description(offer.clone()).await.unwrap();
    receiver.set_remote_description(offer).await.unwrap();
    let answer = receiver
        .create_answer(AnswerOptions::default())
        .await
        .unwrap();
    receiver
        .set_local_description(answer.clone())
        .await
        .unwrap();
    sender.set_remote_description(answer).await.unwrap();

    // A 440 Hz tone, 10 ms at a time.
    let tone = rt.spawn(async move {
        let mut t = 0u64;
        let mut every = tokio::time::interval(Duration::from_millis(10));
        loop {
            every.tick().await;
            let data: Vec<i16> = (0..480)
                .map(|i| {
                    let x = (t + i) as f64 / 48_000.0;
                    ((x * 440.0 * std::f64::consts::TAU).sin() * 8_000.0) as i16
                })
                .collect();
            t += 480;
            let frame = AudioFrame {
                data: data.into(),
                sample_rate: 48_000,
                num_channels: 1,
                samples_per_channel: 480,
            };
            let _ = source.capture_frame(&frame).await;
        }
    });

    let remote = tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .expect("the receiver gets the track")
        .unwrap();
    assert!(matches!(remote, MediaStreamTrack::Audio(_)));

    let engine: Arc<WebRtcEngine> = WebRtcEngine::new(rt.clone());
    let tap = Arc::new(Collect::default());
    engine.set_audio_tap(Some(tap.clone()), 16_000, 1);
    engine.remote_track_added("peer-anna", "cam-audio", remote);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tap.take().is_empty(), "nothing while the tap is not active");
    assert_eq!(engine.audio_taps_running(), 0);

    tap.active.store(true, Ordering::Release);
    let mut heard = Vec::new();
    for _ in 0..100 {
        engine.tap_remote_audio();
        heard.extend(tap.take());
        let loud = heard
            .iter()
            .filter(|(_, s)| s.iter().any(|&s| s.abs() > 1_000))
            .count();
        if loud >= 50 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        heard
            .iter()
            .any(|(_, s)| s.iter().any(|&s| s.abs() > 1_000)),
        "the tone came through: {} frames",
        heard.len()
    );
    // 440 Hz over 100 ms crosses zero ~88 times: the samples really are 16 kHz.
    let loud = last_chunk(&heard);
    assert_eq!(loud.len(), CHUNK);
    assert!(loud.iter().filter(|s| s.abs() > 1_000).count() > CHUNK / 2);
    let crossings = loud.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    assert!(
        (75..=100).contains(&crossings),
        "{crossings} zero crossings"
    );
    assert!(heard.iter().all(|(peer, _)| peer == "peer-anna"));
    assert_eq!(
        *tap.started.lock().unwrap(),
        ["peer-anna"],
        "one tap, started once"
    );
    assert_eq!(engine.audio_taps_running(), 1, "Anna's tap");

    // Silenced in the call: the tap still hears them.
    engine.set_audio_rules(false, ["peer-anna".to_string()].into_iter().collect());
    let _ = tap.take();
    let mut silenced = Vec::new();
    for _ in 0..50 {
        engine.tap_remote_audio();
        silenced.extend(tap.take());
        if silenced
            .iter()
            .any(|(_, s)| s.iter().any(|&s| s.abs() > 1_000))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        silenced
            .iter()
            .any(|(_, s)| s.iter().any(|&s| s.abs() > 1_000)),
        "a disabled track still reaches the tap: {} frames",
        silenced.len()
    );
    engine.set_audio_rules(false, Default::default());

    // No longer active: the tap ends by itself within a second.
    tap.active.store(false, Ordering::Release);
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(engine.audio_taps_running(), 0);
    let _ = tap.take();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tap.take().is_empty(), "inactive: nothing comes");

    // Active again: the track is tapped anew; stopping ends it at once.
    tap.active.store(true, Ordering::Release);
    engine.tap_remote_audio();
    assert_eq!(engine.audio_taps_running(), 1);
    engine.stop_audio_taps();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(engine.audio_taps_running(), 0);

    engine.remote_track_removed("peer-anna", "cam-audio");
    tone.abort();
    sender.close();
    receiver.close();
}
