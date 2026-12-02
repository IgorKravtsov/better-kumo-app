//! Meetings hear a remote microphone: two local peer connections (loopback, no server) carry a
//! synthetic tone; the engine taps the received track as 16 kHz mono chunks, only while asked.
//! No device is captured: nobody's microphone is on in the engine, so it is never opened.
#![cfg(feature = "media")]

use std::sync::Arc;
use std::time::Duration;

use kumo_daily::call::MediaEngine;
use kumo_daily::media::WebRtcEngine;
use kumo_daily::pcm::CHUNK;
use libwebrtc::audio_frame::AudioFrame;
use libwebrtc::audio_source::AudioSourceOptions;
use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{PeerConnectionFactory, RtcConfiguration};
use tokio::sync::mpsc;

fn trickle(from: &PeerConnection, to: PeerConnection, rt: tokio::runtime::Handle) {
    from.on_ice_candidate(Some(Box::new(move |c| {
        let to = to.clone();
        rt.spawn(async move {
            let _ = to.add_ice_candidate(c).await;
        });
    })));
}

#[tokio::test(flavor = "multi_thread")]
async fn meetings_hear_a_remote_microphone_at_16khz() {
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
    engine.remote_track_added("peer-anna", "cam-audio", remote);
    assert!(engine.take_heard().is_empty(), "nothing until asked");

    let mut heard = Vec::new();
    for _ in 0..100 {
        engine.listen(true);
        heard.extend(engine.take_heard());
        if heard
            .iter()
            .filter(|c| c.samples.iter().any(|&s| s.abs() > 1_000))
            .count()
            >= 5
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        heard
            .iter()
            .any(|c| c.samples.iter().any(|&s| s.abs() > 1_000)),
        "the tone came through: {} chunks",
        heard.len()
    );
    // 440 Hz over 100 ms crosses zero ~88 times: the chunks really are 16 kHz.
    let loud = heard
        .iter()
        .rfind(|c| {
            c.samples.iter().all(|&s| s.abs() < 12_000)
                && c.samples.iter().filter(|s| s.abs() > 1_000).count() > CHUNK / 2
        })
        .expect("a chunk of steady tone");
    let crossings = loud
        .samples
        .windows(2)
        .filter(|w| (w[0] < 0) != (w[1] < 0))
        .count();
    assert!(
        (75..=100).contains(&crossings),
        "{crossings} zero crossings"
    );
    assert!(
        heard
            .iter()
            .all(|c| c.peer_id.as_deref() == Some("peer-anna"))
    );
    assert!(heard.iter().all(|c| c.samples.len() == CHUNK));
    assert_eq!(engine.capturing(), 1, "Anna's tap; no microphone is on");
    assert!(
        heard.windows(2).all(|w| w[1].at_ms >= w[0].at_ms),
        "in order"
    );

    // Silenced in the call (a Broadcast's camera presenter): the tap still hears them.
    engine.set_audio_rules(false, ["peer-anna".to_string()].into_iter().collect());
    let _ = engine.take_heard();
    let mut silenced = Vec::new();
    for _ in 0..50 {
        engine.listen(true);
        silenced.extend(engine.take_heard());
        if silenced
            .iter()
            .any(|c| c.samples.iter().any(|&s| s.abs() > 1_000))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        silenced
            .iter()
            .any(|c| c.samples.iter().any(|&s| s.abs() > 1_000)),
        "a disabled track still reaches the tap: {} chunks",
        silenced.len()
    );
    engine.set_audio_rules(false, Default::default());

    engine.listen(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(engine.capturing(), 0);
    assert!(engine.take_heard().is_empty(), "off: nothing is kept");

    engine.remote_track_removed("peer-anna", "cam-audio");
    tone.abort();
    sender.close();
    receiver.close();
}
