//! A loopback call plays a quiet tone through the Mac's default output while that device's
//! sample rate is changed under it: without a restart the device pulls the heard audio at the
//! ratio of the rates (92 % after 48 → 44.1 kHz), with [`OutputWatch`] at real time again. Run by
//! hand, as it changes the default output's rate (and puts it back). libwebrtc's warning
//! "Changing channels not supported" on stderr is the root cause showing:
//! `cargo test -p webrtc-engine-libwebrtc --test playout_rate -- --ignored --nocapture`
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use libwebrtc::audio_frame::AudioFrame;
use libwebrtc::audio_source::AudioSourceOptions;
use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{PeerConnectionFactory, RtcConfiguration};
use tokio::sync::mpsc;
use webrtc_engine_libwebrtc::output_format::{self, OutputWatch};

struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!(
                "    [libwebrtc {}] {}",
                r.level(),
                r.args().to_string().trim_end()
            );
        }
    }
    fn flush(&self) {}
}

fn trickle(from: &PeerConnection, to: PeerConnection, rt: tokio::runtime::Handle) {
    from.on_ice_candidate(Some(Box::new(move |c| {
        let to = to.clone();
        rt.spawn(async move {
            let _ = to.add_ice_candidate(c).await;
        });
    })));
}

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
}

const GLOBAL: u32 = u32::from_be_bytes(*b"glob");

fn get<T: Default>(object: u32, selector: &[u8; 4]) -> Result<T, String> {
    let address = Address {
        selector: u32::from_be_bytes(*selector),
        scope: GLOBAL,
        element: 0,
    };
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` is `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    if status != 0 {
        return Err(format!(
            "reading {:?}: status {status}",
            std::str::from_utf8(selector)
        ));
    }
    Ok(value)
}

/// The output this test changes: the default one when it starts, the same one throughout.
fn device() -> u32 {
    static DEVICE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *DEVICE.get_or_init(|| get(1, b"dOut").unwrap())
}

fn try_rate() -> Result<u32, String> {
    Ok(get::<f64>(device(), b"nsrt")?.round() as u32)
}

fn rate() -> u32 {
    try_rate().unwrap()
}

fn try_set_rate(rate: u32) -> Result<(), String> {
    let address = Address {
        selector: u32::from_be_bytes(*b"nsrt"),
        scope: GLOBAL,
        element: 0,
    };
    let value = f64::from(rate);
    // SAFETY: an f64 property, `value` lives across the call.
    let status = unsafe {
        AudioObjectSetPropertyData(
            device(),
            &address,
            0,
            std::ptr::null(),
            size_of::<f64>() as u32,
            (&raw const value).cast(),
        )
    };
    if status != 0 {
        return Err(format!("setting {rate} Hz: status {status}"));
    }
    for _ in 0..20 {
        if try_rate()? == rate {
            eprintln!("  >> the output runs at {rate} Hz");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("the output did not take {rate} Hz"))
}

fn set_rate(rate: u32) {
    try_set_rate(rate).unwrap();
}

/// Puts the output's rate back however the test ends (without panicking while unwinding).
struct Restore(u32);

impl Drop for Restore {
    fn drop(&mut self) {
        if let Err(e) = try_set_rate(self.0) {
            eprintln!("could not put the output back to {} Hz: {e}", self.0);
        }
    }
}

async fn measure(count: &AtomicU64, label: &str) -> f64 {
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (t0, n0) = (Instant::now(), count.load(Ordering::Relaxed));
    tokio::time::sleep(Duration::from_secs(4)).await;
    let n = count.load(Ordering::Relaxed) - n0;
    let rate = n as f64 / t0.elapsed().as_secs_f64() / 48_000.0;
    eprintln!("  {label:<48} pull rate {:5.1} %", rate * 100.0);
    rate
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "plays through the real speakers and changes their sample rate"]
async fn playout_after_a_device_rate_change() {
    let _ = log::set_logger(&Stderr);
    log::set_max_level(log::LevelFilter::Warn);
    let rt = tokio::runtime::Handle::current();
    let _restore = Restore(rate());
    set_rate(48_000);
    let factory = PeerConnectionFactory::default();
    assert!(factory.acquire_platform_adm(), "platform ADM");
    factory.set_adm_playout_enabled(true);
    let sender = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let receiver = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    trickle(&sender, receiver.clone(), rt.clone());
    trickle(&receiver, sender.clone(), rt.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    receiver.on_track(Some(Box::new(move |e| {
        let _ = tx.send(e.track);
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
    let tone = rt.spawn(async move {
        let mut t = 0u64;
        let mut every = tokio::time::interval(Duration::from_millis(10));
        loop {
            every.tick().await;
            let data: Vec<i16> = (0..480)
                .map(|i| {
                    ((((t + i) as f64 / 48_000.0) * 440.0 * std::f64::consts::TAU).sin() * 300.0)
                        as i16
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
    let MediaStreamTrack::Audio(remote) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("audio")
    };
    let count = Arc::new(AtomicU64::new(0));
    let c = count.clone();
    let probe = rt.spawn(async move {
        let mut s = NativeAudioStream::with_options(
            remote,
            48_000,
            1,
            NativeAudioStreamOptions {
                queue_size_frames: Some(50),
            },
        );
        while let Some(f) = s.next().await {
            c.fetch_add(u64::from(f.samples_per_channel), Ordering::Relaxed);
        }
    });

    let rate = measure(&count, "device 48 kHz (start)").await;
    assert!((0.97..1.03).contains(&rate));

    set_rate(44_100);
    let rate = measure(&count, "changed to 44100 Hz, nobody restarts").await;
    assert!((0.89..0.95).contains(&rate), "the fault reproduces: {rate}");
    factory.set_adm_playout_enabled(false);
    factory.set_adm_playout_enabled(true);
    set_rate(48_000);
    factory.set_adm_playout_enabled(false);
    factory.set_adm_playout_enabled(true);

    let mut watch = OutputWatch::default();
    watch.sample(Instant::now(), output_format::read());
    for rate in [44_100, 96_000, 48_000] {
        set_rate(rate);
        let mut restarted = false;
        // Restarts are at least 10 s apart.
        for _ in 0..12 {
            tokio::time::sleep(Duration::from_millis(1_000)).await;
            if watch.sample(Instant::now(), output_format::read()) {
                factory.set_adm_playout_enabled(false);
                factory.set_adm_playout_enabled(true);
                restarted = true;
                break;
            }
        }
        assert!(restarted, "the watch saw {rate} Hz");
        let pace = measure(&count, &format!("changed to {rate} Hz, watched")).await;
        assert!((0.97..1.03).contains(&pace), "{rate} Hz: {pace}");
    }
    probe.abort();
    tone.abort();
    sender.close();
    receiver.close();
}
