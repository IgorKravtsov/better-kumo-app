//! Alert sounds. Each plays the official app's file (fetched from kumospace.com as its web
//! client loads it, never shipped with Kumo), Kumo's own synthesized tone, or a file the user
//! picks; a missing or unreadable file plays the tone. The audio device is opened per sound
//! and closed after it. One sound at a time: a knock, a nudge or a Settings preview cuts in; others are skipped.

use std::f32::consts::TAU;
#[cfg(not(target_arch = "wasm32"))]
use std::num::NonZero;
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use serde::{Deserialize, Serialize};

const RATE: u32 = 44_100;
/// The official app plays its alerts at 20 % volume (`Howl({volume: .2})`).
pub const DEFAULT_VOLUME: f32 = 0.2;
/// A picked file plays this long at most: an alert, not a song.
#[cfg(not(target_arch = "wasm32"))]
const MAX_SECONDS: usize = 8;
/// A picked file larger than this is not read.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FILE_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    Message,
    Mention,
    Nudge,
    Knock,
    DoorOpen,
    DoorClose,
    Enter,
    RangeEnter,
    RangeLeave,
    Recording,
}

/// What plays for a sound (Settings → Sounds).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoundChoice {
    /// The official app's sound.
    #[default]
    Kumospace,
    /// Kumo's own tone.
    Kumo,
    /// A sound file on this computer (MP3, WAV, Ogg Vorbis or FLAC).
    File(PathBuf),
}

/// One of the official app's sound files: its name in the web app's assets, and where it was
/// on 2026-12-02 (`/assets/<name>-<hash>.mp3`; the hash changes with a redeploy, then the
/// web app's scripts are read again for the new one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Official {
    pub name: &'static str,
    pub url: &'static str,
}

const fn official(name: &'static str, url: &'static str) -> Official {
    Official { name, url }
}

impl Sound {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub const ALL: [Sound; 10] = [
        Sound::Message,
        Sound::Mention,
        Sound::Nudge,
        Sound::Knock,
        Sound::DoorOpen,
        Sound::DoorClose,
        Sound::Enter,
        Sound::RangeEnter,
        Sound::RangeLeave,
        Sound::Recording,
    ];

    /// Its key in settings.json.
    pub fn id(self) -> &'static str {
        match self {
            Sound::Message => "message",
            Sound::Mention => "mention",
            Sound::Nudge => "nudge",
            Sound::Knock => "knock",
            Sound::DoorOpen => "door_open",
            Sound::DoorClose => "door_close",
            Sound::Enter => "enter",
            Sound::RangeEnter => "range_enter",
            Sound::RangeLeave => "range_leave",
            Sound::Recording => "recording",
        }
    }

    /// The official app's file. It has none for mentions: they ring as messages.
    pub fn official(self) -> Official {
        match self {
            Sound::Message | Sound::Mention => official(
                "message",
                "https://www.kumospace.com/assets/message-8apPF64Q.mp3",
            ),
            Sound::Nudge => official(
                "nudge",
                "https://www.kumospace.com/assets/nudge-D7gQYSxp.mp3",
            ),
            Sound::Knock => official(
                "door-knock",
                "https://www.kumospace.com/assets/door-knock-CZrdByFf.mp3",
            ),
            Sound::DoorOpen => official(
                "door-open",
                "https://www.kumospace.com/assets/door-open-CxOL92tG.mp3",
            ),
            Sound::DoorClose => official(
                "door-close",
                "https://www.kumospace.com/assets/door-close-DkP7ZQDm.mp3",
            ),
            Sound::Enter => official(
                "enter",
                "https://www.kumospace.com/assets/enter-BtGrNtKu.mp3",
            ),
            Sound::RangeEnter => official(
                "enter-audio-range",
                "https://assets.kumospace.com/audio/enter-audio-range.mp3",
            ),
            Sound::RangeLeave => official(
                "leave-audio-range",
                "https://assets.kumospace.com/audio/leave-audio-range.mp3",
            ),
            Sound::Recording => official(
                "recording",
                "https://www.kumospace.com/assets/recording-D6TZbgZd.mp3",
            ),
        }
    }
}

/// Where an official sound is kept once fetched.
#[cfg(not(target_arch = "wasm32"))]
pub fn cached(dir: &Path, o: Official) -> PathBuf {
    dir.join(format!("{}.mp3", o.name))
}

/// The web app's scripts are read for missing sounds at most once in this long.
#[cfg(not(target_arch = "wasm32"))]
const LOOK_AGAIN: Duration = Duration::from_secs(24 * 3600);

/// Fetches the official sounds not kept yet: from where they were last known, else from where
/// the web app's scripts say they are now. Sounds that cannot be fetched play Kumo's tone.
#[cfg(not(target_arch = "wasm32"))]
pub async fn fetch_official(http: reqwest::Client, dir: PathBuf) {
    let mut wanted: Vec<Official> = Sound::ALL.iter().map(|s| s.official()).collect();
    wanted.dedup_by_key(|o| o.name);
    wanted.retain(|o| !cached(&dir, *o).is_file());
    if wanted.is_empty() || tokio::fs::create_dir_all(&dir).await.is_err() {
        return;
    }
    let mut missed = Vec::new();
    for o in &wanted {
        if !download(&http, o.url, &cached(&dir, *o)).await {
            missed.push(*o);
        }
    }
    // Only hashed `/assets/` files can be found in the scripts.
    missed.retain(|o| o.url.contains("/assets/"));
    let looked = dir.join("looked-for-sounds");
    let recent = std::fs::metadata(&looked)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|e| e < LOOK_AGAIN));
    if missed.is_empty() || recent {
        return;
    }
    let _ = tokio::fs::write(&looked, b"").await;
    let names: Vec<&str> = missed.iter().map(|o| o.name).collect();
    let found = kumo_core::web_app::find_assets(&http, &names, "mp3").await;
    for o in missed {
        if let Some(url) = found.get(o.name) {
            download(&http, url.as_str(), &cached(&dir, o)).await;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn download(http: &reqwest::Client, url: &str, to: &Path) -> bool {
    let Ok(res) = http.get(url).send().await else {
        return false;
    };
    if !res.status().is_success() || !kumo_core::web_app::on_kumospace(res.url()) {
        return false;
    }
    let Ok(Some(bytes)) = kumo_core::http::body_up_to(res, 2 << 20).await else {
        return false;
    };
    // Only something that decodes is kept: an error page saved as a sound would stay forever.
    let check = bytes.clone();
    if !crate::os::blocking(move || decode(check).is_some())
        .await
        .unwrap_or(false)
    {
        return false;
    }
    let tmp = to.with_extension("part");
    tokio::fs::write(&tmp, &bytes).await.is_ok() && tokio::fs::rename(&tmp, to).await.is_ok()
}

/// Mono-or-more samples, their channel count and rate; at most [`MAX_SECONDS`].
#[cfg(not(target_arch = "wasm32"))]
struct Decoded {
    samples: Vec<f32>,
    channels: u16,
    rate: u32,
}

#[cfg(not(target_arch = "wasm32"))]
fn decode(bytes: Vec<u8>) -> Option<Decoded> {
    use rodio::Source;
    let decoder = rodio::Decoder::new(std::io::Cursor::new(bytes)).ok()?;
    let channels = decoder.channels().get();
    let rate = decoder.sample_rate().get();
    let max = MAX_SECONDS * rate as usize * channels as usize;
    let samples: Vec<f32> = decoder.take(max).collect();
    (!samples.is_empty()).then_some(Decoded {
        samples,
        channels,
        rate,
    })
}

/// What a sound plays as, read and decoded: the chosen file, else Kumo's tone.
#[cfg(not(target_arch = "wasm32"))]
fn prepared(sound: Sound, choice: &SoundChoice, dir: &Path, volume: f32) -> Decoded {
    let path = match choice {
        SoundChoice::Kumospace => Some(cached(dir, sound.official())),
        SoundChoice::File(p) => Some(p.clone()),
        SoundChoice::Kumo => None,
    };
    let file = path
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_FILE_BYTES))
        .and_then(|p| std::fs::read(p).ok())
        .and_then(decode);
    match file {
        Some(mut d) => {
            d.samples.iter_mut().for_each(|s| *s *= volume);
            d
        }
        None => {
            let gain = volume / DEFAULT_VOLUME;
            Decoded {
                samples: samples(sound).into_iter().map(|s| s * gain).collect(),
                channels: 1,
                rate: RATE,
            }
        }
    }
}

/// cpal's `DeviceId`, stable across restarts, and the last name seen, shown while the device is
/// not connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
}

/// None: the system default, resolved per sound so headphones put on are followed.
#[cfg(not(target_arch = "wasm32"))]
static OUTPUT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
#[cfg(not(target_arch = "wasm32"))]
static OUTPUT_CHANGES: AtomicU64 = AtomicU64::new(0);

#[cfg(not(target_arch = "wasm32"))]
pub fn set_output(device: Option<&OutputDevice>) {
    if let Ok(mut o) = OUTPUT.lock() {
        *o = device.map(|d| d.id.clone());
    }
    OUTPUT_CHANGES.fetch_add(1, Ordering::SeqCst);
}

#[cfg(target_arch = "wasm32")]
pub fn set_output(_: Option<&OutputDevice>) {}

/// Bumped by [`set_output`]: a sink kept open (ambience) reopens when it changed.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn output_changes() -> u64 {
    OUTPUT_CHANGES.load(Ordering::SeqCst)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn output_devices() -> Vec<OutputDevice> {
    use rodio::cpal::traits::HostTrait;
    let Ok(devices) = rodio::cpal::default_host().output_devices() else {
        return Vec::new();
    };
    let mut found: Vec<OutputDevice> = devices
        .filter_map(|d| {
            let description = rodio::DeviceTrait::description(&d).ok()?;
            (description.driver() != Some("null")).then_some(())?;
            Some(OutputDevice {
                id: rodio::DeviceTrait::id(&d).ok()?.to_string(),
                name: description.name().to_string(),
            })
        })
        .collect();
    number_alike(&mut found);
    found
}

/// Two of the same model would look alike: "Name", "Name (2)", "Name (3)".
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn number_alike(devices: &mut [OutputDevice]) {
    let names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
    for (i, d) in devices.iter_mut().enumerate() {
        let before = names[..i].iter().filter(|n| **n == names[i]).count();
        if before > 0 {
            d.name = format!("{} ({})", names[i], before + 1);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn device_name(device: &rodio::cpal::Device) -> Option<String> {
    use rodio::DeviceTrait;
    device.description().ok().map(|d| d.name().to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_output() -> Option<rodio::MixerDeviceSink> {
    use rodio::DeviceTrait;
    use rodio::cpal::traits::HostTrait;
    let host = rodio::cpal::default_host();
    let chosen = OUTPUT
        .lock()
        .ok()
        .and_then(|o| o.clone())
        .and_then(|id| id.parse::<rodio::cpal::DeviceId>().ok())
        .and_then(|id| host.device_by_id(&id));
    chosen
        .and_then(open_on)
        .or_else(|| host.default_output_device().and_then(open_on))
        .or_else(|| {
            // Not rodio's filter: cpal gives macOS devices no driver, so it matched none.
            host.output_devices()
                .ok()?
                .filter(|d| d.description().is_ok_and(|d| d.driver() != Some("null")))
                .find_map(open_on)
        })
}

/// A fixed buffer is asked for on ALSA only: rodio's 50 ms is beyond some devices' range
/// (AirPods: 960 frames), and on CoreAudio it would resize the device for the call too.
#[cfg(not(target_arch = "wasm32"))]
fn open_on(device: rodio::cpal::Device) -> Option<rodio::MixerDeviceSink> {
    use rodio::DeviceTrait;
    use rodio::cpal::{BufferSize, SupportedBufferSize};
    let opened = device
        .default_output_config()
        .map_err(rodio::DeviceSinkError::DefaultSinkConfigError)
        .and_then(|config| {
            let buffer = match config.buffer_size() {
                SupportedBufferSize::Range { min, max }
                    if cfg!(target_os = "linux") && 0 < *min && min <= max =>
                {
                    BufferSize::Fixed((config.sample_rate() / 20).clamp(*min, *max))
                }
                _ => BufferSize::Default,
            };
            rodio::DeviceSinkBuilder::default()
                .with_device(device.clone())
                .with_supported_config(&config)
                .with_buffer_size(buffer)
                .open_sink_or_fallback()
        });
    match opened {
        Ok(mut sink) => {
            sink.log_on_drop(false);
            Some(sink)
        }
        Err(e) => {
            let name = device_name(&device).unwrap_or_default();
            eprintln!("kumo: sound: cannot play on {name:?}: {e:?}");
            None
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
static PLAYING: AtomicBool = AtomicBool::new(false);
/// The newest sound let play; an older one still playing stops.
#[cfg(not(target_arch = "wasm32"))]
static TURN: AtomicU64 = AtomicU64::new(0);

/// A sound's right to play. Dropped (also by a panic), it frees the speaker unless a newer
/// sound took it.
#[cfg(not(target_arch = "wasm32"))]
struct Turn(u64);

#[cfg(not(target_arch = "wasm32"))]
impl Turn {
    /// A turn when nothing plays; a knock or nudge (`urgent`) gets one anyway.
    fn take(urgent: bool) -> Option<Turn> {
        if PLAYING.swap(true, Ordering::SeqCst) && !urgent {
            return None;
        }
        Some(Turn(TURN.fetch_add(1, Ordering::SeqCst) + 1))
    }

    fn current(&self) -> bool {
        TURN.load(Ordering::SeqCst) == self.0
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Turn {
    fn drop(&mut self) {
        if self.current() {
            PLAYING.store(false, Ordering::SeqCst);
        }
    }
}

/// Plays a sound in the background on [`open_output`]'s device. `volume` is 0–1; the official app's
/// is [`DEFAULT_VOLUME`]. `dir` keeps the official sounds.
#[cfg(not(target_arch = "wasm32"))]
pub fn play(sound: Sound, choice: &SoundChoice, volume: f32, dir: &Path, urgent: bool) {
    if volume <= 0.0 {
        return;
    }
    let Some(turn) = Turn::take(urgent || matches!(sound, Sound::Knock | Sound::Nudge)) else {
        return;
    };
    let (choice, dir) = (choice.clone(), dir.to_path_buf());
    let _ = std::thread::Builder::new()
        .name("kumo-sound".into())
        .spawn(move || {
            let d = prepared(sound, &choice, &dir, volume);
            let frames = d.samples.len() / usize::from(d.channels.max(1));
            let length = Duration::from_secs_f32(frames as f32 / d.rate.max(1) as f32);
            if let (Some(channels), Some(rate)) = (NonZero::new(d.channels), NonZero::new(d.rate))
                && turn.current()
                && let Some(sink) = open_output()
            {
                sink.mixer()
                    .add(rodio::buffer::SamplesBuffer::new(channels, rate, d.samples));
                // Let the device drain before it is closed, unless a newer sound took over.
                let end = std::time::Instant::now() + length + Duration::from_millis(150);
                while turn.current() && std::time::Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            drop(turn);
        });
}

/// Plays a sound in the browser: the official file straight from Kumospace (an `<audio>` needs
/// no CORS), Kumo's tone through Web Audio. Picked files are a desktop feature.
#[cfg(target_arch = "wasm32")]
pub fn play(sound: Sound, choice: &SoundChoice, volume: f32, _dir: &Path, _urgent: bool) {
    if volume <= 0.0 {
        return;
    }
    if matches!(choice, SoundChoice::Kumospace) {
        crate::web::play_url(sound.official().url, volume, move || tone(sound, volume));
    } else {
        tone(sound, volume);
    }
}

#[cfg(target_arch = "wasm32")]
fn tone(sound: Sound, volume: f32) {
    let gain = volume / DEFAULT_VOLUME;
    let tone: Vec<f32> = samples(sound).into_iter().map(|s| s * gain).collect();
    crate::web::play(&tone, RATE as f32);
}

/// What the server's `playSound {notificationType, url?, id?, overrideMute?}` plays, as the web
/// client decides it (`WebSocketProvider`, `EF`/`aF`, 2026-12-02): its own sounds for a nudge,
/// a knock and a Door, else the sound at the link (a furniture sound effect, an emoji's).
#[derive(Debug, Clone, PartialEq)]
pub enum ServerSound {
    Alert(Sound),
    Effect {
        url: String,
        /// Not started again while one with this id plays.
        id: Option<String>,
        /// Plays even while your sound is off.
        override_mute: bool,
    },
    Nothing,
}

pub fn server_sound(data: &serde_json::Value) -> ServerSound {
    match data["notificationType"].as_str() {
        Some("nudge") => ServerSound::Alert(Sound::Nudge),
        Some("doorKnock") => ServerSound::Alert(Sound::Knock),
        Some("doorOpen") => ServerSound::Alert(Sound::DoorOpen),
        Some("doorClose") => ServerSound::Alert(Sound::DoorClose),
        _ => match data["url"]
            .as_str()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        {
            Some(url) => ServerSound::Effect {
                url: url.to_string(),
                id: data["id"].as_str().map(String::from),
                override_mute: data["overrideMute"].as_bool().unwrap_or(false),
            },
            None => ServerSound::Nothing,
        },
    }
}

/// A furniture sound plays this long at most.
#[cfg(not(target_arch = "wasm32"))]
const MAX_EFFECT: Duration = Duration::from_secs(20);

/// Furniture whose sound plays now, by id.
#[cfg(not(target_arch = "wasm32"))]
static EFFECTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Plays a sound effect (a cat, a gong, a drink poured) from a kept file, mixed with whatever
/// else plays: unlike alerts they do not take turns. With an `id`, it does not start again
/// while that one still plays, as the web client keeps one per furniture.
#[cfg(not(target_arch = "wasm32"))]
pub fn play_effect(file: &Path, volume: f32, id: Option<String>) {
    if volume <= 0.0 {
        return;
    }
    if let Some(id) = &id {
        let Ok(mut playing) = EFFECTS.lock() else {
            return;
        };
        if playing.contains(id) {
            return;
        }
        playing.push(id.clone());
    }
    let file = file.to_path_buf();
    let release = move || {
        if let (Some(id), Ok(mut playing)) = (&id, EFFECTS.lock()) {
            playing.retain(|p| p != id);
        }
    };
    let spawned = std::thread::Builder::new()
        .name("kumo-effect".into())
        .spawn({
            let release = release.clone();
            move || {
                let played = || -> Option<()> {
                    use rodio::Source;
                    let decoder =
                        rodio::Decoder::try_from(std::fs::File::open(&file).ok()?).ok()?;
                    let sink = open_output()?;
                    let player = rodio::Player::connect_new(sink.mixer());
                    player.set_volume(volume);
                    player.append(decoder.take_duration(MAX_EFFECT));
                    player.sleep_until_end();
                    // Let the device drain before it is closed.
                    std::thread::sleep(Duration::from_millis(150));
                    Some(())
                };
                let _ = played();
                release();
            }
        });
    if spawned.is_err() {
        release();
    }
}

/// The browser plays a sound effect straight from its link.
#[cfg(target_arch = "wasm32")]
pub fn play_effect(url: &str, volume: f32, _id: Option<String>) {
    if volume > 0.0 {
        crate::web::play_url(url, volume, || {});
    }
}

/// A note: start (s), frequency (Hz), length (s), decay rate (1/s), loudness.
type Note = (f32, f32, f32, f32, f32);

fn notes(sound: Sound) -> &'static [Note] {
    match sound {
        Sound::Message => &[(0.0, 880.0, 0.35, 9.0, 0.8), (0.09, 1318.5, 0.45, 8.0, 0.7)],
        Sound::Mention => &[
            (0.0, 1046.5, 0.3, 10.0, 0.7),
            (0.08, 1318.5, 0.3, 10.0, 0.7),
            (0.16, 1568.0, 0.5, 7.0, 0.8),
        ],
        Sound::Nudge => &[(0.0, 196.0, 0.16, 6.0, 1.0), (0.2, 196.0, 0.16, 6.0, 1.0)],
        Sound::Knock => &[
            (0.0, 150.0, 0.12, 38.0, 1.0),
            (0.17, 150.0, 0.12, 38.0, 1.0),
        ],
        Sound::Enter => &[(0.0, 659.3, 0.3, 9.0, 0.6), (0.1, 987.8, 0.45, 7.0, 0.7)],
        Sound::DoorOpen => &[(0.0, 392.0, 0.25, 10.0, 0.7), (0.1, 523.3, 0.35, 9.0, 0.7)],
        Sound::DoorClose => &[(0.0, 523.3, 0.25, 10.0, 0.7), (0.1, 392.0, 0.35, 9.0, 0.7)],
        Sound::RangeEnter => &[(0.0, 587.3, 0.2, 12.0, 0.5), (0.07, 784.0, 0.3, 10.0, 0.5)],
        Sound::RangeLeave => &[(0.0, 784.0, 0.2, 12.0, 0.5), (0.07, 587.3, 0.3, 10.0, 0.5)],
        Sound::Recording => &[
            (0.0, 880.0, 0.12, 14.0, 0.7),
            (0.18, 880.0, 0.12, 14.0, 0.7),
            (0.36, 880.0, 0.2, 12.0, 0.7),
        ],
    }
}

/// Kumo's own tone for the sound, as mono samples at [`RATE`], peaking at [`DEFAULT_VOLUME`].
pub fn samples(sound: Sound) -> Vec<f32> {
    let notes = notes(sound);
    let end = notes.iter().map(|n| n.0 + n.2).fold(0.0, f32::max);
    let mut out = vec![0.0f32; (end * RATE as f32).ceil() as usize];
    for &(start, freq, length, decay, loudness) in notes {
        let first = (start * RATE as f32) as usize;
        let count = (length * RATE as f32) as usize;
        for i in 0..count {
            let t = i as f32 / RATE as f32;
            // A 4 ms attack and a 20 ms release: no clicks at either end.
            let attack = (t / 0.004).min(1.0);
            let release = ((length - t) / 0.02).clamp(0.0, 1.0);
            let envelope = attack * release * (-decay * t).exp() * loudness;
            let tone = match sound {
                Sound::Nudge => {
                    let wobble = 1.0 + 0.03 * (TAU * 28.0 * t).sin();
                    let x = (TAU * freq * wobble * t).sin();
                    (x * 3.0).tanh() * 0.5
                }
                Sound::Knock => {
                    let f = freq * (1.0 + 1.5 * (-60.0 * t).exp());
                    (TAU * f * t).sin() + 0.3 * (TAU * 2.0 * f * t).sin()
                }
                _ => {
                    (TAU * freq * t).sin()
                        + 0.25 * (TAU * 2.0 * freq * t).sin()
                        + 0.08 * (TAU * 3.0 * freq * t).sin()
                }
            };
            if let Some(s) = out.get_mut(first + i) {
                *s += tone * envelope;
            }
        }
    }
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 0.0 {
        let gain = DEFAULT_VOLUME / peak;
        out.iter_mut().for_each(|s| *s *= gain);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_of_one_model_are_numbered() {
        let mut d: Vec<OutputDevice> = ["A", "B", "A", "A"]
            .iter()
            .enumerate()
            .map(|(i, n)| OutputDevice {
                id: i.to_string(),
                name: n.to_string(),
            })
            .collect();
        super::number_alike(&mut d);
        let names: Vec<&str> = d.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "A (2)", "A (3)"]);
    }

    #[test]
    fn tones_are_short_quiet_and_end_in_silence() {
        for sound in Sound::ALL {
            let s = samples(sound);
            let secs = s.len() as f32 / RATE as f32;
            assert!((0.2..0.8).contains(&secs), "{sound:?}: {secs} s");
            let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(
                (peak - DEFAULT_VOLUME).abs() < 1e-4,
                "{sound:?}: peak {peak}"
            );
            assert!(
                s.first().unwrap().abs() < 1e-3,
                "{sound:?} starts with a click"
            );
            assert!(
                s.last().unwrap().abs() < 1e-3,
                "{sound:?} ends with a click"
            );
        }
    }

    #[test]
    fn every_sound_has_an_official_file_and_its_own_key() {
        let ids: std::collections::HashSet<_> = Sound::ALL.iter().map(|s| s.id()).collect();
        assert_eq!(ids.len(), Sound::ALL.len());
        for s in Sound::ALL {
            let o = s.official();
            assert!(
                o.url.starts_with("https://") && o.url.ends_with(".mp3"),
                "{s:?}"
            );
            assert!(o.url.contains(o.name), "{s:?}");
        }
        assert_eq!(Sound::Mention.official(), Sound::Message.official());
    }

    #[test]
    fn server_sounds_play_as_the_web_client_plays_them() {
        use serde_json::json;
        assert_eq!(
            server_sound(&json!({"notificationType": "doorKnock", "url": "https://x/k.mp3"})),
            ServerSound::Alert(Sound::Knock),
            "Kumo's own knock, not the link"
        );
        assert_eq!(
            server_sound(&json!({"notificationType": "doorClose"})),
            ServerSound::Alert(Sound::DoorClose)
        );
        assert_eq!(
            server_sound(&json!({"notificationType": "other",
                "url": "https://assets.kumospace.com/audio/cat.mp3", "id": "f1"})),
            ServerSound::Effect {
                url: "https://assets.kumospace.com/audio/cat.mp3".into(),
                id: Some("f1".into()),
                override_mute: false,
            }
        );
        assert_eq!(
            server_sound(&json!({"url": "https://a/gong.mp3", "overrideMute": true})),
            ServerSound::Effect {
                url: "https://a/gong.mp3".into(),
                id: None,
                override_mute: true,
            }
        );
        assert_eq!(
            server_sound(&json!({"notificationType": "emoji", "url": " "})),
            ServerSound::Nothing
        );
    }

    #[test]
    fn choices_read_and_write_as_plain_json() {
        let all = [
            SoundChoice::Kumospace,
            SoundChoice::Kumo,
            SoundChoice::File("/tmp/ding.wav".into()),
        ];
        let json = serde_json::to_string(&all).unwrap();
        assert_eq!(json, r#"["kumospace","kumo",{"file":"/tmp/ding.wav"}]"#);
        let back: Vec<SoundChoice> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, all);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_knock_cuts_in_and_a_panic_frees_the_speaker() {
        let first = Turn::take(false).unwrap();
        assert!(Turn::take(false).is_none(), "one sound at a time");
        let knock = Turn::take(true).unwrap();
        assert!(!first.current() && knock.current());
        drop(first);
        assert!(Turn::take(false).is_none(), "the knock still plays");
        drop(knock);
        let _ = std::thread::spawn(|| {
            let _turn = Turn::take(false).unwrap();
            panic!("a decoder panicked");
        })
        .join();
        assert!(Turn::take(false).is_some());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wav(seconds: f32) -> Vec<u8> {
        let rate = 8_000u32;
        let n = (seconds * rate as f32) as usize;
        let mut out = Vec::new();
        let data_len = (n * 2) as u32;
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..n {
            let v = ((i as f32 * 0.3).sin() * 16_000.0) as i16;
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn files_play_at_the_chosen_volume_and_fall_back_to_the_tone() {
        let dir = std::env::temp_dir().join(format!("kumo-sound-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The official message sound, as fetched.
        std::fs::write(cached(&dir, Sound::Message.official()), wav(0.5)).unwrap();
        let loud = prepared(Sound::Message, &SoundChoice::Kumospace, &dir, 1.0);
        let quiet = prepared(Sound::Message, &SoundChoice::Kumospace, &dir, 0.2);
        assert_eq!((loud.rate, loud.channels), (8_000, 1));
        let peak = |d: &Decoded| d.samples.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak(&quiet) / peak(&loud) - 0.2).abs() < 1e-3);

        // Not fetched yet (nudge), unreadable, or Kumo chosen: the tone.
        for choice in [
            SoundChoice::Kumospace,
            SoundChoice::File(dir.join("missing.wav")),
            SoundChoice::Kumo,
        ] {
            let d = prepared(Sound::Nudge, &choice, &dir, DEFAULT_VOLUME);
            assert_eq!(d.samples, samples(Sound::Nudge), "{choice:?}");
        }
        std::fs::write(dir.join("junk.mp3"), b"<html>not found</html>").unwrap();
        let d = prepared(
            Sound::Nudge,
            &SoundChoice::File(dir.join("junk.mp3")),
            &dir,
            0.2,
        );
        assert_eq!(d.rate, RATE, "junk is not played");

        // A long file is cut to an alert's length.
        std::fs::write(dir.join("song.wav"), wav(20.0)).unwrap();
        let d = prepared(
            Sound::Enter,
            &SoundChoice::File(dir.join("song.wav")),
            &dir,
            0.2,
        );
        assert_eq!(d.samples.len(), MAX_SECONDS * 8_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
