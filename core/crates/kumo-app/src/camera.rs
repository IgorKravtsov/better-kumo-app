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

/// The last stopped capture thread. Stopping never waits for it (it can sit in the macOS
/// permission prompt or a blocking frame read, which must not freeze the UI); the next capture
/// waits for it instead, on its own thread, so the camera is free before it opens it.
static STOPPED: std::sync::Mutex<Option<JoinHandle<()>>> = std::sync::Mutex::new(None);

pub struct Capture {
    running: Arc<AtomicBool>,
    /// Your own picture for your avatar, newest only; taken by the UI.
    thumb: Thumb,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `on_error` runs on the capture thread, and not once the capture was stopped.
    pub fn start(engine: Arc<WebRtcEngine>, on_error: impl Fn(String) + Send + 'static) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let thumb = Thumb::default();
        let (flag, latest) = (running.clone(), thumb.clone());
        let thread = std::thread::Builder::new()
            .name("kumo-camera".into())
            .spawn(move || {
                let previous = STOPPED.lock().ok().and_then(|mut s| s.take());
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                if let Err(e) = run(&engine, &flag, &latest)
                    && flag.load(Ordering::SeqCst)
                {
                    on_error(e);
                }
            })
            .ok();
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
        if let (Some(t), Ok(mut stopped)) = (self.thread.take(), STOPPED.lock()) {
            *stopped = Some(t);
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
