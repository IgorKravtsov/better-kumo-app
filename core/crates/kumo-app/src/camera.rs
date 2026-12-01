//! The camera for calls. libwebrtc (in `kumo-daily`) has no capture of its own, so a thread reads
//! the camera with `nokhwa` and pushes RGBA frames into the call's camera track while it is on.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use kumo_daily::media::WebRtcEngine;
use nokhwa::Camera;
use nokhwa::pixel_format::RgbAFormat;
use nokhwa::utils::{
    CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
};

/// What Kumospace's tiles show at most; more costs CPU and memory for nothing.
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

type Thumb = Arc<std::sync::Mutex<Option<(u32, Vec<u8>)>>>;

/// Capture threads one after another. Stopping one never waits for it (it can sit in the macOS
/// permission prompt or a blocking frame read, which must not freeze the UI); the next one takes
/// it as its predecessor when it is created, and joins it on its own thread before opening the
/// camera. Taking it at creation, not when the thread runs, keeps a thread from joining itself or
/// skipping the one that still holds the camera.
struct Successors(std::sync::Mutex<Option<JoinHandle<()>>>);

impl Successors {
    const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    /// Spawns `body` to run after the last stopped thread has finished.
    fn spawn(&self, body: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
        let previous = self.0.lock().ok().and_then(|mut s| s.take());
        std::thread::Builder::new()
            .name("kumo-camera".into())
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                body();
            })
            .ok()
    }

    fn stopped(&self, thread: JoinHandle<()>) {
        if let Ok(mut slot) = self.0.lock() {
            // One capture lives at a time and each start empties the slot, so it is empty here.
            *slot = Some(thread);
        }
    }
}

static THREADS: Successors = Successors::new();

pub struct Capture {
    running: Arc<AtomicBool>,
    /// Your own picture for your avatar, newest only; taken by the UI.
    thumb: Thumb,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `on_error` runs on the capture thread, normally not once the capture was stopped (a stop
    /// racing the error can still let one through).
    pub fn start(engine: Arc<WebRtcEngine>, on_error: impl Fn(String) + Send + 'static) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let thumb = Thumb::default();
        let (flag, latest) = (running.clone(), thumb.clone());
        let thread = THREADS.spawn(move || {
            if let Err(e) = run(&engine, &flag, &latest)
                && flag.load(Ordering::SeqCst)
            {
                on_error(e);
            }
        });
        Self {
            running,
            thumb,
            thread,
        }
    }

    /// The newest picture of you since the last take, if any.
    pub fn take_thumb(&self) -> Option<(u32, Vec<u8>)> {
        self.thumb.lock().ok()?.take()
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

fn open() -> Result<Camera, String> {
    let wanted = RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Closest(
        CameraFormat::new(Resolution::new(WIDTH, HEIGHT), FrameFormat::MJPEG, 30),
    ));
    Camera::new(CameraIndex::Index(0), wanted)
        .or_else(|_| {
            Camera::new(
                CameraIndex::Index(0),
                RequestedFormat::new::<RgbAFormat>(RequestedFormatType::AbsoluteHighestFrameRate),
            )
        })
        .map_err(|e| format!("No camera: {e}"))
}

fn run(engine: &WebRtcEngine, running: &AtomicBool, thumb: &Thumb) -> Result<(), String> {
    permission()?;
    if !running.load(Ordering::SeqCst) {
        return Ok(());
    }
    let mut camera = open()?;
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
        let Ok(image) = frame.decode_image::<RgbAFormat>() else {
            continue;
        };
        engine.push_camera_frame(image.width(), image.height(), image.as_raw());
        if let Some(t) = crate::calls::square_thumb(
            image.width(),
            image.height(),
            image.as_raw(),
            crate::calls::THUMB,
        ) && let Ok(mut slot) = thumb.lock()
        {
            *slot = Some(t);
        }
    }
    let _ = camera.stop_stream();
    Ok(())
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

    /// Start A, stop it while it holds "the camera", start B and stop it before its thread
    /// runs, start C: B must wait for A, and C for B, with no thread joining itself.
    #[test]
    fn each_capture_waits_for_the_one_before() {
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

        let tx = log_tx.clone();
        let b = chain.spawn(move || tx.send("B ran").unwrap()).unwrap();
        chain.stopped(b);

        let tx = log_tx.clone();
        let c = chain.spawn(move || tx.send("C ran").unwrap()).unwrap();

        assert!(
            log.recv_timeout(std::time::Duration::from_millis(200))
                .is_err(),
            "nothing runs while A holds the camera"
        );
        release_a.send(()).unwrap();
        c.join().unwrap();
        let order: Vec<_> = log.try_iter().collect();
        assert_eq!(order, ["A done", "B ran", "C ran"]);
    }
}
