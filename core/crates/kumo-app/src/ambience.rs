//! Music furniture heard while you are near it (`staticMusic`: a campfire, a stereo, a piano),
//! as the web client plays it: looped, at the item's volume while you are in range and your
//! sound is on, silent otherwise (see [`kumo_core::space::furniture::music`]). Where the web
//! client cuts in and out at the edge of the range, Kumo fades over [`FADE`] so a step across
//! it does not click.

use std::path::PathBuf;
use std::time::Duration;

use kumo_core::space::FloorMap;
use kumo_core::space::furniture::{hears, music};

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const FADE: Duration = Duration::from_millis(800);

/// One looping sound: the furniture it comes from, the file (a kept download on the desktop,
/// the link in the browser) and its volume.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub id: String,
    pub url: String,
    pub file: PathBuf,
    pub volume: f32,
    pub random_start: bool,
}

/// The music `me` should hear now, by furniture id: the web client's rule, its volumes scaled
/// by `gain` (Kumo's sound volume over the web client's 20 %). `file` is left empty.
pub fn wanted(map: &FloorMap, gain: f32) -> Vec<Voice> {
    let Some(me) = map.me() else {
        return Vec::new();
    };
    if gain <= 0.0 {
        return Vec::new();
    }
    map.furniture
        .iter()
        .filter_map(|f| {
            let m = music(f)?;
            hears(f, m.range, me).then(|| Voice {
                id: f.id.clone(),
                url: m.url,
                file: PathBuf::new(),
                volume: (m.volume * gain).min(1.0),
                random_start: m.random_start,
            })
        })
        .collect()
}

/// One fade step: towards 1 while wanted, towards 0 when not, by `dt` over [`FADE`].
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn faded(level: f32, wanted: bool, dt: Duration) -> f32 {
    let step = dt.as_secs_f32() / FADE.as_secs_f32();
    if wanted {
        (level + step).min(1.0)
    } else {
        (level - step).max(0.0)
    }
}

/// A random fraction in [0, 1), for where a `randomizeStart` loop starts.
fn random_fraction() -> f32 {
    (uuid::Uuid::new_v4().as_u128() >> 104) as f32 / (1u32 << 24) as f32
}

#[cfg(not(target_arch = "wasm32"))]
mod engine {
    use std::collections::HashMap;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use rodio::Source;

    use super::{Voice, faded, random_fraction};

    /// How often levels move while something fades.
    const STEP: Duration = Duration::from_millis(40);

    static TX: OnceLock<Mutex<mpsc::Sender<Vec<Voice>>>> = OnceLock::new();

    /// Plays exactly these voices from now on, fading the others out. The audio device is
    /// open only while something plays.
    pub fn set(voices: Vec<Voice>) {
        if voices.is_empty() && TX.get().is_none() {
            return;
        }
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            let _ = std::thread::Builder::new()
                .name("kumo-ambience".into())
                .spawn(move || run(rx));
            Mutex::new(tx)
        });
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(voices);
        }
    }

    struct Playing {
        file: std::path::PathBuf,
        player: rodio::Player,
        volume: f32,
        level: f32,
        wanted: bool,
    }

    fn run(rx: mpsc::Receiver<Vec<Voice>>) {
        let mut sink: Option<rodio::MixerDeviceSink> = None;
        let mut output = crate::sound::output_changes();
        let mut playing: HashMap<String, Playing> = HashMap::new();
        let mut last = Instant::now();
        loop {
            let idle = playing.is_empty();
            let got = if idle {
                match rx.recv() {
                    Ok(v) => Some(v),
                    Err(_) => return,
                }
            } else {
                match rx.recv_timeout(STEP) {
                    Ok(v) => Some(v),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if idle {
                last = Instant::now();
            }
            if let Some(mut voices) = got {
                while let Ok(newer) = rx.try_recv() {
                    voices = newer;
                }
                if output != crate::sound::output_changes() {
                    output = crate::sound::output_changes();
                    playing.clear();
                    sink = None;
                }
                for p in playing.values_mut() {
                    p.wanted = false;
                }
                for v in voices {
                    if let Some(p) = playing.get_mut(&v.id).filter(|p| p.file == v.file) {
                        p.wanted = true;
                        p.volume = v.volume;
                        continue;
                    }
                    if sink.is_none() {
                        sink = crate::sound::open_output();
                    }
                    let Some(player) = sink.as_ref().and_then(|s| start(s, &v)) else {
                        continue;
                    };
                    playing.insert(
                        v.id,
                        Playing {
                            file: v.file,
                            player,
                            volume: v.volume,
                            level: 0.0,
                            wanted: true,
                        },
                    );
                }
            }
            let now = Instant::now();
            let dt = now - last;
            last = now;
            playing.retain(|_, p| {
                p.level = faded(p.level, p.wanted, dt);
                p.player.set_volume(p.level * p.volume);
                p.wanted || p.level > 0.0
            });
            if playing.is_empty() {
                sink = None;
            }
        }
    }

    /// A silent player looping the file, started at a random point when asked.
    fn start(sink: &rodio::MixerDeviceSink, v: &Voice) -> Option<rodio::Player> {
        let open = || std::fs::File::open(&v.file).ok();
        let file = open()?;
        let len = file.metadata().ok()?.len();
        let mut looped = rodio::decoder::DecoderBuilder::new()
            .with_data(std::io::BufReader::new(file))
            .with_byte_len(len)
            .with_seekable(true)
            .build_looped()
            .ok()?;
        if v.random_start
            && let Some(total) = open()
                .and_then(|f| rodio::Decoder::try_from(f).ok())
                .and_then(|d| d.total_duration())
        {
            let _ = looped.try_seek(total.mul_f32(random_fraction()));
        }
        let player = rodio::Player::connect_new(sink.mixer());
        player.set_volume(0.0);
        player.append(looped);
        Some(player)
    }
}

/// The browser plays each loop from its link in an `<audio>` element (no fade: its volume
/// is set as the web client sets it).
#[cfg(target_arch = "wasm32")]
mod engine {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::{Voice, random_fraction};

    thread_local! {
        static PLAYING: RefCell<HashMap<String, (String, web_sys::HtmlAudioElement)>> =
            RefCell::new(HashMap::new());
    }

    pub fn set(voices: Vec<Voice>) {
        PLAYING.with(|p| {
            let mut playing = p.borrow_mut();
            playing.retain(|id, (url, audio)| {
                let keep = voices.iter().any(|v| &v.id == id && &v.url == url);
                if !keep {
                    let _ = audio.pause();
                }
                keep
            });
            for v in voices {
                if let Some((_, audio)) = playing.get(&v.id) {
                    audio.set_volume(f64::from(v.volume.clamp(0.0, 1.0)));
                    continue;
                }
                let Ok(audio) = web_sys::HtmlAudioElement::new_with_src(&v.url) else {
                    continue;
                };
                audio.set_loop(true);
                audio.set_volume(f64::from(v.volume.clamp(0.0, 1.0)));
                if v.random_start {
                    let start = random_fraction();
                    let a = audio.clone();
                    let seek = wasm_bindgen::closure::Closure::once_into_js(move || {
                        let d = a.duration();
                        if d.is_finite() {
                            a.set_current_time(d * f64::from(start));
                        }
                    });
                    let _ = audio.add_event_listener_with_callback(
                        "loadedmetadata",
                        wasm_bindgen::JsCast::unchecked_ref(&seek),
                    );
                }
                let _ = audio.play();
                playing.insert(v.id, (v.url, audio));
            }
        });
    }
}

pub use engine::set;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn floor(me: (f64, f64, Option<&str>)) -> FloorMap {
        let mut map = FloorMap::default();
        let entity: kumo_core::ws::Entity = serde_json::from_value(json!({
            "id": "me", "type": "user", "self": true, "x": me.0, "y": me.1, "zoneId": me.2,
            "roomName": "f1"
        }))
        .unwrap();
        map.apply_entities(&[entity]);
        map.furniture = std::sync::Arc::new(vec![
            kumo_core::space::Furniture {
                id: "fire".into(),
                behavior: "staticMusic".into(),
                x: 1000.0,
                y: 1000.0,
                width: 100.0,
                height: 100.0,
                data: json!({"url": "https://assets.kumospace.com/audio/fire.mp3",
                             "audioRange": "nearby", "randomizeStart": true}),
                ..Default::default()
            },
            kumo_core::space::Furniture {
                id: "cat".into(),
                behavior: "soundEffect".into(),
                x: 1000.0,
                y: 1000.0,
                data: json!({"url": "https://assets.kumospace.com/audio/cat.mp3",
                             "audioRange": "nearby"}),
                ..Default::default()
            },
        ]);
        map
    }

    #[test]
    fn near_the_fire_it_plays_and_far_away_it_does_not() {
        let near = wanted(&floor((1300.0, 1000.0, None)), 1.0);
        assert_eq!(near.len(), 1, "sound effects do not loop");
        assert_eq!(near[0].id, "fire");
        assert!(near[0].random_start);
        assert_eq!(
            near[0].volume, 0.2,
            "the web client's volume at Kumo's 20 %"
        );
        assert_eq!(wanted(&floor((1300.0, 1000.0, None)), 2.5)[0].volume, 0.5);
        assert!(wanted(&floor((2000.0, 1000.0, None)), 1.0).is_empty());
        assert!(wanted(&floor((1300.0, 1000.0, Some("z1"))), 1.0).is_empty());
        assert!(
            wanted(&floor((1300.0, 1000.0, None)), 0.0).is_empty(),
            "sounds off"
        );
    }

    #[test]
    fn levels_fade_in_and_out_over_the_fade() {
        let half = FADE / 2;
        assert_eq!(faded(0.0, true, half), 0.5);
        assert_eq!(faded(0.5, true, FADE), 1.0);
        assert_eq!(faded(1.0, false, half), 0.5);
        assert_eq!(faded(0.2, false, FADE), 0.0);
    }

    #[test]
    fn random_starts_stay_inside_the_file() {
        for _ in 0..100 {
            let f = random_fraction();
            assert!((0.0..1.0).contains(&f), "{f}");
        }
    }
}
