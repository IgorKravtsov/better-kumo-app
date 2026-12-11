//! A [`webrtc_engine::MediaEngine`] on LiveKit's `libwebrtc` bindings (Google's libwebrtc,
//! prebuilt). One per process: every client on it shares one audio device module.
//!
//! - Microphone: a device audio track on libwebrtc's platform audio device module, so capture
//!   goes through libwebrtc's audio processing (echo cancellation, noise suppression, gain
//!   control — libwebrtc's defaults for device tracks).
//! - Remote audio: played by the same audio device module (mixed, echo-cancelled against
//!   the microphone).
//! - Remote video: the newest decoded frame, converted to RGBA when the UI asks for it
//!   ([`WebRtcEngine::latest_frame`]).
//! - Camera: libwebrtc has no camera capture; the app pushes frames
//!   ([`WebRtcEngine::push_camera_frame`]).
//! - Screen: libwebrtc's desktop capturer.
//! - Audio taps: remote audio as PCM while someone asks ([`AudioTap`]).
//! - Audio levels: the microphone's and each remote track's, from libwebrtc's stats.

pub mod output_format;
mod playout;
#[cfg(target_os = "macos")]
mod sck_window;
mod tap;

pub use tap::AudioTap;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::StreamExt;
use libwebrtc::audio_track::RtcAudioTrack;
use libwebrtc::desktop_capturer::{
    DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
};
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::{
    AnswerOptions, OfferOptions, PeerConnection as RtcPeerConnection, PeerConnectionState,
};
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::peer_connection_factory::{
    IceServer, IceTransportsType, PeerConnectionFactory, RtcConfiguration,
};
use libwebrtc::rtp_parameters::RtpEncodingParameters as RtcEncoding;
use libwebrtc::rtp_transceiver::{RtpTransceiver, RtpTransceiverDirection, RtpTransceiverInit};
use libwebrtc::session_description::{SdpType as RtcSdpType, SessionDescription};
use libwebrtc::stats::RtcStats;
use libwebrtc::video_frame::{I420Buffer, VideoFormatType, VideoFrame, VideoRotation};
use libwebrtc::video_source::VideoResolution;
use libwebrtc::video_source::native::NativeVideoSource;
use libwebrtc::video_stream::native::NativeVideoStream;
use libwebrtc::video_track::RtcVideoTrack;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use webrtc_engine::{
    AudioLevels, Direction, Error, IceConfig, LocalSource, MediaEngine, MediaKind, PacketCounts,
    PeerConnection, RemoteAudioLevel, Result, RtpEncodingParameters, SdpType,
};

fn engine_err(e: impl std::fmt::Debug) -> Error {
    Error::Engine(format!("{e:?}"))
}

/// An audio input or output device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub index: u16,
    pub name: String,
    pub guid: String,
}

/// A decoded video frame, RGBA (8 bits per channel, row-major, no padding).
#[derive(Debug, Clone)]
pub struct RgbaFrame {
    /// Unique and increasing across every remote frame: a new number is a new frame.
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub data: Arc<Vec<u8>>,
}

/// Numbers remote frames ([`RgbaFrame::seq`]).
static FRAME_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A remote track's newest frame: kept as decoded, converted to RGBA only when asked for
/// (most frames are never shown: the UI polls slower than cameras send).
#[derive(Default)]
struct Latest {
    seq: u64,
    native: Option<libwebrtc::video_frame::BoxVideoBuffer>,
    rgba: Option<RgbaFrame>,
}

impl Latest {
    /// The newest frame as RGBA. The conversion runs without any lock held, so neither the
    /// track's frame sink nor other tracks wait for libyuv.
    fn rgba(slot: &Mutex<Latest>) -> Option<RgbaFrame> {
        let (seq, buffer) = {
            let mut latest = slot.lock().expect("frame");
            match latest.native.take() {
                Some(buffer) => (latest.seq, buffer),
                None => return latest.rgba.clone(),
            }
        };
        let (w, h) = (buffer.width(), buffer.height());
        let mut data = vec![0u8; (w * h * 4) as usize];
        // libyuv's "ABGR" is R, G, B, A in memory.
        buffer.to_argb(VideoFormatType::ABGR, &mut data, w * 4, w as i32, h as i32);
        let frame = RgbaFrame {
            seq,
            width: w,
            height: h,
            data: Arc::new(data),
        };
        let mut latest = slot.lock().expect("frame");
        // Another caller may have converted a newer frame meanwhile.
        if latest.rgba.as_ref().is_none_or(|f| f.seq < seq) {
            latest.rgba = Some(frame.clone());
        }
        Some(frame)
    }
}

/// Something on the computer that can be shared: a whole screen or one window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSource {
    pub window: bool,
    /// libwebrtc's source id (a display or window id).
    pub id: u64,
    pub title: String,
}

/// What Present shares.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScreenChoice {
    /// The system's own picker where there is one (macOS ScreenCaptureKit), else the main screen.
    #[default]
    System,
    Source(ScreenSource),
}

/// Called when a new frame is available for `(peer_id, media_tag)`.
pub type FrameListener = Arc<dyn Fn(&str, &str) + Send + Sync>;

struct LocalTrack {
    source: LocalSource,
    enabled: bool,
    track: MediaStreamTrack,
    video: Option<NativeVideoSource>,
    stop: Option<Arc<AtomicBool>>,
}

/// The peer id [`WebRtcEngine::latest_frame`] keeps your own screen share under.
pub const LOCAL_PEER: &str = "";

struct RemoteVideo {
    latest: Arc<Mutex<Latest>>,
    task: JoinHandle<()>,
}

pub struct WebRtcEngine {
    factory: PeerConnectionFactory,
    runtime: Handle,
    /// Open local tracks by track id: each belongs to the call that opened it, so one call's
    /// teardown cannot close the next one's.
    local: Mutex<HashMap<String, LocalTrack>>,
    /// Makes track ids unique (libwebrtc's id is the label).
    next_track: std::sync::atomic::AtomicU64,
    remote_video: Mutex<HashMap<(String, String), RemoteVideo>>,
    listener: Mutex<Option<FrameListener>>,
    taps: tap::Taps,
    /// Restarts a speaker that plays slower than real time.
    playout: Mutex<playout::PlayoutWatch>,
    /// The heard track whose pace [`Self::playout`] measures.
    probe: Mutex<Option<playout::Probe>>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    output: Mutex<output_format::OutputWatch>,
    screen_choice: Mutex<ScreenChoice>,
    /// The screen being shared has given a picture (with the system's picker: once one was
    /// chosen in it).
    screen_live: Arc<AtomicBool>,
    /// The shared screen is sent at most this high (its width in proportion); 0: as it is.
    screen_max_height: Arc<std::sync::atomic::AtomicU32>,
    /// Remote audio tracks by `(peer, media tag)`, to turn people up or down.
    remote_audio: Mutex<HashMap<(String, String), RtcAudioTrack>>,
    audio_rules: Mutex<AudioRules>,
    /// The connections made here, for their audio levels; each lives while its [`WebRtcPc`]
    /// holds the token.
    pcs: Mutex<Vec<(Weak<()>, RtcPeerConnection)>>,
    /// Never used: closing the last connection (the capability probes are such) terminates the
    /// platform audio module, and LiveKit's proxy never initialises it again.
    _keep_audio: Option<RtcPeerConnection>,
}

/// Whom you hear among the people you are subscribed to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AudioRules {
    deafened: bool,
    silenced: HashSet<String>,
    /// Peer id prefixes muted as a group (another client's volume at 0), whatever the call's
    /// rules say.
    muted_groups: HashSet<String>,
}

impl AudioRules {
    fn audible(&self, peer: &str) -> bool {
        !self.deafened
            && !self.silenced.contains(peer)
            && !self
                .muted_groups
                .iter()
                .any(|g| peer.starts_with(g.as_str()))
    }

    fn apply(&self, remote: &HashMap<(String, String), RtcAudioTrack>) {
        for ((peer, _), track) in remote {
            track.set_enabled(self.audible(peer));
        }
    }
}

impl WebRtcEngine {
    /// Creates the factory and turns on the platform audio device module (capture and
    /// playout through the system's default devices).
    pub fn new(runtime: Handle) -> Arc<Self> {
        let factory = PeerConnectionFactory::default();
        if factory.acquire_platform_adm() {
            factory.set_adm_playout_enabled(true);
            factory.set_adm_recording_enabled(true);
        }
        let keep_audio = factory
            .create_peer_connection(RtcConfiguration::default())
            .ok();
        let engine = Arc::new(Self {
            factory,
            runtime: runtime.clone(),
            local: Mutex::default(),
            next_track: Default::default(),
            remote_video: Mutex::default(),
            listener: Mutex::default(),
            taps: tap::Taps::new(runtime.clone()),
            playout: Mutex::default(),
            probe: Mutex::default(),
            // Read here, once, so a change before the first call counts.
            output: Mutex::new({
                let mut watch = output_format::OutputWatch::default();
                watch.sample(std::time::Instant::now(), output_format::read());
                watch
            }),
            screen_choice: Mutex::default(),
            screen_live: Arc::default(),
            screen_max_height: Arc::default(),
            remote_audio: Mutex::default(),
            audio_rules: Mutex::default(),
            pcs: Mutex::default(),
            _keep_audio: keep_audio,
        });
        #[cfg(target_os = "macos")]
        {
            let weak = Arc::downgrade(&engine);
            runtime.spawn(async move {
                loop {
                    // A second from the end of the last reading, however long it took: two
                    // taken back to back would pass for a settled format.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let Some(engine) = weak.upgrade() else { break };
                    let idle = engine.remote_audio.lock().expect("remote audio").is_empty();
                    drop(engine);
                    if idle {
                        continue;
                    }
                    // CoreAudio can take its time with Bluetooth and aggregate devices.
                    let Ok(reading) = tokio::task::spawn_blocking(output_format::read).await else {
                        continue;
                    };
                    let Some(engine) = weak.upgrade() else { break };
                    engine.watch_output(reading);
                }
            });
        }
        engine
    }

    /// The screens and windows that can be shared, screens first. Empty where the system
    /// lists none (macOS lists screens only through its own picker: use [`ScreenChoice::System`]).
    pub fn screen_sources(&self) -> Vec<ScreenSource> {
        let mut out = Vec::new();
        for window in [false, true] {
            let Some(capturer) = DesktopCapturer::new(capturer_options(window)) else {
                continue;
            };
            for (n, source) in capturer.get_source_list().into_iter().enumerate() {
                let title = source.title();
                let title = if !title.trim().is_empty() {
                    title
                } else if window {
                    continue;
                } else {
                    format!("Screen {}", n + 1)
                };
                out.push(ScreenSource {
                    window,
                    id: source.id(),
                    title,
                });
            }
        }
        out
    }

    /// What the next screen share captures.
    pub fn set_screen_choice(&self, choice: ScreenChoice) {
        *self.screen_choice.lock().expect("screen choice") = choice;
    }

    /// Sends the shared screen at most `height` pixels high (0: at its own size), from its next
    /// picture on: smaller takes less memory and processor (the encoder holds several frames of
    /// it), larger keeps small text sharp.
    pub fn set_screen_max_height(&self, height: u32) {
        self.screen_max_height.store(height, Ordering::Relaxed);
    }

    /// The shared screen's first picture has come: the system's picker, if any, was answered.
    pub fn screen_live(&self) -> bool {
        self.screen_live.load(Ordering::Relaxed)
    }

    /// Hear nobody (`deafened`) or not these peers (`silenced`, by peer id: e.g. people whose
    /// voice reaches you another way). Applies to the
    /// tracks you are subscribed to now and later.
    pub fn set_audio_rules(&self, deafened: bool, silenced: HashSet<String>) {
        let mut current = self.audio_rules.lock().expect("audio rules");
        let rules = AudioRules {
            deafened,
            silenced,
            muted_groups: current.muted_groups.clone(),
        };
        if *current == rules {
            return;
        }
        rules.apply(&self.remote_audio.lock().expect("remote audio"));
        *current = rules;
    }

    /// Mutes or unmutes every remote audio track whose peer id starts with `prefix` (another
    /// client on this engine, e.g. a second channel's viewer), on top of [`Self::set_audio_rules`].
    pub fn set_group_muted(&self, prefix: &str, muted: bool) {
        let mut current = self.audio_rules.lock().expect("audio rules");
        let mut rules = current.clone();
        if muted {
            rules.muted_groups.insert(prefix.to_string());
        } else {
            rules.muted_groups.remove(prefix);
        }
        if *current == rules {
            return;
        }
        rules.apply(&self.remote_audio.lock().expect("remote audio"));
        *current = rules;
    }

    pub fn recording_devices(&self) -> Vec<AudioDevice> {
        (0..self.factory.recording_devices().max(0) as u16)
            .map(|index| AudioDevice {
                index,
                name: self.factory.recording_device_name(index),
                guid: self.factory.recording_device_guid(index),
            })
            .collect()
    }

    pub fn playout_devices(&self) -> Vec<AudioDevice> {
        (0..self.factory.playout_devices().max(0) as u16)
            .map(|index| AudioDevice {
                index,
                name: self.factory.playout_device_name(index),
                guid: self.factory.playout_device_guid(index),
            })
            .collect()
    }

    /// Capture opened before macOS allowed the microphone records silence until it reopens.
    pub fn restart_recording(&self) {
        self.factory.set_adm_recording_enabled(false);
        self.factory.set_adm_recording_enabled(true);
    }

    pub fn recording_state(&self) -> String {
        format!(
            "adm active {}, recording enabled {}, initialized {}, devices {:?}",
            self.factory.is_platform_adm_active(),
            self.factory.adm_recording_enabled(),
            self.factory.recording_is_initialized(),
            self.recording_devices()
                .into_iter()
                .map(|d| d.name)
                .collect::<Vec<_>>(),
        )
    }

    pub fn set_recording_device(&self, guid: &str) -> bool {
        let name = self
            .recording_devices()
            .into_iter()
            .find(|d| d.guid == guid)
            .map(|d| d.name);
        if let Some(tap) = self.taps.tap() {
            tap.microphone_changed(name);
        }
        self.factory.set_recording_device_by_guid(guid)
    }

    /// Sets who taps remote audio (`None`: nobody), and the format it wants: `sample_rate`
    /// and `channels` as libwebrtc should deliver them. Stops the taps running now.
    pub fn set_audio_tap(&self, tap: Option<Arc<dyn AudioTap>>, sample_rate: u32, channels: u16) {
        let live = self.microphone_live(&self.local.lock().expect("local"));
        if let Some(tap) = &tap {
            tap.microphone_live(live);
        }
        self.taps.set(tap.map(|t| (t, sample_rate, channels)));
    }

    /// Taps every remote audio track the tap wants that no live tap reads yet (taps end by
    /// themselves once the tap is no longer [`AudioTap::active`]).
    pub fn tap_remote_audio(&self) {
        let tracks: Vec<((String, String), RtcAudioTrack)> = self
            .remote_audio
            .lock()
            .map(|t| t.iter().map(|(k, t)| (k.clone(), t.clone())).collect())
            .unwrap_or_default();
        for ((peer, tag), track) in tracks {
            self.taps.start(&peer, &tag, track, false);
        }
    }

    /// Stops every tap now.
    pub fn stop_audio_taps(&self) {
        self.taps.stop();
    }

    /// How many remote audio tracks are being tapped now.
    pub fn audio_taps_running(&self) -> usize {
        self.taps.live()
    }

    pub fn set_playout_device(&self, guid: &str) -> bool {
        self.factory.set_playout_device_by_guid(guid)
    }

    /// Called (from a media thread) whenever a remote video track has a new frame.
    pub fn set_frame_listener(&self, listener: Option<FrameListener>) {
        *self.listener.lock().expect("listener") = listener;
    }

    /// The last decoded frame of a remote video track (`cam-video` or `screen-video`).
    pub fn latest_frame(&self, peer_id: &str, media_tag: &str) -> Option<RgbaFrame> {
        let slot = self
            .remote_video
            .lock()
            .expect("remote video")
            .get(&(peer_id.to_string(), media_tag.to_string()))?
            .latest
            .clone();
        Latest::rgba(&slot)
    }

    /// Keeps the last frame of `video` under `(peer_id, media_tag)` for [`Self::latest_frame`].
    fn watch_video(&self, peer_id: &str, media_tag: &str, video: RtcVideoTrack) {
        let latest = Arc::new(Mutex::new(Latest::default()));
        let (slot, key) = (latest.clone(), (peer_id.to_string(), media_tag.to_string()));
        let listener = self.listener.lock().expect("listener").clone();
        let (peer, tag) = key.clone();
        let task = self.runtime.spawn(async move {
            let mut stream = NativeVideoStream::new(video);
            while let Some(frame) = stream.next().await {
                *slot.lock().expect("frame") = Latest {
                    seq: FRAME_SEQ.fetch_add(1, Ordering::Relaxed),
                    native: Some(frame.buffer),
                    rgba: None,
                };
                if let Some(listener) = &listener {
                    listener(&peer, &tag);
                }
            }
        });
        if let Some(old) = self
            .remote_video
            .lock()
            .expect("remote video")
            .insert(key, RemoteVideo { latest, task })
        {
            old.task.abort();
        }
    }

    /// Feeds a camera frame (RGBA) to the camera tracks, when the camera is on.
    pub fn push_camera_frame(&self, width: u32, height: u32, rgba: &[u8]) -> bool {
        let local = self.local.lock().expect("local");
        let mut fed = false;
        for video in local
            .values()
            .filter(|t| t.source == LocalSource::Camera)
            .filter_map(|t| t.video.as_ref())
        {
            fed |= capture_rgba(
                video,
                width,
                height,
                rgba,
                (width * 4) as usize,
                VideoFormatType::ABGR,
                0,
            );
        }
        fed
    }

    fn microphone_live(&self, local: &HashMap<String, LocalTrack>) -> bool {
        local
            .values()
            .any(|t| t.source == LocalSource::Microphone && t.enabled)
    }

    /// Tells the audio tap whether any open microphone track is on.
    fn sync_mic_live(&self, local: &HashMap<String, LocalTrack>) {
        if let Some(tap) = self.taps.tap() {
            tap.microphone_live(self.microphone_live(local));
        }
    }

    /// Restarts playout when the speaker pulls the heard audio off real time (see
    /// [`playout`]): what leaving the call and joining again did by hand.
    fn watch_playout(&self, trace: bool) {
        let samples: HashMap<String, u64> = {
            let remote = self.remote_audio.lock().expect("remote audio");
            let mut probe = self.probe.lock().expect("probe");
            let stale = probe
                .as_ref()
                .is_none_or(|p| !p.alive() || !remote.contains_key(&p.key));
            if stale {
                let next = probe.as_ref().map_or(0, |p| p.id + 1);
                *probe = remote.iter().next().map(|(key, track)| {
                    playout::Probe::start(&self.runtime, key.clone(), track.clone(), next)
                });
            }
            probe
                .as_ref()
                .map(|p| (p.id.to_string(), p.samples()))
                .into_iter()
                .collect()
        };
        let verdict = self
            .playout
            .lock()
            .expect("playout")
            .sample(std::time::Instant::now(), samples);
        match verdict {
            playout::Verdict::Restart(rate) => {
                eprintln!(
                    "webrtc: the speaker plays at {:.0} % of real time; restarting playout",
                    rate * 100.0
                );
                self.factory.set_adm_playout_enabled(false);
                self.factory.set_adm_playout_enabled(true);
            }
            playout::Verdict::Rate(rate) if trace => {
                eprintln!("webrtc: playout at {:.0} % of real time", rate * 100.0)
            }
            _ => {}
        }
    }

    /// Called only while someone is heard (Daily or Agora). A change made in between restarts
    /// playout at the next call: a needless restart costs a moment of audio, a missed one a
    /// pitched call.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn watch_output(&self, reading: Option<output_format::Reading>) {
        if !self.factory.is_platform_adm_active() || !self.factory.adm_playout_enabled() {
            return;
        }
        let now = std::time::Instant::now();
        if self.output.lock().expect("output").sample(now, reading) {
            eprintln!("webrtc: an output device changed its format; restarting playout");
            self.factory.set_adm_playout_enabled(false);
            self.factory.set_adm_playout_enabled(true);
            self.playout.lock().expect("playout").restarted(now);
        }
    }

    /// A video source for a shared screen or window, and its track.
    fn screen_track(&self) -> (NativeVideoSource, MediaStreamTrack) {
        let source = NativeVideoSource::new(
            VideoResolution {
                width: 1920,
                height: 1080,
            },
            true,
        );
        let label = format!("screen-{}", self.next_track.fetch_add(1, Ordering::Relaxed));
        let track =
            MediaStreamTrack::Video(self.factory.create_video_track(&label, source.clone()));
        (source, track)
    }

    /// One window, with ScreenCaptureKit (see `sck_window`).
    #[cfg(target_os = "macos")]
    fn open_window(&self, wanted: &ScreenSource) -> Result<LocalTrack> {
        let (source, track) = self.screen_track();
        let live = self.screen_live.clone();
        live.store(false, Ordering::Relaxed);
        let max_height = self.screen_max_height.clone();
        let target = source.clone();
        let window_id = u32::try_from(wanted.id)
            .map_err(|_| Error::Engine(format!("{} is not a window", wanted.title)))?;
        let capture = blocking(|| {
            sck_window::WindowCapture::start(
                window_id,
                self.screen_max_height.load(Ordering::Relaxed),
                Box::new(move |width, height, data, stride| {
                    live.store(true, Ordering::Relaxed);
                    capture_rgba(
                        &target,
                        width,
                        height,
                        data,
                        stride,
                        VideoFormatType::ARGB,
                        max_height.load(Ordering::Relaxed),
                    );
                }),
            )
        })
        .map_err(|e| Error::Engine(format!("{}: {e}", wanted.title)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        // Holds the capture until the track is closed (`close_source` sets `stop`).
        std::thread::Builder::new()
            .name("webrtc-window-capture".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    capture.repeat_stale();
                    std::thread::sleep(Duration::from_millis(100));
                }
                drop(capture);
            })
            .map_err(engine_err)?;
        Ok(LocalTrack {
            source: LocalSource::Screen,
            enabled: true,
            track,
            video: Some(source),
            stop: Some(stop),
        })
    }

    fn open_screen(&self) -> Result<LocalTrack> {
        let choice = self.screen_choice.lock().expect("screen choice").clone();
        #[cfg(target_os = "macos")]
        if let ScreenChoice::Source(wanted) = &choice
            && wanted.window
        {
            return self.open_window(wanted);
        }
        let (mut capturer, picked) = match &choice {
            ScreenChoice::System => {
                let mut options = DesktopCapturerOptions::new(DesktopCaptureSourceType::Screen);
                options.set_include_cursor(true);
                let capturer = DesktopCapturer::new(options)
                    .ok_or_else(|| Error::Engine("no screen capturer".into()))?;
                (capturer, None)
            }
            ScreenChoice::Source(wanted) => {
                let capturer = DesktopCapturer::new(capturer_options(wanted.window))
                    .ok_or_else(|| Error::Engine("no screen capturer".into()))?;
                let source = capturer
                    .get_source_list()
                    .into_iter()
                    .find(|s| s.id() == wanted.id)
                    .ok_or_else(|| Error::Engine(format!("{} is no longer there", wanted.title)))?;
                (capturer, Some(source))
            }
        };
        let (source, track) = self.screen_track();
        let stop = Arc::new(AtomicBool::new(false));
        let (frame_source, stop_flag) = (source.clone(), stop.clone());
        let live = self.screen_live.clone();
        live.store(false, Ordering::Relaxed);
        let max_height = self.screen_max_height.clone();
        std::thread::Builder::new()
            .name("webrtc-screen-capture".into())
            .spawn(move || {
                let target = frame_source.clone();
                capturer.start_capture(picked, move |frame| {
                    if let Ok(frame) = frame {
                        live.store(true, Ordering::Relaxed);
                        // Desktop frames are 32-bit BGRA in memory (libyuv's "ARGB").
                        let (w, h) = (frame.width().max(0) as u32, frame.height().max(0) as u32);
                        capture_rgba(
                            &target,
                            w,
                            h,
                            frame.data(),
                            frame.stride() as usize,
                            VideoFormatType::ARGB,
                            max_height.load(Ordering::Relaxed),
                        );
                    }
                });
                while !stop_flag.load(Ordering::Relaxed) {
                    capturer.capture_frame();
                    std::thread::sleep(Duration::from_millis(66));
                }
            })
            .map_err(engine_err)?;
        Ok(LocalTrack {
            source: LocalSource::Screen,
            enabled: true,
            track,
            video: Some(source),
            stop: Some(stop),
        })
    }
}

/// Runs `wait`, which may block for seconds, letting tokio move this worker's other tasks elsewhere.
#[cfg(target_os = "macos")]
fn blocking<T>(wait: impl FnOnce() -> T) -> T {
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(wait),
        _ => wait(),
    }
}

/// A capturer that lists its sources (no system picker), with the cursor for screens.
fn capturer_options(window: bool) -> DesktopCapturerOptions {
    let mut options = DesktopCapturerOptions::new(if window {
        DesktopCaptureSourceType::Window
    } else {
        DesktopCaptureSourceType::Screen
    });
    options.set_include_cursor(!window);
    #[cfg(target_os = "macos")]
    options.set_sck_system_picker(false);
    options
}

/// Converts a 32-bit frame to I420 and hands it to a video source.
fn capture_rgba(
    source: &NativeVideoSource,
    width: u32,
    height: u32,
    data: &[u8],
    stride: usize,
    format: VideoFormatType,
    max_height: u32,
) -> bool {
    if width == 0 || height == 0 || data.len() < stride * height as usize {
        return false;
    }
    let mut buffer = I420Buffer::new(width, height);
    let (sy, su, sv) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    let convert = match format {
        VideoFormatType::ABGR => libwebrtc::native::yuv_helper::abgr_to_i420,
        _ => libwebrtc::native::yuv_helper::argb_to_i420,
    };
    convert(
        data,
        stride as u32,
        y,
        sy,
        u,
        su,
        v,
        sv,
        width as i32,
        height as i32,
    );
    if let Some((w, h)) = scaled_size(width, height, max_height) {
        buffer = buffer.scale(w as i32, h as i32);
    }
    let frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
    // `false` only means no sink consumes the source yet.
    source.capture_frame(&frame);
    true
}

/// The size a `width`×`height` picture is sent at to be at most `max_height` high (`None`: as
/// it is). Even sides, as I420 halves them for colour.
fn scaled_size(width: u32, height: u32, max_height: u32) -> Option<(u32, u32)> {
    if max_height == 0 || height <= max_height {
        return None;
    }
    let w = (u64::from(width) * u64::from(max_height) / u64::from(height)) as u32;
    Some((w.max(2) & !1, max_height.max(2) & !1))
}

fn ice_servers(ice: &IceConfig) -> Vec<IceServer> {
    ice.ice_servers
        .iter()
        .map(|s| IceServer {
            urls: s.urls.to_vec(),
            username: s.username.clone().unwrap_or_default(),
            password: s.credential.clone().unwrap_or_default(),
        })
        .collect()
}

impl MediaEngine for WebRtcEngine {
    type Pc = WebRtcPc;

    async fn capability_offers(&self) -> std::result::Result<(String, String), Error> {
        let mut offers = Vec::new();
        for direction in [
            RtpTransceiverDirection::RecvOnly,
            RtpTransceiverDirection::SendOnly,
        ] {
            let pc = self
                .factory
                .create_peer_connection(RtcConfiguration::default())
                .map_err(engine_err)?;
            pc.add_transceiver_for_media(
                libwebrtc::MediaType::Audio,
                RtpTransceiverInit {
                    direction,
                    stream_ids: vec![],
                    send_encodings: vec![],
                },
            )
            .map_err(engine_err)?;
            let l3t3 = RtcEncoding {
                scalability_mode: Some("L3T3".into()),
                ..Default::default()
            };
            pc.add_transceiver_for_media(
                libwebrtc::MediaType::Video,
                RtpTransceiverInit {
                    direction,
                    stream_ids: vec![],
                    send_encodings: vec![l3t3],
                },
            )
            .map_err(engine_err)?;
            let offer = pc
                .create_offer(OfferOptions::default())
                .await
                .map_err(engine_err)?;
            pc.close();
            offers.push(offer.to_string());
        }
        let send = offers.pop().unwrap_or_default();
        let recv = offers.pop().unwrap_or_default();
        Ok((recv, send))
    }

    fn create_peer_connection(&self, ice: &IceConfig) -> std::result::Result<WebRtcPc, Error> {
        let mut config = RtcConfiguration::default();
        config.ice_servers = ice_servers(ice);
        if ice.ice_transport_policy.as_deref() == Some("relay") {
            config.ice_transport_type = IceTransportsType::Relay;
        }
        let pc = self
            .factory
            .create_peer_connection(config)
            .map_err(engine_err)?;
        let alive = Arc::new(());
        self.pcs
            .lock()
            .expect("pcs")
            .push((Arc::downgrade(&alive), pc.clone()));
        Ok(WebRtcPc {
            pc,
            senders: Mutex::default(),
            local: Mutex::default(),
            _alive: alive,
        })
    }

    fn open_source(&self, source: LocalSource) -> std::result::Result<MediaStreamTrack, Error> {
        let n = self.next_track.fetch_add(1, Ordering::Relaxed);
        let local = match source {
            LocalSource::Microphone => LocalTrack {
                source,
                enabled: true,
                track: MediaStreamTrack::Audio(
                    self.factory
                        .create_device_audio_track(&format!("microphone-{n}")),
                ),
                video: None,
                stop: None,
            },
            LocalSource::Camera => {
                let video = NativeVideoSource::new(
                    VideoResolution {
                        width: 640,
                        height: 640,
                    },
                    false,
                );
                LocalTrack {
                    source,
                    enabled: true,
                    track: MediaStreamTrack::Video(
                        self.factory
                            .create_video_track(&format!("camera-{n}"), video.clone()),
                    ),
                    video: Some(video),
                    stop: None,
                }
            }
            LocalSource::Screen => self.open_screen()?,
        };
        let track = local.track.clone();
        if let (LocalSource::Screen, MediaStreamTrack::Video(video)) = (local.source, &track) {
            // Your own presentation, to show you what the others see.
            self.watch_video(LOCAL_PEER, "screen-video", video.clone());
        }
        let mut open = self.local.lock().expect("local");
        open.insert(track.id(), local);
        self.sync_mic_live(&open);
        Ok(track)
    }

    fn track_id(&self, track: &MediaStreamTrack) -> String {
        track.id()
    }

    fn set_source_enabled(&self, track_id: &str, enabled: bool) {
        let mut open = self.local.lock().expect("local");
        if let Some(t) = open.get_mut(track_id) {
            t.track.set_enabled(enabled);
            t.enabled = enabled;
        }
        self.sync_mic_live(&open);
    }

    fn close_source(&self, track_id: &str) {
        let mut open = self.local.lock().expect("local");
        if let Some(t) = open.remove(track_id) {
            t.track.set_enabled(false);
            if t.source == LocalSource::Screen {
                self.remote_track_removed(LOCAL_PEER, "screen-video");
            }
            if let Some(stop) = t.stop {
                stop.store(true, Ordering::Relaxed);
            }
        }
        self.sync_mic_live(&open);
    }

    fn remote_track_added(&self, peer_id: &str, media_tag: &str, track: MediaStreamTrack) {
        // Remote audio plays through the audio device module by itself; a tap may read it.
        let video = match track {
            MediaStreamTrack::Video(video) => video,
            MediaStreamTrack::Audio(audio) => {
                audio.set_enabled(
                    self.audio_rules
                        .lock()
                        .expect("audio rules")
                        .audible(peer_id),
                );
                self.remote_audio
                    .lock()
                    .expect("remote audio")
                    .insert((peer_id.to_string(), media_tag.to_string()), audio.clone());
                self.taps.start(peer_id, media_tag, audio, true);
                return;
            }
        };
        self.watch_video(peer_id, media_tag, video);
    }

    fn remote_track_removed(&self, peer_id: &str, media_tag: &str) {
        self.remote_audio
            .lock()
            .expect("remote audio")
            .remove(&(peer_id.to_string(), media_tag.to_string()));
        self.taps.remove(peer_id, media_tag);
        if let Some(v) = self
            .remote_video
            .lock()
            .expect("remote video")
            .remove(&(peer_id.to_string(), media_tag.to_string()))
        {
            v.task.abort();
        }
    }

    async fn audio_levels(&self) -> Option<AudioLevels> {
        let microphones: HashSet<String> = self
            .local
            .lock()
            .expect("local")
            .iter()
            .filter(|(_, t)| t.source == LocalSource::Microphone && t.enabled)
            .map(|(id, _)| id.clone())
            .collect();
        let remote: Vec<((String, String), String)> = self
            .remote_audio
            .lock()
            .expect("remote audio")
            .iter()
            .map(|(key, track)| (key.clone(), track.id()))
            .collect();
        let pcs: Vec<RtcPeerConnection> = {
            let mut pcs = self.pcs.lock().expect("pcs");
            pcs.retain(|(alive, pc)| {
                alive.strong_count() > 0 && pc.connection_state() != PeerConnectionState::Closed
            });
            pcs.iter().map(|(_, pc)| pc.clone()).collect()
        };
        let mut stats = Vec::new();
        // Nothing to hear and the microphone off: no need to collect every connection's stats.
        if !microphones.is_empty() || !remote.is_empty() {
            for pc in pcs {
                if let Ok(s) = pc.get_stats().await {
                    stats.extend(s);
                }
            }
        }
        let trace = std::env::var_os("DAILY_SFU_TRACE").is_some();
        if trace && (!microphones.is_empty() || !remote.is_empty()) {
            trace_microphone(&stats, &microphones);
        }
        if remote.is_empty() {
            *self.probe.lock().expect("probe") = None;
        } else {
            self.watch_playout(trace);
        }
        let rules = self.audio_rules.lock().expect("audio rules").clone();
        Some(levels_of(&stats, &microphones, &remote, &rules))
    }
}

/// One mediasoup transport's RTCPeerConnection.
pub struct WebRtcPc {
    pc: RtcPeerConnection,
    senders: Mutex<Vec<RtpTransceiver>>,
    /// The last description we set: this binding only exposes the *current* local
    /// description, which is empty or stale while an offer is pending.
    local: Mutex<Option<String>>,
    /// Keeps the connection in the engine's list ([`MediaEngine::audio_levels`]).
    _alive: Arc<()>,
}

fn rtc_sdp_type(kind: SdpType) -> RtcSdpType {
    match kind {
        SdpType::Offer => RtcSdpType::Offer,
        SdpType::Answer => RtcSdpType::Answer,
    }
}

impl WebRtcPc {
    fn transceiver(&self, mid: &str) -> Option<RtpTransceiver> {
        self.pc
            .transceivers()
            .into_iter()
            .find(|t| t.mid().as_deref() == Some(mid))
    }
}

impl PeerConnection for WebRtcPc {
    type Track = MediaStreamTrack;
    type RemoteTrack = MediaStreamTrack;

    fn add_send_transceiver(
        &self,
        track: &MediaStreamTrack,
        stream_id: &str,
        encodings: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize> {
        let send_encodings = encodings
            .unwrap_or_default()
            .iter()
            .map(|e| RtcEncoding {
                active: e.active.unwrap_or(true),
                max_bitrate: e.max_bitrate.map(u64::from),
                max_framerate: e.max_framerate,
                rid: e.rid.clone().unwrap_or_default(),
                scale_resolution_down_by: e.scale_resolution_down_by,
                scalability_mode: e.scalability_mode.clone(),
                ..Default::default()
            })
            .collect();
        let init = RtpTransceiverInit {
            direction: RtpTransceiverDirection::SendOnly,
            stream_ids: vec![stream_id.to_string()],
            send_encodings,
        };
        let transceiver = self
            .pc
            .add_transceiver(track.clone(), init)
            .map_err(engine_err)?;
        let mut senders = self.senders.lock().expect("senders");
        senders.push(transceiver);
        Ok(senders.len() - 1)
    }

    fn add_recv_transceiver(&self, kind: MediaKind) -> Result<()> {
        let media = match kind {
            MediaKind::Audio => libwebrtc::MediaType::Audio,
            MediaKind::Video => libwebrtc::MediaType::Video,
        };
        self.pc
            .add_transceiver_for_media(
                media,
                RtpTransceiverInit {
                    direction: RtpTransceiverDirection::RecvOnly,
                    stream_ids: vec![],
                    send_encodings: vec![],
                },
            )
            .map(|_| ())
            .map_err(engine_err)
    }

    async fn create_offer(&self) -> Result<String> {
        // The binding's default sets the legacy `offerToReceive*: false`, which would turn
        // recvonly transceivers (`add_recv_transceiver`) inactive; leave them as they are.
        let options = OfferOptions {
            offer_to_receive_audio: None,
            offer_to_receive_video: None,
            ..OfferOptions::default()
        };
        Ok(self
            .pc
            .create_offer(options)
            .await
            .map_err(engine_err)?
            .to_string())
    }

    async fn create_answer(&self) -> Result<String> {
        Ok(self
            .pc
            .create_answer(AnswerOptions::default())
            .await
            .map_err(engine_err)?
            .to_string())
    }

    async fn set_local_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let desc = SessionDescription::parse(&sdp, rtc_sdp_type(kind)).map_err(engine_err)?;
        self.pc
            .set_local_description(desc)
            .await
            .map_err(engine_err)?;
        *self.local.lock().expect("local") = Some(sdp);
        Ok(())
    }

    async fn set_remote_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let desc = SessionDescription::parse(&sdp, rtc_sdp_type(kind)).map_err(engine_err)?;
        self.pc
            .set_remote_description(desc)
            .await
            .map_err(engine_err)
    }

    fn local_description(&self) -> Option<String> {
        // The last one set, as the browser's `localDescription` (pending before current): while
        // a second sender's offer waits for its answer, the current description is the previous
        // negotiation's and lacks the new m-section.
        self.local
            .lock()
            .expect("local")
            .clone()
            .or_else(|| self.pc.current_local_description().map(|d| d.to_string()))
    }

    fn transceiver_mid(&self, index: usize) -> Option<String> {
        self.senders
            .lock()
            .expect("senders")
            .get(index)
            .and_then(RtpTransceiver::mid)
    }

    fn remote_track(&self, mid: &str) -> Option<MediaStreamTrack> {
        self.transceiver(mid).and_then(|t| t.receiver().track())
    }

    fn set_direction(&self, _: &str, _: Direction) -> Result<()> {
        // Not exposed by the bindings; the call pauses with pause-producer/close-consumer.
        Err(Error::Engine(
            "transceiver direction changes are not supported".into(),
        ))
    }

    fn remove_sender(&self, mid: &str) -> Result<()> {
        let t = self
            .transceiver(mid)
            .ok_or_else(|| Error::State(format!("no transceiver {mid}")))?;
        // `removeTrack` also detaches the track; nulling it first (`replaceTrack(null)`, as
        // Chrome111 does) makes this binding's `remove_track` dereference a null track.
        self.pc.remove_track(t.sender()).map_err(engine_err)
    }

    fn stop_transceiver(&self, mid: &str) -> Result<()> {
        match self.transceiver(mid) {
            Some(t) => t.stop().map_err(engine_err),
            None => Ok(()),
        }
    }

    fn failed(&self) -> bool {
        self.pc.connection_state() == libwebrtc::peer_connection::PeerConnectionState::Failed
    }

    fn close(&self) {
        self.pc.close();
    }

    async fn packet_counts(&self) -> Option<PacketCounts> {
        let stats = self.pc.get_stats().await.ok()?;
        Some(sum_packets(&stats))
    }
}

/// What the network quality needs from `getStats()`: what reached us and was lost on the way,
/// what we sent and what the far end says it lost.
fn sum_packets(stats: &[RtcStats]) -> PacketCounts {
    let mut c = PacketCounts::default();
    for s in stats {
        match s {
            RtcStats::InboundRtp(s) => {
                c.received += s.received.packets_received;
                c.lost += s.received.packets_lost;
            }
            RtcStats::OutboundRtp(s) => c.sent += s.sent.packets_sent,
            RtcStats::RemoteInboundRtp(s) => c.remote_lost += s.received.packets_lost,
            _ => {}
        }
    }
    c
}

/// A cumulative delay (seconds) per emitted sample, in milliseconds.
fn per_sample_ms(total: f64, count: u64) -> f64 {
    if count == 0 {
        0.0
    } else {
        total / count as f64 * 1000.0
    }
}

fn trace_microphone(stats: &[RtcStats], microphones: &HashSet<String>) {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if !CALLS.fetch_add(1, Ordering::Relaxed).is_multiple_of(20) {
        return;
    }
    for s in stats {
        match s {
            RtcStats::MediaSource(m) if m.source.kind == "audio" => eprintln!(
                "webrtc: media-source {} (ours {}): level {:.4}, energy {:.6}",
                m.source.track_identifier,
                microphones.contains(&m.source.track_identifier),
                m.audio.audio_level,
                m.audio.total_audio_energy
            ),
            RtcStats::OutboundRtp(o) if o.stream.kind == "audio" => eprintln!(
                "webrtc: outbound audio: {} bytes, {} packets",
                o.sent.bytes_sent, o.sent.packets_sent
            ),
            // What you hear: a garbled voice shows as concealed samples (made up for packets
            // that came late or not at all) and a jitter buffer far from its target.
            RtcStats::InboundRtp(i) if i.stream.kind == "audio" => eprintln!(
                "webrtc: inbound audio {} (mid {}): level {:.4}, {} packets, {} lost, jitter {:.3} s, \
                 concealed {}/{} samples in {} events, buffer {:.0}/{:.0} ms",
                i.inbound.track_identifier,
                i.inbound.mid,
                i.inbound.audio_level,
                i.received.packets_received,
                i.received.packets_lost,
                i.received.jitter,
                i.inbound.concealed_samples,
                i.inbound.total_samples_received,
                i.inbound.concealment_events,
                per_sample_ms(
                    i.inbound.jitter_buffer_delay,
                    i.inbound.jitter_buffer_emitted_count
                ),
                per_sample_ms(
                    i.inbound.jitter_buffer_target_delay,
                    i.inbound.jitter_buffer_emitted_count
                ),
            ),
            _ => {}
        }
    }
    eprintln!("webrtc: microphones {microphones:?}");
}

/// The microphone's level (its `media-source`, while one of `microphones` is on) and each
/// remote audio track's (`inbound-rtp` by track id); 0 for tracks the rules keep silent.
fn levels_of(
    stats: &[RtcStats],
    microphones: &HashSet<String>,
    remote: &[((String, String), String)],
    rules: &AudioRules,
) -> AudioLevels {
    let mut microphone = 0f64;
    let mut inbound: HashMap<&str, f64> = HashMap::new();
    for s in stats {
        match s {
            RtcStats::MediaSource(s)
                if s.source.kind == "audio" && microphones.contains(&s.source.track_identifier) =>
            {
                microphone = microphone.max(s.audio.audio_level);
            }
            RtcStats::InboundRtp(s) => {
                let level = inbound
                    .entry(s.inbound.track_identifier.as_str())
                    .or_default();
                *level = level.max(s.inbound.audio_level);
            }
            _ => {}
        }
    }
    AudioLevels {
        microphone: microphone as f32,
        remote: remote
            .iter()
            .map(|((peer, tag), track)| RemoteAudioLevel {
                peer_id: peer.clone(),
                media_tag: tag.clone(),
                level: if rules.audible(peer) {
                    inbound.get(track.as_str()).copied().unwrap_or_default() as f32
                } else {
                    0.0
                },
            })
            .collect(),
    }
}

/// `MediaKind` of a libwebrtc track.
pub fn track_kind(track: &MediaStreamTrack) -> MediaKind {
    match track {
        MediaStreamTrack::Audio(_) => MediaKind::Audio,
        MediaStreamTrack::Video(_) => MediaKind::Video,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn a_slow_capture_start_leaves_the_runtime_free() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (other_done, waiting_done) = rt.block_on(async {
            let (started, waiting_started) = std::sync::mpsc::channel();
            let waiting = tokio::spawn(async move {
                blocking(|| {
                    started.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                });
                std::time::Instant::now()
            });
            waiting_started.recv().unwrap();
            let other = tokio::spawn(async { std::time::Instant::now() });
            (other.await.unwrap(), waiting.await.unwrap())
        });
        assert!(other_done < waiting_done);
        let current = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(current.block_on(async { blocking(|| 7) }), 7);
        assert_eq!(blocking(|| 8), 8);
    }

    #[test]
    fn the_shared_screen_is_scaled_to_the_chosen_height() {
        assert_eq!(scaled_size(2880, 1864, 0), None);
        assert_eq!(scaled_size(1920, 1080, 1080), None);
        assert_eq!(scaled_size(2880, 1864, 1080), Some((1668, 1080)));
        assert_eq!(scaled_size(2880, 1864, 720), Some((1112, 720)));
    }
    use libwebrtc::stats::{
        InboundRtpStats, MediaSourceStats, OutboundRtpStats, RemoteInboundRtpStats,
    };

    /// Only meaningful where a microphone exists (a Mac): without one it checks nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_capability_probes_leave_the_microphones_listed() {
        let engine = WebRtcEngine::new(Handle::current());
        let before = engine.recording_devices().len();
        if before == 0 {
            eprintln!("skipped: this computer lists no microphone");
            return;
        }
        engine.capability_offers().await.unwrap();
        engine.capability_offers().await.unwrap();
        assert_eq!(engine.recording_devices().len(), before);
    }

    /// A smoke test, not a speech check: any non-silent capture passes. Needs a permitted
    /// microphone (a closed MacBook lid gives digital silence).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "records from this computer's microphone"]
    async fn the_microphone_is_heard_after_the_capability_probes() {
        let engine = WebRtcEngine::new(Handle::current());
        engine.capability_offers().await.unwrap();
        assert!(!engine.recording_devices().is_empty(), "no microphone");
        let sender = engine
            .factory
            .create_peer_connection(RtcConfiguration::default())
            .unwrap();
        let receiver = engine
            .factory
            .create_peer_connection(RtcConfiguration::default())
            .unwrap();
        for (from, to) in [(&sender, &receiver), (&receiver, &sender)] {
            let to = to.clone();
            let rt = Handle::current();
            from.on_ice_candidate(Some(Box::new(move |c| {
                let to = to.clone();
                rt.spawn(async move {
                    let _ = to.add_ice_candidate(c).await;
                });
            })));
        }
        let track = engine.open_source(LocalSource::Microphone).unwrap();
        sender.add_track(track, &["s"]).unwrap();
        let offer = sender.create_offer(OfferOptions::default()).await.unwrap();
        sender.set_local_description(offer.clone()).await.unwrap();
        receiver.set_remote_description(offer).await.unwrap();
        let answer = receiver
            .create_answer(libwebrtc::peer_connection::AnswerOptions::default())
            .await
            .unwrap();
        receiver
            .set_local_description(answer.clone())
            .await
            .unwrap();
        sender.set_remote_description(answer).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let energy: f64 = receiver
            .get_stats()
            .await
            .unwrap()
            .iter()
            .filter_map(|s| match s {
                RtcStats::InboundRtp(s) if s.stream.kind == "audio" => {
                    Some(s.inbound.total_audio_energy)
                }
                _ => None,
            })
            .sum();
        eprintln!("received audio energy {energy}");
        assert!(energy > 0.0, "the receiver heard only silence");
    }

    #[test]
    fn packet_counts_add_up_every_stream() {
        let mut inbound = InboundRtpStats::default();
        inbound.received.packets_received = 90;
        inbound.received.packets_lost = 10;
        let mut outbound = OutboundRtpStats::default();
        outbound.sent.packets_sent = 50;
        let mut remote = RemoteInboundRtpStats::default();
        remote.received.packets_lost = 5;
        let stats = vec![
            RtcStats::InboundRtp(inbound.clone()),
            RtcStats::InboundRtp(inbound),
            RtcStats::OutboundRtp(outbound),
            RtcStats::RemoteInboundRtp(remote),
        ];
        let c = sum_packets(&stats);
        assert_eq!(
            (c.received, c.lost, c.sent, c.remote_lost),
            (180, 20, 50, 5)
        );
    }

    #[test]
    fn audio_rules_silence_presenters_and_everyone_when_deafened() {
        let mut rules = AudioRules::default();
        assert!(rules.audible("p1"));
        rules.silenced.insert("p1".into());
        assert!(!rules.audible("p1") && rules.audible("p2"));
        rules.deafened = true;
        assert!(!rules.audible("p2"));
    }

    #[test]
    fn muted_groups_silence_every_peer_with_their_prefix() {
        let mut rules = AudioRules::default();
        rules.muted_groups.insert("agora:camera:".into());
        assert!(!rules.audible("agora:camera:42"));
        assert!(rules.audible("agora:screen:42") && rules.audible("daily-peer"));
    }

    #[test]
    fn levels_come_from_the_microphone_on_and_the_tracks_heard() {
        let inbound = |track: &str, level: f64| {
            let mut s = InboundRtpStats::default();
            s.inbound.track_identifier = track.into();
            s.inbound.audio_level = level;
            RtcStats::InboundRtp(s)
        };
        let source = |track: &str, level: f64| {
            let mut s = MediaSourceStats::default();
            s.source.track_identifier = track.into();
            s.source.kind = "audio".into();
            s.audio.audio_level = level;
            RtcStats::MediaSource(s)
        };
        let stats = vec![
            inbound("t1", 0.3),
            inbound("t2", 0.4),
            source("microphone-0", 0.5),
            source("microphone-1", 0.9),
        ];
        let remote = vec![
            (
                ("amy".to_string(), "cam-audio".to_string()),
                "t1".to_string(),
            ),
            (
                ("bo".to_string(), "cam-audio".to_string()),
                "t2".to_string(),
            ),
            (
                ("cy".to_string(), "cam-audio".to_string()),
                "t3".to_string(),
            ),
        ];
        let mut rules = AudioRules::default();
        rules.silenced.insert("bo".into());
        let microphones = HashSet::from(["microphone-0".to_string()]);
        let levels = levels_of(&stats, &microphones, &remote, &rules);
        assert_eq!(levels.microphone, 0.5);
        let heard: Vec<(&str, f32)> = levels
            .remote
            .iter()
            .map(|l| (l.peer_id.as_str(), l.level))
            .collect();
        assert_eq!(heard, [("amy", 0.3), ("bo", 0.0), ("cy", 0.0)]);
        // A microphone that is off reads silent.
        let off = levels_of(&stats, &HashSet::new(), &remote, &rules);
        assert_eq!(off.microphone, 0.0);
    }
}
