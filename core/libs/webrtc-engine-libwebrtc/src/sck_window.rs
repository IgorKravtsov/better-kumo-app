//! One window captured with ScreenCaptureKit: libwebrtc captures windows with
//! `CGWindowListCreateImage`, which macOS 15+ answers with a Screen Recording prompt even when
//! that is allowed.

use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    kCVReturnSuccess,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
};
use objc2_screen_capture_kit::{
    SCContentFilter, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType, SCWindow,
};

/// Gets each picture: width, height, BGRA rows and the bytes from one row to the next.
pub type OnFrame = Box<dyn Fn(u32, u32, &[u8], usize) + Send + Sync>;

/// How long ScreenCaptureKit may take to list the windows, start or stop: the caller waits.
const WAIT: Duration = Duration::from_secs(2);
/// Matches the screen path's 66 ms capture interval.
const FPS: i32 = 15;
/// ScreenCaptureKit sends a picture only when the window changes, but a viewer who joins later
/// (or lost packets) needs a fresh one to start from.
const REPEAT_AFTER: Duration = Duration::from_secs(1);

/// The last picture and when it was handed over.
struct Last(Option<(CFRetained<CVPixelBuffer>, Instant)>);

// SAFETY: a CVPixelBuffer is reference counted and may be read from any thread while locked.
unsafe impl Send for Last {}

pub struct Ivars {
    on_frame: OnFrame,
    /// Also serializes the pictures from ScreenCaptureKit's queue and from [`WindowCapture::repeat_stale`].
    last: Mutex<Last>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "WebRtcEngineWindowCaptureOutput"]
    #[ivars = Ivars]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Screen || !complete(sample) {
                return;
            }
            // SAFETY: the sample is valid for this call.
            let Some(pixels) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            let ivars = self.ivars();
            let Ok(mut last) = ivars.last.lock() else {
                return;
            };
            deliver(&pixels, &ivars.on_frame);
            last.0 = Some((pixels, Instant::now()));
        }
    }
);

/// A running capture; dropping it stops it.
pub struct WindowCapture {
    stream: Retained<SCStream>,
    output: Retained<Output>,
    queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: SCStream may be stopped from any thread; the output's state is behind a mutex.
unsafe impl Send for WindowCapture {}

impl WindowCapture {
    /// Starts capturing the window `window_id` (a CGWindowID, as libwebrtc lists windows), at
    /// most `max_height` pixels high (0: at its own size).
    pub fn start(window_id: u32, max_height: u32, on_frame: OnFrame) -> Result<Self, String> {
        let window = find_window(window_id)?;
        // SAFETY: ScreenCaptureKit calls on objects made here; contentRect and pointPixelScale
        // (14.0+) only after respondsToSelector; the callee copies the completion block.
        unsafe {
            let filter = SCContentFilter::initWithDesktopIndependentWindow(
                SCContentFilter::alloc(),
                &window,
            );
            // Fixed for the share: a window resized later is scaled to fit it.
            let (width, height) = if filter.respondsToSelector(sel!(pointPixelScale)) {
                let rect = filter.contentRect();
                let scale = f64::from(filter.pointPixelScale());
                (rect.size.width * scale, rect.size.height * scale)
            } else {
                let rect = window.frame();
                (rect.size.width * 2.0, rect.size.height * 2.0)
            };
            let (width, height) = output_size(width, height, max_height);
            let config = SCStreamConfiguration::new();
            config.setWidth(width);
            config.setHeight(height);
            config.setPixelFormat(kCVPixelFormatType_32BGRA);
            config.setMinimumFrameInterval(CMTime::new(1, FPS));
            config.setShowsCursor(false);
            config.setScalesToFit(true);

            let output = Output::alloc().set_ivars(Ivars {
                on_frame,
                last: Mutex::new(Last(None)),
            });
            let output: Retained<Output> = msg_send![super(output), init];
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                None,
            );
            let queue = DispatchQueue::new("webrtc-engine.window-capture", None);
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|e| describe(&e))?;
            // Owned from here, so every way out below stops it.
            let capture = Self {
                stream,
                output,
                queue,
            };
            let (tx, rx) = mpsc::channel();
            let started = RcBlock::new(move |error: *mut NSError| {
                let _ = tx.send(error.as_ref().map(describe));
            });
            capture
                .stream
                .startCaptureWithCompletionHandler(Some(&started));
            match rx.recv_timeout(WAIT) {
                Ok(None) => Ok(capture),
                Ok(Some(e)) => Err(e),
                Err(_) => Err("ScreenCaptureKit did not start the capture".into()),
            }
        }
    }

    /// Hands the last picture over again when none came for a while.
    pub fn repeat_stale(&self) {
        let ivars = self.output.ivars();
        let Ok(mut last) = ivars.last.lock() else {
            return;
        };
        if let Some((pixels, at)) = &mut last.0
            && at.elapsed() >= REPEAT_AFTER
        {
            deliver(pixels, &ivars.on_frame);
            *at = Instant::now();
        }
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        // SAFETY: the output was added to this stream, and the callee copies the block. The stop,
        // then our own serial queue, are waited out so no picture is still reaching the output.
        unsafe {
            let _ = self.stream.removeStreamOutput_type_error(
                ProtocolObject::from_ref(&*self.output),
                SCStreamOutputType::Screen,
            );
            let (tx, rx) = mpsc::channel();
            let stopped = RcBlock::new(move |_: *mut NSError| {
                let _ = tx.send(());
            });
            self.stream.stopCaptureWithCompletionHandler(Some(&stopped));
            let _ = rx.recv_timeout(WAIT);
        }
        self.queue.exec_sync(|| {});
    }
}

/// The capture size for a window of `width`×`height` pixels: at most `max_height` high (0: no
/// limit), with even sides as I420 halves them.
fn output_size(width: f64, height: f64, max_height: u32) -> (usize, usize) {
    let scale = if max_height > 0 && height > f64::from(max_height) {
        f64::from(max_height) / height
    } else {
        1.0
    };
    let even = |v: f64| ((v * scale).round() as usize).max(2) & !1;
    (even(width), even(height))
}

fn find_window(window_id: u32) -> Result<Retained<SCWindow>, String> {
    // SAFETY: reading an SCWindow's id.
    find(move |w| unsafe { w.windowID() } == window_id)
}

/// The first window ScreenCaptureKit can capture, on screen or not, that `wanted` accepts.
fn find(wanted: impl Fn(&SCWindow) -> bool + Send + 'static) -> Result<Retained<SCWindow>, String> {
    let (tx, rx) = mpsc::channel();
    let listed = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit hands over valid objects or null. The SCWindow sent to the
            // waiting thread is an immutable description of the window.
            let found = unsafe {
                match content.as_ref() {
                    Some(content) => Ok(content.windows().iter().find(|w| wanted(w))),
                    None => Err(error
                        .as_ref()
                        .map_or("ScreenCaptureKit listed no windows".into(), describe)),
                }
            };
            let _ = tx.send(found);
        },
    );
    // SAFETY: the callee copies the block it keeps.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &listed,
        );
    }
    match rx.recv_timeout(WAIT) {
        Ok(Ok(Some(window))) => Ok(window),
        Ok(Ok(None)) => Err("the window is no longer there".into()),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("ScreenCaptureKit did not list the windows".into()),
    }
}

/// ScreenCaptureKit marks the sample as a new picture (not idle, blank or suspended).
fn complete(sample: &CMSampleBuffer) -> bool {
    // SAFETY: the sample's attachments are a CFArray of CFDictionary, toll-free bridged to
    // NSArray and NSDictionary.
    unsafe {
        let Some(attachments) = sample.sample_attachments_array(false) else {
            return false;
        };
        let array =
            &*(&*attachments as *const _ as *const NSArray<NSDictionary<NSString, AnyObject>>);
        array
            .firstObject()
            .and_then(|info| info.objectForKey(SCStreamFrameInfoStatus))
            .and_then(|status| status.downcast::<NSNumber>().ok())
            .is_some_and(|status| status.integerValue() == SCFrameStatus::Complete.0)
    }
}

fn describe(error: &NSError) -> String {
    error.localizedDescription().to_string()
}

/// Hands a picture's pixels to `on_frame`.
fn deliver(pixels: &CVPixelBuffer, on_frame: &OnFrame) {
    let flags = CVPixelBufferLockFlags::ReadOnly;
    // SAFETY: locked for reading and unlocked below with the same flags.
    if unsafe { CVPixelBufferLockBaseAddress(pixels, flags) } != kCVReturnSuccess {
        return;
    }
    let (width, height) = (
        CVPixelBufferGetWidth(pixels),
        CVPixelBufferGetHeight(pixels),
    );
    let stride = CVPixelBufferGetBytesPerRow(pixels);
    let base = CVPixelBufferGetBaseAddress(pixels);
    if !base.is_null() && width > 0 && height > 0 {
        // SAFETY: a locked 32BGRA buffer's base address points at `stride * height` bytes.
        let data = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), stride * height) };
        on_frame(width as u32, height as u32, data, stride);
    }
    // SAFETY: locked above.
    unsafe { CVPixelBufferUnlockBaseAddress(pixels, flags) };
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    #[test]
    fn the_capture_is_at_most_max_height_with_even_sides() {
        assert_eq!(super::output_size(2881.0, 1865.0, 0), (2880, 1864));
        assert_eq!(super::output_size(2880.0, 1800.0, 1080), (1728, 1080));
        assert_eq!(super::output_size(1.0, 1.0, 1080), (2, 2));
    }

    /// Needs Screen Recording for the app running it and a window on screen:
    /// `cargo test -p webrtc-engine-libwebrtc window_capture -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn window_capture_gives_pictures_of_a_listed_window_even_when_it_does_not_change() {
        // Connects the process to the window server, as an app is.
        let _ = libwebrtc::desktop_capturer::DesktopCapturer::new(crate::capturer_options(true));
        // SAFETY: reading an SCWindow's properties.
        let window = super::find(|w| unsafe {
            w.title().is_some_and(|t| !t.to_string().trim().is_empty())
                && w.frame().size.height > 200.0
                && w.windowLayer() == 0
                && w.isOnScreen()
        })
        .expect("a window on screen");
        let (id, title) = unsafe { (window.windowID(), window.title().unwrap().to_string()) };
        let frames = Arc::new(AtomicU32::new(0));
        let bad = Arc::new(AtomicU32::new(0));
        let (counted, wrong) = (frames.clone(), bad.clone());
        let capture = super::WindowCapture::start(
            id,
            1080,
            Box::new(move |w, h, _, stride| {
                if stride < 4 * w as usize || h > 1080 {
                    wrong.fetch_add(1, Ordering::Relaxed);
                }
                counted.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .expect("capture starts");
        // A window that does not change sends one picture; the repeats keep it coming.
        for _ in 0..50 {
            capture.repeat_stale();
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(capture);
        let n = frames.load(Ordering::Relaxed);
        println!("{title:?}: {n} pictures in 5 s");
        assert!(n >= 3, "{n}");
        assert_eq!(bad.load(Ordering::Relaxed), 0);
    }
}
