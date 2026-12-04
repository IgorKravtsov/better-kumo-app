//! The call's audio as 16 kHz mono PCM for meetings, only while a consumer keeps polling
//! ([`Listener::listen`]; taps stop after [`STALE_MS`] without one).
//!
//! The microphone is opened a second time (cpal): libwebrtc's audio device module feeds the
//! device track straight into the send stream and gives track sinks no samples.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures_util::StreamExt;
use libwebrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use libwebrtc::audio_track::RtcAudioTrack;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::pcm::{Chunker, PcmChunk, RATE, Resampler, f32_to_i16};

/// Without a poll for this long the taps stop.
pub const STALE_MS: i64 = 5_000;
/// At most this many chunks wait for the consumer (5 minutes of one voice).
const KEEP: usize = 3_000;
/// A microphone that could not be opened is tried again after this long (or when the
/// microphone changes or is turned on again).
const MIC_RETRY_MS: i64 = 30_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Default)]
struct Shared {
    polled_ms: AtomicI64,
    /// The call's microphone is open and on.
    mic_live: AtomicBool,
    /// When the microphone last failed to open (0: it has not).
    mic_failed_ms: AtomicI64,
    out: Mutex<VecDeque<PcmChunk>>,
    /// Why a voice cannot be captured, until the consumer takes it.
    error: Mutex<Option<String>>,
}

impl Shared {
    fn stale(&self) -> bool {
        now_ms() - self.polled_ms.load(Ordering::Acquire) > STALE_MS
    }

    fn deliver(&self, peer_id: Option<&str>, chunks: Vec<(i64, Vec<i16>)>) {
        if chunks.is_empty() {
            return;
        }
        let Ok(mut out) = self.out.lock() else {
            return;
        };
        for (at_ms, samples) in chunks {
            out.push_back(PcmChunk {
                peer_id: peer_id.map(String::from),
                at_ms,
                samples,
            });
        }
        while out.len() > KEEP {
            out.pop_front();
        }
    }
}

struct Mic {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

impl Mic {
    fn running(&self) -> bool {
        !self.done.load(Ordering::Acquire)
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(crate) struct Listener {
    runtime: Handle,
    shared: Arc<Shared>,
    /// Remote audio tracks by Daily participant, kept while consumed (a reference only).
    tracks: Mutex<HashMap<String, RtcAudioTrack>>,
    taps: Mutex<HashMap<String, JoinHandle<()>>>,
    mic: Mutex<Option<Mic>>,
    /// The microphone the call uses, by name; `None` is the system default.
    mic_name: Mutex<Option<String>>,
}

impl Listener {
    pub fn new(runtime: Handle) -> Self {
        Self {
            runtime,
            shared: Arc::default(),
            tracks: Mutex::default(),
            taps: Mutex::default(),
            mic: Mutex::default(),
            mic_name: Mutex::default(),
        }
    }

    fn listening(&self) -> bool {
        !self.shared.stale()
    }

    /// Starts or keeps the taps (`true`), or stops them and drops what was not taken.
    pub fn listen(&self, on: bool) {
        if !on {
            self.shared.polled_ms.store(0, Ordering::Release);
            self.stop();
            return;
        }
        if self.shared.stale()
            && let Ok(mut out) = self.shared.out.lock()
        {
            // Left from before a pause in polling (the taps stop by themselves): that audio
            // belongs to no conversation the consumer still follows.
            out.clear();
        }
        self.shared.polled_ms.store(now_ms(), Ordering::Release);
        let tracks: Vec<(String, RtcAudioTrack)> = self
            .tracks
            .lock()
            .map(|t| t.iter().map(|(p, t)| (p.clone(), t.clone())).collect())
            .unwrap_or_default();
        for (peer, track) in tracks {
            self.tap(&peer, track, false);
        }
        self.sync_mic();
    }

    /// The microphone is open while listening and the call's microphone is on, and closed
    /// otherwise (muted, you are not heard, and the device stays free).
    fn sync_mic(&self) {
        let want = self.listening() && self.shared.mic_live.load(Ordering::Acquire);
        let Ok(mut mic) = self.mic.lock() else {
            return;
        };
        let failed = self.shared.mic_failed_ms.load(Ordering::Acquire);
        if !want {
            *mic = None;
        } else if !mic.as_ref().is_some_and(Mic::running)
            && (failed == 0 || now_ms() - failed >= MIC_RETRY_MS)
        {
            let name = self.mic_name.lock().ok().and_then(|n| n.clone());
            *mic = Some(open_mic(name, self.shared.clone()));
        }
    }

    /// How many voices are being captured now: live taps on remote tracks, and your
    /// microphone while it is open.
    pub fn capturing(&self) -> usize {
        if !self.listening() {
            return 0;
        }
        let taps = self
            .taps
            .lock()
            .map(|t| t.values().filter(|t| !t.is_finished()).count())
            .unwrap_or(0);
        let mic = self
            .mic
            .lock()
            .is_ok_and(|m| m.as_ref().is_some_and(Mic::running));
        taps + usize::from(mic)
    }

    /// The chunks heard since the last call.
    pub fn take(&self) -> Vec<PcmChunk> {
        self.shared
            .out
            .lock()
            .map(|mut o| o.drain(..).collect())
            .unwrap_or_default()
    }

    /// Why a voice could not be captured since the last call (the microphone did not open).
    pub fn take_error(&self) -> Option<String> {
        self.shared.error.lock().ok().and_then(|mut e| e.take())
    }

    fn stop(&self) {
        if let Ok(mut taps) = self.taps.lock() {
            for (_, t) in taps.drain() {
                t.abort();
            }
        }
        if let Ok(mut mic) = self.mic.lock() {
            *mic = None;
        }
        if let Ok(mut out) = self.shared.out.lock() {
            *out = VecDeque::new();
        }
    }

    /// Taps `track` unless a live tap already does (`replace` restarts it on a new track).
    fn tap(&self, peer: &str, track: RtcAudioTrack, replace: bool) {
        let Ok(mut taps) = self.taps.lock() else {
            return;
        };
        if let Some(old) = taps.get(peer) {
            if !replace && !old.is_finished() {
                return;
            }
            old.abort();
        }
        let (shared, id) = (self.shared.clone(), peer.to_string());
        let task = self.runtime.spawn(async move {
            let mut stream = NativeAudioStream::with_options(
                track,
                RATE as i32,
                1,
                NativeAudioStreamOptions {
                    // 10 ms frames; half a second of slack for a busy runtime.
                    queue_size_frames: Some(50),
                },
            );
            let mut chunker = Chunker::default();
            let mut resampler: Option<Resampler> = None;
            let mut mono = Vec::new();
            while !shared.stale() {
                let frame = match tokio::time::timeout(Duration::from_secs(1), stream.next()).await
                {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(_) => continue,
                };
                let channels = frame.num_channels as u16;
                let r = match &mut resampler {
                    Some(r) if r.matches(frame.sample_rate, channels) => r,
                    slot => slot.insert(Resampler::new(frame.sample_rate, channels)),
                };
                mono.clear();
                r.push(&frame.data, &mut mono);
                shared.deliver(Some(&id), chunker.push(&mono, now_ms()));
            }
            stream.close();
        });
        taps.insert(peer.to_string(), task);
    }

    pub fn remote_added(&self, peer: &str, track: RtcAudioTrack) {
        if let Ok(mut tracks) = self.tracks.lock() {
            tracks.insert(peer.to_string(), track.clone());
        }
        if self.listening() {
            self.tap(peer, track, true);
        }
    }

    pub fn remote_removed(&self, peer: &str) {
        if let Ok(mut tracks) = self.tracks.lock() {
            tracks.remove(peer);
        }
        if let Some(t) = self.taps.lock().ok().and_then(|mut t| t.remove(peer)) {
            t.abort();
        }
    }

    pub fn set_mic_live(&self, live: bool) {
        let was = self.shared.mic_live.swap(live, Ordering::AcqRel);
        if live && !was {
            // Turned on again: worth another try.
            self.shared.mic_failed_ms.store(0, Ordering::Release);
        }
        self.sync_mic();
    }

    /// The call moved to another microphone: the next poll opens that one.
    pub fn set_mic_name(&self, name: Option<String>) {
        if let Ok(mut n) = self.mic_name.lock() {
            *n = name;
        }
        self.shared.mic_failed_ms.store(0, Ordering::Release);
        if let Ok(mut mic) = self.mic.lock() {
            *mic = None;
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Opens the microphone on its own thread (a cpal stream lives where it was made) until
/// stopped or no longer polled.
fn open_mic(name: Option<String>, shared: Arc<Shared>) -> Mic {
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let (stop_flag, done_flag) = (stop.clone(), done.clone());
    let spawned = std::thread::Builder::new()
        .name("kumo-meeting-mic".into())
        .spawn(move || {
            match mic_stream(name.as_deref(), shared.clone()) {
                Ok(stream) => {
                    while !stop_flag.load(Ordering::Acquire) && !shared.stale() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    drop(stream);
                }
                Err(e) => {
                    shared.mic_failed_ms.store(now_ms(), Ordering::Release);
                    eprintln!("kumo: meetings cannot hear the microphone: {e}");
                    if let Ok(mut error) = shared.error.lock() {
                        *error = Some(format!("cannot hear your microphone: {e}"));
                    }
                }
            }
            done_flag.store(true, Ordering::Release);
        });
    if spawned.is_err() {
        done.store(true, Ordering::Release);
    }
    Mic { stop, done }
}

fn mic_stream(name: Option<&str>, shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let named = name.and_then(|n| {
        host.input_devices()
            .ok()?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == n))
    });
    let device = named
        .or_else(|| host.default_input_device())
        .ok_or("no microphone")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let mut resampler = Resampler::new(config.sample_rate, config.channels);
    let mut chunker = Chunker::default();
    let mut mono = Vec::new();
    let mut ints = Vec::new();
    let mut take = move |samples: &[i16]| {
        if !shared.mic_live.load(Ordering::Acquire) {
            // Muted: as the call's track, nothing of you is heard.
            chunker = Chunker::default();
            return;
        }
        mono.clear();
        resampler.push(samples, &mut mono);
        shared.deliver(None, chunker.push(&mono, now_ms()));
    };
    let error = |e| eprintln!("kumo: meeting microphone: {e}");
    let stream = match supported.sample_format() {
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _: &cpal::InputCallbackInfo| take(data),
            error,
            None,
        ),
        cpal::SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                ints.clear();
                ints.extend(data.iter().map(|&s| f32_to_i16(s)));
                take(&ints);
            },
            error,
            None,
        ),
        other => return Err(format!("unsupported microphone format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(at_ms: i64) -> (i64, Vec<i16>) {
        (at_ms, vec![1; crate::pcm::CHUNK])
    }

    #[tokio::test]
    async fn audio_left_from_before_a_pause_in_polling_is_dropped() {
        let listener = Listener::new(Handle::current());
        listener.listen(true);
        listener.shared.deliver(Some("p-anna"), vec![chunk(1_000)]);
        listener.listen(true);
        assert_eq!(listener.take().len(), 1, "polled in time: kept");

        listener.shared.deliver(Some("p-anna"), vec![chunk(2_000)]);
        // Nobody polled for longer than the taps wait (the Relay stopped, say).
        listener
            .shared
            .polled_ms
            .store(now_ms() - STALE_MS - 1, Ordering::Release);
        assert_eq!(listener.capturing(), 0);
        listener.listen(true);
        assert!(listener.take().is_empty(), "stale audio is not handed out");
    }

    #[tokio::test]
    async fn not_listening_drops_everything_and_a_microphone_error_is_told_once() {
        let listener = Listener::new(Handle::current());
        listener.listen(true);
        listener.shared.deliver(None, vec![chunk(1_000)]);
        listener.listen(false);
        assert!(listener.take().is_empty());
        assert_eq!(listener.capturing(), 0);

        *listener.shared.error.lock().unwrap() = Some("cannot hear your microphone: x".into());
        assert_eq!(
            listener.take_error().as_deref(),
            Some("cannot hear your microphone: x")
        );
        assert_eq!(listener.take_error(), None);
    }
}
