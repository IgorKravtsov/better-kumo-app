//! Remote audio as PCM for whoever asks ([`AudioTap`]), while it keeps asking. libwebrtc plays
//! remote audio through the audio device module by itself; a tap reads a track's samples on the
//! side, at the rate and channel count the tap wants.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use libwebrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use libwebrtc::audio_track::RtcAudioTrack;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// Receives the PCM of remote audio tracks, and hears about the engine's microphone (a tap that
/// wants your own voice too has to capture it itself: libwebrtc's audio device module feeds the
/// microphone straight into the send stream and gives track sinks no samples).
pub trait AudioTap: Send + Sync + 'static {
    /// Whether to tap this remote audio track.
    fn wants(&self, peer_id: &str, media_tag: &str) -> bool;
    /// Taps run while this holds; it is asked at least once a second.
    fn active(&self) -> bool;
    /// A tap on this track (re)starts: earlier samples of it are not continued.
    fn started(&self, peer_id: &str, media_tag: &str) {
        let _ = (peer_id, media_tag);
    }
    /// Samples of a tapped track (10 ms at a time): interleaved, at `sample_rate` with `channels`.
    fn frame(
        &self,
        peer_id: &str,
        media_tag: &str,
        samples: &[i16],
        sample_rate: u32,
        channels: u16,
    );
    /// Whether any microphone track the engine opened is on now.
    fn microphone_live(&self, live: bool) {
        let _ = live;
    }
    /// The engine records from another microphone, by name (`None`: the system default).
    fn microphone_changed(&self, name: Option<String>) {
        let _ = name;
    }
}

/// The tap with the sample rate and channel count it wants.
pub(crate) type Wanted = (Arc<dyn AudioTap>, u32, u16);

pub(crate) struct Taps {
    runtime: Handle,
    tap: Mutex<Option<Wanted>>,
    running: Mutex<HashMap<(String, String), JoinHandle<()>>>,
}

impl Taps {
    pub fn new(runtime: Handle) -> Self {
        Self {
            runtime,
            tap: Mutex::default(),
            running: Mutex::default(),
        }
    }

    pub fn set(&self, tap: Option<Wanted>) {
        self.stop();
        if let Ok(mut slot) = self.tap.lock() {
            *slot = tap;
        }
    }

    pub fn tap(&self) -> Option<Arc<dyn AudioTap>> {
        self.tap
            .lock()
            .ok()
            .and_then(|t| t.as_ref().map(|(tap, ..)| tap.clone()))
    }

    /// Taps `track` if the tap wants it and is active, unless a live tap already does
    /// (`replace` restarts it on a new track).
    pub fn start(&self, peer: &str, tag: &str, track: RtcAudioTrack, replace: bool) {
        let Some((tap, rate, channels)) = self.tap.lock().ok().and_then(|t| t.clone()) else {
            return;
        };
        if !tap.wants(peer, tag) || !tap.active() {
            return;
        }
        let Ok(mut running) = self.running.lock() else {
            return;
        };
        let key = (peer.to_string(), tag.to_string());
        if let Some(old) = running.get(&key) {
            if !replace && !old.is_finished() {
                return;
            }
            old.abort();
        }
        let (peer, tag) = key.clone();
        let task = self.runtime.spawn(async move {
            tap.started(&peer, &tag);
            let mut stream = NativeAudioStream::with_options(
                track,
                rate as i32,
                i32::from(channels),
                NativeAudioStreamOptions {
                    // 10 ms frames; half a second of slack for a busy runtime.
                    queue_size_frames: Some(50),
                },
            );
            while tap.active() {
                let frame = match tokio::time::timeout(Duration::from_secs(1), stream.next()).await
                {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(_) => continue,
                };
                tap.frame(
                    &peer,
                    &tag,
                    &frame.data,
                    frame.sample_rate,
                    frame.num_channels as u16,
                );
            }
            stream.close();
        });
        running.insert(key, task);
    }

    pub fn remove(&self, peer: &str, tag: &str) {
        if let Some(t) = self
            .running
            .lock()
            .ok()
            .and_then(|mut r| r.remove(&(peer.to_string(), tag.to_string())))
        {
            t.abort();
        }
    }

    pub fn live(&self) -> usize {
        self.running
            .lock()
            .map(|r| r.values().filter(|t| !t.is_finished()).count())
            .unwrap_or(0)
    }

    pub fn stop(&self) {
        if let Ok(mut running) = self.running.lock() {
            for (_, t) in running.drain() {
                t.abort();
            }
        }
    }
}

impl Drop for Taps {
    fn drop(&mut self) {
        self.stop();
    }
}
