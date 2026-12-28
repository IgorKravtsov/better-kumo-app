//! The camera for calls. libwebrtc (`webrtc-engine-libwebrtc`) has no capture of its own, so a thread reads
//! the camera with `nokhwa` and pushes RGBA frames into the call's camera track while it is on.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use nokhwa::Camera;
use nokhwa::pixel_format::RgbAFormat;
use nokhwa::utils::{
    CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
};
use webrtc_engine_libwebrtc::WebRtcEngine;

/// What Kumospace's tiles show at most; more costs CPU and memory for nothing.
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// Your own picture for the UI, with when it was made.
type Thumb = Arc<std::sync::Mutex<Option<(std::time::Instant, u32, Vec<u8>)>>>;

/// A waiting picture older than this is replaced by the next frame's: nobody took it for a while
/// (out of sight, the call reconnecting, a busy UI), and the next take must get a current one.
const THUMB_STALE: std::time::Duration = std::time::Duration::from_millis(250);

/// Capture threads one after another. Stopping one never waits for it (it can sit in the macOS
/// permission prompt or a blocking frame read, which must not freeze the UI); the next one takes
/// it as its predecessor when it is created, and joins it on its own thread before opening the
/// camera. Taking it at creation, not when the thread runs, keeps a thread from joining itself or
/// skipping the one that still holds the camera.
type StartThread = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>;

struct Successors(std::sync::Mutex<Option<JoinHandle<()>>>);

impl Successors {
    const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// Spawns `body` to run after the last stopped thread has finished. When no thread can be
    /// started, the predecessor stays for the next attempt.
    fn spawn(&self, body: impl FnOnce() + Send + 'static) -> std::io::Result<JoinHandle<()>> {
        self.spawn_gated(None, body, start_thread)
    }

    /// For tests: the new thread waits for `gate` before anything else (so it can start as late
    /// as a test likes), and `start` stands in for starting the thread (so it can fail).
    fn spawn_gated(
        &self,
        gate: Option<std::sync::mpsc::Receiver<()>>,
        body: impl FnOnce() + Send + 'static,
        start: StartThread,
    ) -> std::io::Result<JoinHandle<()>> {
        let previous = self.0.lock().ok().and_then(|mut s| s.take());
        let pending = Arc::new(std::sync::Mutex::new(previous));
        let inherited = pending.clone();
        let spawned = start(Box::new(move || {
            if let Some(gate) = gate {
                let _ = gate.recv();
            }
            let previous = inherited.lock().ok().and_then(|mut p| p.take());
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            body();
        }));
        if spawned.is_err()
            && let Some(previous) = pending.lock().ok().and_then(|mut p| p.take())
        {
            self.stopped(previous);
        }
        spawned
    }

    fn stopped(&self, thread: JoinHandle<()>) {
        if let Ok(mut slot) = self.0.lock() {
            // One capture lives at a time and each start empties the slot, so it is empty here.
            *slot = Some(thread);
        }
    }
}

static THREADS: Successors = Successors::new();

fn start_thread(f: Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("kumo-camera".into())
        .spawn(f)
}

pub struct Capture {
    running: Arc<AtomicBool>,
    /// Your own picture, newest only; taken by the UI.
    thumb: Thumb,
    /// The side `take_thumb` last asked for.
    side: Arc<AtomicU32>,
    /// The camera's name once it opened: the one chosen may be gone or busy.
    opened: Arc<std::sync::Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `on_error` runs on the capture thread, normally not once the capture was stopped (a stop
    /// racing the error can still let one through).
    pub fn start(
        engine: Arc<WebRtcEngine>,
        device: Option<String>,
        on_error: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let thumb = Thumb::default();
        let side = Arc::new(AtomicU32::new(crate::calls::THUMB));
        let opened = Arc::new(std::sync::Mutex::new(None));
        let (flag, latest, wanted, name) =
            (running.clone(), thumb.clone(), side.clone(), opened.clone());
        let on_error = Arc::new(on_error);
        let report = on_error.clone();
        let thread = match THREADS.spawn(move || {
            let note = |e: String| {
                if flag.load(Ordering::SeqCst) {
                    report(e);
                }
            };
            if let Err(e) = run(
                &engine,
                device.as_deref(),
                &name,
                &note,
                &flag,
                &latest,
                &wanted,
            ) {
                note(e);
            }
        }) {
            Ok(t) => Some(t),
            Err(e) => {
                on_error(format!("The camera could not start: {e}"));
                None
            }
        };
        Self {
            running,
            thumb,
            side,
            opened,
            thread,
        }
    }

    pub fn opened(&self) -> Option<String> {
        self.opened.lock().ok()?.clone()
    }

    /// The picture of you waiting since the last take, if any (see [`put_thumb`]); later ones
    /// are cut to `side`.
    pub fn take_thumb(&self, side: u32) -> Option<(u32, Vec<u8>)> {
        self.side.store(side, Ordering::Relaxed);
        let (_, side, px) = self.thumb.lock().ok()?.take()?;
        Some((side, px))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            THREADS.stopped(t);
        }
    }
}

/// In the order `open` falls back in: the first is the default.
pub fn cameras() -> Vec<String> {
    listed().into_iter().map(|(_, name)| name).collect()
}

fn listed() -> Vec<(CameraIndex, String)> {
    let found = nokhwa::query(nokhwa::utils::ApiBackend::Auto).unwrap_or_default();
    sorted(
        found
            .iter()
            .map(|c| (c.index().clone(), c.human_name()))
            .collect(),
    )
}

/// Linux lists `/dev` unsorted, and each UVC camera twice (its capture and metadata nodes, under
/// one name): by index, one entry per name. Of two cameras with one name, only the first can be
/// chosen.
fn sorted(mut list: Vec<(CameraIndex, String)>) -> Vec<(CameraIndex, String)> {
    list.sort_by_key(|(index, _)| index.as_index().unwrap_or(u32::MAX));
    let mut seen = std::collections::HashSet::new();
    list.retain(|(_, name)| seen.insert(name.clone()));
    list
}

/// The cameras to try for `device`: it, then the first, which also stands in for one that is
/// gone or will not open (busy in another app, a phone out of reach).
fn tries(
    list: &[(CameraIndex, String)],
    device: Option<&str>,
) -> Vec<(CameraIndex, Option<String>)> {
    let named = device.and_then(|d| list.iter().find(|(_, n)| n == d));
    let mut tries: Vec<_> = named
        .into_iter()
        .chain(list.first())
        .map(|(index, name)| (index.clone(), Some(name.clone())))
        .collect();
    tries.dedup();
    if tries.is_empty() {
        tries.push((CameraIndex::Index(0), None));
    }
    tries
}

/// The name is none when the system listed no camera and index 0 opened.
fn open(device: Option<&str>) -> Result<(Camera, Option<String>), String> {
    let mut error = String::new();
    for (index, name) in tries(&listed(), device) {
        let wanted = RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Closest(
            CameraFormat::new(Resolution::new(WIDTH, HEIGHT), FrameFormat::MJPEG, 30),
        ));
        let camera = Camera::new(index.clone(), wanted).or_else(|_| {
            Camera::new(
                index,
                RequestedFormat::new::<RgbAFormat>(RequestedFormatType::AbsoluteHighestFrameRate),
            )
        });
        match camera {
            Ok(camera) => return Ok((camera, name)),
            Err(e) => error = e.to_string(),
        }
    }
    Err(format!("No camera: {error}"))
}

fn run(
    engine: &WebRtcEngine,
    device: Option<&str>,
    opened: &std::sync::Mutex<Option<String>>,
    note: &dyn Fn(String),
    running: &AtomicBool,
    thumb: &Thumb,
    side: &AtomicU32,
) -> Result<(), String> {
    permission()?;
    if !running.load(Ordering::SeqCst) {
        return Ok(());
    }
    let (mut camera, name) = open(device)?;
    if let Some(chosen) = device
        && name.as_deref() != Some(chosen)
    {
        // Another camera goes live: the user must know which one others see.
        note(format!(
            "{chosen} would not open; using {}",
            name.as_deref().unwrap_or("another camera")
        ));
    }
    if let Ok(mut slot) = opened.lock() {
        *slot = name;
    }
    let mut background = crate::camera_effect::Processor::default();
    camera
        .open_stream()
        .map_err(|e| format!("The camera did not start: {e}"))?;
    while running.load(Ordering::SeqCst) {
        let frame = match camera.frame() {
            Ok(f) => f,
            Err(e) => {
                let _ = camera.stop_stream();
                return Err(format!("The camera stopped: {e}"));
            }
        };
        let Ok(mut image) = frame.decode_image::<RgbAFormat>() else {
            continue;
        };
        let (w, h) = image.dimensions();
        background.apply(&crate::camera_effect::wanted(), w, h, &mut image);
        engine.push_camera_frame(w, h, image.as_raw());
        put_thumb(thumb, std::time::Instant::now(), || {
            crate::calls::square_thumb(w, h, image.as_raw(), side.load(Ordering::Relaxed))
        });
    }
    let _ = camera.stop_stream();
    Ok(())
}

/// Makes your own picture for the UI with `make` at `now`, only once the last one was taken or
/// went stale: the camera gives up to 30 frames a second, the UI takes 15 at most, and none out of
/// sight. The cost: the picture shown is up to a camera frame older. Made with the lock let go,
/// so a take never waits.
fn put_thumb(
    thumb: &Thumb,
    now: std::time::Instant,
    make: impl FnOnce() -> Option<(u32, Vec<u8>)>,
) {
    let waiting = |slot: &Option<(std::time::Instant, u32, Vec<u8>)>| {
        slot.as_ref()
            .is_some_and(|(made, ..)| now.saturating_duration_since(*made) <= THUMB_STALE)
    };
    if thumb.lock().map_or(true, |slot| waiting(&slot)) {
        return;
    }
    if let Some((side, px)) = make()
        && let Ok(mut slot) = thumb.lock()
    {
        *slot = Some((now, side, px));
    }
}

/// macOS asks the user once; the answer comes back on another thread.
#[cfg(target_os = "macos")]
fn permission() -> Result<(), String> {
    if nokhwa::nokhwa_check() {
        return Ok(());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    nokhwa::nokhwa_initialize(move |granted| {
        let _ = tx.send(granted);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(true) => Ok(()),
        _ => Err(
            "Kumo may not use the camera: allow it in System Settings → Privacy & \
                  Security → Camera"
                .into(),
        ),
    }
}

#[cfg(not(target_os = "macos"))]
fn permission() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A holds "the camera" and is stopped; B is created and stopped before its thread may run
    /// (its gate opens only after C exists), then C is created. Taking the predecessor inside
    /// the thread, as before, made B take its own handle here.
    #[test]
    fn each_capture_waits_for_the_one_before() {
        let wait = std::time::Duration::from_secs(5);
        let chain = Successors::new();
        let (log_tx, log) = mpsc::channel::<&'static str>();
        let (release_a, a_waits) = mpsc::channel::<()>();
        let (open_b, b_gate) = mpsc::channel::<()>();

        let tx = log_tx.clone();
        let a = chain
            .spawn(move || {
                a_waits.recv().unwrap();
                tx.send("A done").unwrap();
            })
            .unwrap();
        chain.stopped(a);

        let tx = log_tx.clone();
        let b = chain
            .spawn_gated(
                Some(b_gate),
                move || tx.send("B ran").unwrap(),
                start_thread,
            )
            .unwrap();
        chain.stopped(b);

        let tx = log_tx.clone();
        let _c = chain.spawn(move || tx.send("C ran").unwrap()).unwrap();
        open_b.send(()).unwrap();

        assert!(
            log.recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "nothing runs while A holds the camera"
        );
        release_a.send(()).unwrap();
        let order: Vec<_> = (0..3).map_while(|_| log.recv_timeout(wait).ok()).collect();
        assert_eq!(order, ["A done", "B ran", "C ran"]);
    }

    #[test]
    fn your_picture_is_made_once_the_last_one_was_taken_or_went_stale() {
        let thumb = Thumb::default();
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some((1, vec![made.get() as u8; 4]))
        };
        let t0 = std::time::Instant::now();
        let take = || thumb.lock().unwrap().take().map(|(_, side, px)| (side, px));
        put_thumb(&thumb, t0, make);
        put_thumb(&thumb, t0, make);
        assert_eq!(
            made.get(),
            1,
            "the second frame waits for the first to be taken"
        );
        assert_eq!(take(), Some((1, vec![1; 4])));
        put_thumb(&thumb, t0, make);
        assert_eq!(made.get(), 2, "taken: the next frame makes one");
        put_thumb(&thumb, t0 + THUMB_STALE, make);
        assert_eq!(made.get(), 2, "not stale yet: it stays");
        put_thumb(&thumb, t0 + THUMB_STALE * 2, make);
        assert_eq!(made.get(), 3, "one left waiting too long is replaced");
        assert_eq!(
            take(),
            Some((1, vec![3; 4])),
            "so a take gets a current one"
        );
    }

    #[test]
    fn a_failed_start_keeps_the_predecessor() {
        let chain = Successors::new();
        let (log_tx, log) = mpsc::channel::<&'static str>();
        let (release_a, a_waits) = mpsc::channel::<()>();
        let tx = log_tx.clone();
        let a = chain
            .spawn(move || {
                a_waits.recv().unwrap();
                tx.send("A done").unwrap();
            })
            .unwrap();
        chain.stopped(a);

        let failed = chain.spawn_gated(None, || {}, |_| Err(std::io::Error::other("no threads")));
        assert!(failed.is_err());

        let tx = log_tx.clone();
        chain.spawn(move || tx.send("C ran").unwrap()).unwrap();
        assert!(
            log.recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "C still waits for A"
        );
        release_a.send(()).unwrap();
        let wait = std::time::Duration::from_secs(5);
        let order: Vec<_> = (0..2).map_while(|_| log.recv_timeout(wait).ok()).collect();
        assert_eq!(order, ["A done", "C ran"]);
    }

    #[test]
    fn cameras_are_listed_by_index_once_per_name() {
        let list = sorted(vec![
            (CameraIndex::Index(3), "USB".into()),
            (CameraIndex::Index(1), "Built-in".into()),
            (CameraIndex::Index(2), "Built-in".into()),
            (CameraIndex::Index(0), "USB".into()),
        ]);
        assert_eq!(
            list,
            [
                (CameraIndex::Index(0), "USB".to_string()),
                (CameraIndex::Index(1), "Built-in".to_string())
            ]
        );
    }

    #[test]
    fn the_chosen_camera_is_tried_then_the_first() {
        let list = [
            (CameraIndex::Index(0), "Built-in".to_string()),
            (CameraIndex::Index(1), "USB".to_string()),
        ];
        let names = |d| {
            tries(&list, d)
                .into_iter()
                .map(|(_, n)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(Some("USB")),
            [Some("USB".into()), Some("Built-in".into())]
        );
        assert_eq!(names(Some("Built-in")), [Some("Built-in".to_string())]);
        assert_eq!(names(Some("Gone")), [Some("Built-in".to_string())]);
        assert_eq!(names(None), [Some("Built-in".to_string())]);
        assert_eq!(tries(&[], Some("USB")), [(CameraIndex::Index(0), None)]);
    }
}
