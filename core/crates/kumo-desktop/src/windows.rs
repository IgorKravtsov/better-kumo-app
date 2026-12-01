//! The guide is built in because onboarding must work before the Relay starts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Context;
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, Position};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder, WindowId};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

use crate::actions;

const GUIDE: &str = include_str!("guide.html");
const MIN_WIDTH: f64 = 720.0;
const MIN_HEIGHT: f64 = 480.0;
const SMALLEST: LogicalSize<f64> = LogicalSize::new(320.0, 240.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Guide,
    Settings,
}

#[derive(Debug)]
pub enum UserEvent {
    Message { window: WindowId, text: String },
}

struct Open {
    kind: Kind,
    window: Window,
    webview: WebView,
    loaded: Arc<AtomicBool>,
    sent: Option<String>,
    /// Saved on close instead of a maximized, full-screen or minimized frame.
    ordinary: Option<Frame>,
    /// Shrunk to fit a smaller display; saving it would lose the size the user chose.
    fitted: Option<LogicalSize<f64>>,
    requested: LogicalSize<f64>,
}

pub struct Windows {
    open: HashMap<WindowId, Open>,
    context: WebContext,
    settings_path: PathBuf,
}

pub fn guide_page() -> String {
    GUIDE.replace("/*UI_CSS*/", kumo_relay::UI_CSS)
}

fn settings_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/settings")
}

/// Compared parsed: a WebView reports port 80 without `:80`.
fn is_page(page: &str, url: &str) -> bool {
    match (url::Url::parse(page), url::Url::parse(url)) {
        (Ok(page), Ok(url)) => {
            url.scheme() == page.scheme()
                && url.host() == page.host()
                && url.port_or_known_default() == page.port_or_known_default()
                && url.path() == page.path()
        }
        _ => false,
    }
}

/// Only the app's own pages run in its windows, since they can post actions. Settings is the one
/// Relay page; the guide is loaded from a string, whose initial URL differs per WebView (about:,
/// data:), and may load nothing after it reported `ready`.
fn may_navigate(kind: Kind, settings_page: &str, loaded: bool, url: &str) -> bool {
    match kind {
        Kind::Settings => is_page(settings_page, url),
        Kind::Guide => !loaded && (url.starts_with("about:") || url.starts_with("data:")),
    }
}

/// Desktop coordinates where every display's rectangle lines up: points on macOS, pixels
/// elsewhere (dividing each display's pixels by its own scale would overlap mixed-DPI displays).
fn per_physical(scale: f64) -> f64 {
    if cfg!(target_os = "macos") {
        1.0 / scale
    } else {
        1.0
    }
}

fn native_position(x: f64, y: f64) -> Position {
    if cfg!(target_os = "macos") {
        LogicalPosition::new(x, y).into()
    } else {
        PhysicalPosition::new(x.round() as i32, y.round() as i32).into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    fn overlap(&self, other: &Rect) -> f64 {
        let w = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let h = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        w.max(0.0) * h.max(0.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Display {
    area: Rect,
    /// Desktop units per logical pixel.
    scale: f64,
}

impl Display {
    fn of(monitor: &tao::monitor::MonitorHandle) -> Self {
        let scale = monitor.scale_factor();
        let k = per_physical(scale);
        let (position, size) = (monitor.position(), monitor.size());
        Self {
            area: Rect {
                x: f64::from(position.x) * k,
                y: f64::from(position.y) * k,
                width: f64::from(size.width) * k,
                height: f64::from(size.height) * k,
            },
            scale: scale * k,
        }
    }
}

/// Moves the window's outer frame onto the display that holds its top-left corner, else the one
/// it overlaps most, else `fallback`, and fits the inner size, kept in logical pixels, to it.
/// The corner decides first because a remembered size may be larger than the display it was on.
fn place(
    outer: Rect,
    frame: (f64, f64),
    inner: LogicalSize<f64>,
    min: LogicalSize<f64>,
    displays: &[Display],
    fallback: Display,
) -> (Rect, LogicalSize<f64>) {
    let display = displays
        .iter()
        .copied()
        .find(|d| d.area.contains(outer.x, outer.y))
        .or_else(|| {
            displays
                .iter()
                .copied()
                .map(|d| (d.area.overlap(&outer), d))
                .filter(|(overlap, _)| *overlap > 0.0)
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, d)| d)
        })
        .unwrap_or(fallback);
    let (area, k) = (display.area, display.scale);
    // On a display smaller than the minimum (1280x720 at 200%) fitting wins, down to the size
    // `show` restores, so what is saved here opens the same.
    let fit =
        |want: f64, room: f64, min: f64, floor: f64| want.min(room).max(min.min(room).max(floor));
    let inner = LogicalSize::new(
        fit(
            inner.width,
            (area.width - frame.0) / k - 40.0,
            min.width,
            SMALLEST.width,
        ),
        fit(
            inner.height,
            (area.height - frame.1) / k - 80.0,
            min.height,
            SMALLEST.height,
        ),
    );
    let (width, height) = (inner.width * k + frame.0, inner.height * k + frame.1);
    let clamp = |at: f64, start: f64, room: f64, len: f64| at.min(start + room - len).max(start);
    let outer = Rect {
        x: clamp(outer.x, area.x, area.width, width),
        y: clamp(outer.y, area.y, area.height, height),
        width,
        height,
    };
    (outer, inner)
}

/// Moves and shrinks a new window onto a display; returns the size when it had to shrink.
fn fit_to_display(window: &Window, min: LogicalSize<f64>) -> Option<LogicalSize<f64>> {
    let fallback = window
        .current_monitor()
        .or_else(|| window.primary_monitor())?;
    let fallback = Display::of(&fallback);
    let k = per_physical(window.scale_factor());
    let (outer_size, inner_size) = (window.outer_size(), window.inner_size());
    let frame = (
        f64::from(outer_size.width.saturating_sub(inner_size.width)) * k,
        f64::from(outer_size.height.saturating_sub(inner_size.height)) * k,
    );
    let inner: LogicalSize<f64> = inner_size.to_logical(window.scale_factor());
    let (placed, fitted) = match window.outer_position() {
        Ok(position) => {
            let outer = Rect {
                x: f64::from(position.x) * k,
                y: f64::from(position.y) * k,
                width: f64::from(outer_size.width) * k,
                height: f64::from(outer_size.height) * k,
            };
            let displays: Vec<Display> = window
                .available_monitors()
                .map(|m| Display::of(&m))
                .collect();
            let (placed, fitted) = place(outer, frame, inner, min, &displays, fallback);
            (
                Some(placed).filter(|p| (p.x, p.y) != (outer.x, outer.y)),
                fitted,
            )
        }
        // Wayland does not tell a window where it is.
        Err(_) => (
            None,
            place(fallback.area, frame, inner, min, &[], fallback).1,
        ),
    };
    if let Some(placed) = placed {
        window.set_outer_position(native_position(placed.x, placed.y));
    }
    if fitted.width >= inner.width && fitted.height >= inner.height {
        return None;
    }
    if fitted.width < min.width || fitted.height < min.height {
        window.set_min_inner_size(Some(LogicalSize::new(
            fitted.width.min(min.width),
            fitted.height.min(min.height),
        )));
    }
    window.set_inner_size(fitted);
    Some(fitted)
}

fn frame(window: &Window) -> Option<Frame> {
    let special = window.is_maximized() || window.is_minimized() || window.fullscreen().is_some();
    if special {
        return None;
    }
    let k = per_physical(window.scale_factor());
    Some(Frame {
        position: window
            .outer_position()
            .ok()
            .map(|p| (f64::from(p.x) * k, f64::from(p.y) * k)),
        size: window.inner_size().to_logical(window.scale_factor()),
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    /// Outer top-left corner in desktop coordinates (see [`per_physical`]).
    position: Option<(f64, f64)>,
    size: LogicalSize<f64>,
}

/// WebView2's default data folder is next to the program, which is not writable under Program Files.
fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::home_dir()
                .unwrap_or_default()
                .join(".local")
                .join("share")
        });
    base.join("kumowatch-relay").join("webview")
}

impl Windows {
    pub fn new(settings_path: PathBuf) -> Self {
        Self {
            open: HashMap::new(),
            context: WebContext::new(Some(data_dir())),
            settings_path,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    pub fn kind(&self, id: WindowId) -> Option<Kind> {
        self.open.get(&id).map(|w| w.kind)
    }

    pub fn show(
        &mut self,
        kind: Kind,
        port: u16,
        section: Option<&str>,
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: &EventLoopProxy<UserEvent>,
    ) -> anyhow::Result<()> {
        if let Some(open) = self.open.values().find(|w| w.kind == kind) {
            if let Some(section) = section {
                // The page re-enters the section even when it is already shown (pairing scans again).
                let _ = open.webview.evaluate_script(&format!(
                    "window.betterKumo && window.betterKumo.show ? window.betterKumo.show({0:?}) : (location.hash = {0:?});",
                    section
                ));
            }
            open.window.set_visible(true);
            open.window.set_focus();
            return Ok(());
        }
        let first = self.open.is_empty();
        let (title, width, height, position) = match kind {
            Kind::Guide => ("Set up Better Kumo", 880.0, 620.0, None),
            Kind::Settings => match crate::settings::settings_window(&self.settings_path) {
                Some(f) => ("Better Kumo Settings", f.width, f.height, f.position),
                None => ("Better Kumo Settings", 880.0, 640.0, None),
            },
        };
        // A size saved below the minimum was chosen on a small display, which lowered it.
        let min = LogicalSize::new(
            MIN_WIDTH.min(width).max(SMALLEST.width),
            MIN_HEIGHT.min(height).max(SMALLEST.height),
        );
        let requested = LogicalSize::new(width.max(min.width), height.max(min.height));
        let builder = WindowBuilder::new()
            .with_title(title)
            .with_inner_size(requested)
            .with_min_inner_size(min);
        let builder = match position {
            Some((x, y)) => builder.with_position(native_position(x, y)),
            None => builder,
        };
        #[cfg(target_os = "macos")]
        let builder = {
            use tao::platform::macos::WindowBuilderExtMacOS;
            builder
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true)
        };
        let window = builder.build(target).context("cannot open a window")?;
        let fitted = fit_to_display(&window, min);
        let loaded = Arc::new(AtomicBool::new(false));
        let webview = self.webview(kind, port, section, &window, proxy, loaded.clone())?;
        if first {
            // A menu-bar app has no Dock icon; a window needs one to come forward and take focus.
            #[cfg(target_os = "macos")]
            {
                use tao::platform::macos::{ActivationPolicy, EventLoopWindowTargetExtMacOS};
                target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
            }
        }
        window.set_focus();
        self.open.insert(
            window.id(),
            Open {
                kind,
                window,
                webview,
                loaded,
                sent: None,
                ordinary: None,
                fitted,
                requested,
            },
        );
        Ok(())
    }

    fn webview(
        &mut self,
        kind: Kind,
        port: u16,
        section: Option<&str>,
        window: &Window,
        proxy: &EventLoopProxy<UserEvent>,
        loaded: Arc<AtomicBool>,
    ) -> anyhow::Result<WebView> {
        let id = window.id();
        let proxy = proxy.clone();
        let page = settings_url(port);
        let ipc_page = page.clone();
        let builder = WebViewBuilder::new_with_web_context(&mut self.context)
            .with_ipc_handler(move |request| {
                if kind == Kind::Settings && !is_page(&ipc_page, &request.uri().to_string()) {
                    return;
                }
                let _ = proxy.send_event(UserEvent::Message {
                    window: id,
                    text: request.body().clone(),
                });
            })
            .with_navigation_handler(move |url| {
                may_navigate(kind, &page, loaded.load(Ordering::SeqCst), &url)
            })
            .with_new_window_req_handler(|url, _| {
                if actions::may_open_in_browser(&url) {
                    let _ = open::that(&url);
                }
                NewWindowResponse::Deny
            });
        let builder = match kind {
            Kind::Guide => builder.with_html(guide_page()),
            Kind::Settings => {
                let anchor = section.map(|s| format!("#{s}")).unwrap_or_default();
                builder.with_url(format!("{}{anchor}", settings_url(port)))
            }
        };
        #[cfg(not(target_os = "linux"))]
        let webview = builder.build(window);
        #[cfg(target_os = "linux")]
        let webview = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            let vbox = window.default_vbox().context("the window has no GTK box")?;
            builder.build_gtk(vbox)
        };
        webview.context("cannot start the system WebView")
    }

    pub fn track_frame(&mut self, id: WindowId) {
        if let Some(open) = self.open.get_mut(&id)
            && let Some(frame) = frame(&open.window)
        {
            open.ordinary = Some(frame);
        }
    }

    pub fn remember_size(&self, id: WindowId) {
        let Some(open) = self.open.get(&id) else {
            return;
        };
        if open.kind != Kind::Settings {
            return;
        }
        let Some(Frame { position, size }) = frame(&open.window).or(open.ordinary) else {
            return;
        };
        let near = |a: f64, b: f64| (a - b).abs() < 1.0;
        let size = if open
            .fitted
            .is_some_and(|f| near(f.width, size.width) && near(f.height, size.height))
        {
            open.requested
        } else {
            size
        };
        let frame = crate::settings::WindowFrame {
            width: size.width,
            height: size.height,
            position,
        };
        if let Err(e) = crate::settings::set_settings_window(&self.settings_path, frame) {
            eprintln!("settings: {e:#}");
        }
    }

    pub fn remember_sizes(&self) {
        for id in self.open.keys() {
            self.remember_size(*id);
        }
    }

    pub fn close(&mut self, id: WindowId, target: &EventLoopWindowTarget<UserEvent>) {
        self.remember_size(id);
        self.open.remove(&id);
        if self.open.is_empty() {
            #[cfg(target_os = "macos")]
            {
                use tao::platform::macos::{ActivationPolicy, EventLoopWindowTargetExtMacOS};
                target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = target;
        }
    }

    pub fn drag(&self, id: WindowId) {
        if let Some(open) = self.open.get(&id) {
            let _ = open.window.drag_window();
        }
    }

    pub fn zoom(&self, id: WindowId) {
        if let Some(open) = self.open.get(&id) {
            open.window.set_maximized(!open.window.is_maximized());
        }
    }

    pub fn has(&self, kind: Kind) -> bool {
        self.open.values().any(|w| w.kind == kind)
    }

    pub fn close_kind(&mut self, kind: Kind, target: &EventLoopWindowTarget<UserEvent>) {
        let ids: Vec<WindowId> = self
            .open
            .iter()
            .filter(|(_, w)| w.kind == kind)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.close(id, target);
        }
    }

    pub fn resend_all(&mut self) {
        for open in self.open.values_mut() {
            open.sent = None;
        }
    }

    pub fn loaded(&mut self, id: WindowId) {
        if let Some(open) = self.open.get_mut(&id) {
            open.loaded.store(true, Ordering::SeqCst);
            open.sent = None;
        }
    }

    pub fn send(&mut self, guide: &str, settings: &str) {
        for open in self.open.values_mut() {
            let json = match open.kind {
                Kind::Guide => guide,
                Kind::Settings => settings,
            };
            if open.sent.as_deref() == Some(json) {
                continue;
            }
            let script = format!("window.betterKumo && window.betterKumo.update({json});");
            if open.webview.evaluate_script(&script).is_ok() {
                open.sent = Some(json.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_load_only_their_own_page() {
        let page = settings_url(8787);
        for url in [
            "http://127.0.0.1:8787/settings",
            "http://127.0.0.1:8787/settings#phones",
        ] {
            assert!(may_navigate(Kind::Settings, &page, true, url), "{url}");
        }
        assert!(is_page(
            &settings_url(80),
            "http://127.0.0.1/settings#phones"
        ));
        assert!(!is_page(
            &settings_url(80),
            "http://127.0.0.1:8080/settings"
        ));
        for url in [
            "http://127.0.0.1:8787/settingsx",
            "http://127.0.0.1:8787/pair",
            "http://127.0.0.1:8787/v1/status",
            "https://evil.example/settings",
            "data:text/html,<script>ipc.postMessage('x')</script>",
            "about:blank",
        ] {
            assert!(!may_navigate(Kind::Settings, &page, false, url), "{url}");
        }
        assert!(may_navigate(Kind::Guide, &page, false, "about:blank"));
        assert!(may_navigate(
            Kind::Guide,
            &page,
            false,
            "data:text/html,guide"
        ));
        for url in [
            "about:blank",
            "data:text/html,<script>ipc.postMessage('x')</script>",
            "http://127.0.0.1:8787/settings",
            "https://evil.example/",
        ] {
            assert!(!may_navigate(Kind::Guide, &page, true, url), "{url}");
        }
    }

    #[test]
    fn a_remembered_frame_stays_on_a_display() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let main = Display {
            area: rect(0.0, 0.0, 1512.0, 982.0),
            scale: 1.0,
        };
        // A 200% display left of a 100% one, in pixels as on Windows.
        let left = Display {
            area: rect(-3840.0, 0.0, 3840.0, 2160.0),
            scale: 2.0,
        };
        let size = LogicalSize::new;
        const MIN: LogicalSize<f64> = LogicalSize::new(MIN_WIDTH, MIN_HEIGHT);
        let no_frame = (0.0, 0.0);

        let on_left = rect(-3000.0, 200.0, 2400.0, 1800.0);
        assert_eq!(
            place(
                on_left,
                no_frame,
                size(1200.0, 900.0),
                MIN,
                &[main, left],
                main
            ),
            (on_left, size(1200.0, 900.0))
        );
        assert_eq!(
            place(on_left, no_frame, size(1200.0, 900.0), MIN, &[main], main),
            (rect(0.0, 82.0, 1200.0, 900.0), size(1200.0, 900.0))
        );
        // The title bar counts: the outer frame ends at the display's edge.
        assert_eq!(
            place(
                rect(1000.0, 500.0, 900.0, 728.0),
                (0.0, 28.0),
                size(900.0, 700.0),
                MIN,
                &[main],
                main
            ),
            (rect(612.0, 254.0, 900.0, 728.0), size(900.0, 700.0))
        );
        assert_eq!(
            place(
                rect(-2500.0, 0.0, 2400.0, 1400.0),
                no_frame,
                size(2400.0, 1400.0),
                MIN,
                &[main],
                main
            ),
            (rect(0.0, 0.0, 1472.0, 902.0), size(1472.0, 902.0))
        );
        // The saved corner is still on its display, though the saved size overlaps another more.
        let right = Display {
            area: rect(1512.0, 0.0, 3000.0, 1600.0),
            scale: 1.0,
        };
        assert_eq!(
            place(
                rect(100.0, 0.0, 3000.0, 900.0),
                no_frame,
                size(3000.0, 900.0),
                MIN,
                &[main, right],
                main
            ),
            (rect(40.0, 0.0, 1472.0, 900.0), size(1472.0, 900.0))
        );
        let tiny = Display {
            area: rect(0.0, 0.0, 600.0, 400.0),
            scale: 2.0,
        };
        assert_eq!(
            place(tiny.area, no_frame, size(880.0, 640.0), MIN, &[tiny], tiny),
            (rect(0.0, 0.0, 640.0, 480.0), size(320.0, 240.0))
        );
        let small = Display {
            area: rect(0.0, 0.0, 1280.0, 720.0),
            scale: 2.0,
        };
        assert_eq!(
            place(
                small.area,
                no_frame,
                size(880.0, 640.0),
                MIN,
                &[small],
                small
            ),
            (rect(0.0, 0.0, 1200.0, 560.0), size(600.0, 280.0))
        );
    }

    #[test]
    fn the_guide_carries_the_shared_design() {
        let page = guide_page();
        assert!(!page.contains("/*UI_CSS*/"));
        assert!(page.contains("--accent"));
    }
}
