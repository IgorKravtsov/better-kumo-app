//! The tray icon: Kumo's icon with a red dot while something is unread (on macOS by default a
//! black-and-white template with a plain dot), the count and the status in its tooltip (and
//! next to the icon in the macOS menu bar), and a menu with Open, Available / Away / Focusing
//! and Quit. Picks reach the app as `desktop::DesktopEvent`s.
//!
//! - **macOS and Windows:** the `tray-icon` crate (as Better Kumo uses), created on the main
//!   thread once the event loop runs; winit pumps the messages it needs. On Windows a left
//!   click opens Kumo and a right click shows the menu.
//! - **Linux:** a StatusNotifierItem over D-Bus (`ksni`, pure Rust on the zbus iced already
//!   uses), on its own thread. No GTK or libappindicator is linked or loaded. KDE, Cinnamon,
//!   XFCE and others show it; GNOME needs the AppIndicator extension (Ubuntu ships it). While
//!   no tray host is there, [`available`] is false and closing the window quits.

use std::sync::atomic::{AtomicBool, Ordering};

use kumo_core::ws::Availability;

/// What the tray shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrayState {
    pub unread: u64,
    /// Your status in the office; `None` before entering one (sign-in, space picker).
    pub availability: Option<Availability>,
    /// Settings → This computer; only macOS draws it (as a template the system tints).
    pub monochrome: bool,
}

impl TrayState {
    pub fn tooltip(&self) -> String {
        let mut s = String::from(crate::APP_NAME);
        if let Some(a) = self.availability {
            s.push_str(" · ");
            s.push_str(crate::theme::availability_label(a.as_str()));
        }
        match self.unread {
            0 => {}
            1 => s.push_str(" · 1 unread"),
            n => s.push_str(&format!(" · {n} unread")),
        }
        s
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
static AVAILABLE: AtomicBool = AtomicBool::new(false);

/// A tray icon is showing, so a closed window can still be brought back.
pub fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const ICON_PNG: &[u8] = include_bytes!("../../../../packaging/kumo/linux/kumo-64.png");

/// Kumo's icon as RGBA, with a red dot in the top right corner while something is unread.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn icon_rgba(unread: bool) -> (Vec<u8>, u32, u32) {
    let Ok(img) = image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png) else {
        return (vec![0; 4 * 32 * 32], 32, 32);
    };
    let mut img = img.into_rgba8();
    let (w, h) = img.dimensions();
    if unread {
        let r = w as f32 * 0.24;
        let (cx, cy) = (w as f32 - r - 1.0, r + 1.0);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            // A white ring around the dot keeps it apart from the icon.
            let (color, edge) = if d <= r - 2.0 {
                ([229, 72, 77], r - 2.0 - d)
            } else {
                ([255, 255, 255], r - d)
            };
            let alpha = edge.clamp(0.0, 1.0);
            if alpha > 0.0 {
                for i in 0..3 {
                    px[i] = (px[i] as f32 * (1.0 - alpha) + color[i] as f32 * alpha) as u8;
                }
                px[3] = px[3].max((alpha * 255.0) as u8);
            }
        }
    }
    (img.into_raw(), w, h)
}

/// tray-icon draws the menu bar icon 22 points high: twice that in pixels.
const GLYPH_SIZE: u32 = 44;
/// The square of icon.svg drawn (left, top, side), centred on the glyph (x 303..734,
/// y 271..740) so it fills about 16 of the 22 points, like the menu bar's other icons.
const GLYPH_FRAME: (f32, f32, f32) = (196.0, 183.0, 645.0);

/// Kumo's person from `packaging/kumo/icon.svg` without its square, black on clear for a macOS
/// template image (the system tints it).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn glyph_rgba(unread: bool) -> (Vec<u8>, u32, u32) {
    const SAMPLES: u32 = 4;
    let (left, top, span) = GLYPH_FRAME;
    let inside = |x: f32, y: f32| {
        if unread {
            let d = (x - 664.0).hypot(y - 341.0);
            if d <= 70.0 {
                return true;
            }
            if d <= 100.0 {
                return false;
            }
        }
        let head = (x - 512.0).hypot(y - 398.0) <= 114.0;
        let body =
            y <= 740.0 && ((x - 512.0) / 209.0).powi(2) + ((y - 740.0) / 187.0).powi(2) <= 1.0;
        head || body
    };
    let mut rgba = Vec::with_capacity((GLYPH_SIZE * GLYPH_SIZE * 4) as usize);
    for py in 0..GLYPH_SIZE {
        for px in 0..GLYPH_SIZE {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at = |p: u32, s: u32| p as f32 + (s as f32 + 0.5) / SAMPLES as f32;
                    let x = left + at(px, sx) * span / GLYPH_SIZE as f32;
                    let y = top + at(py, sy) * span / GLYPH_SIZE as f32;
                    hits += u32::from(inside(x, y));
                }
            }
            rgba.extend_from_slice(&[0, 0, 0, (hits * 255 / (SAMPLES * SAMPLES)) as u8]);
        }
    }
    (rgba, GLYPH_SIZE, GLYPH_SIZE)
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const STATUSES: [(&str, Availability); 3] = [
    ("available", Availability::Available),
    ("away", Availability::Away),
    ("focusing", Availability::Focusing),
];

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn label(a: Availability) -> &'static str {
    crate::theme::availability_label(a.as_str())
}

pub use platform::Tray;

/// The browser has no tray: the tab's title carries the unread count and the status.
#[cfg(target_arch = "wasm32")]
mod platform {
    use super::TrayState;

    pub struct Tray;

    impl Tray {
        pub fn new(_monochrome: bool) -> Option<Self> {
            Some(Self)
        }

        pub fn set(&mut self, state: &TrayState) {
            crate::web::set_title(&state.tooltip());
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
mod platform {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{AVAILABLE, Ordering, STATUSES, TrayState, glyph_rgba, icon_rgba, label};
    use crate::desktop::{DesktopEvent, send};

    pub struct Tray {
        icon: TrayIcon,
        statuses: Vec<CheckMenuItem>,
        shown: TrayState,
    }

    fn icon(unread: bool, monochrome: bool) -> Option<Icon> {
        let (rgba, w, h) = if cfg!(target_os = "macos") && monochrome {
            glyph_rgba(unread)
        } else {
            icon_rgba(unread)
        };
        Icon::from_rgba(rgba, w, h).ok()
    }

    impl Tray {
        /// On the main thread, once the event loop runs.
        pub fn new(monochrome: bool) -> Option<Self> {
            let open = MenuItem::with_id("open", format!("Open {}", crate::APP_SHORT), true, None);
            let quit = MenuItem::with_id("quit", format!("Quit {}", crate::APP_SHORT), true, None);
            let statuses: Vec<CheckMenuItem> = STATUSES
                .iter()
                .map(|(id, a)| CheckMenuItem::with_id(*id, label(*a), false, false, None))
                .collect();
            let menu = Menu::new();
            menu.append(&open).ok()?;
            menu.append(&PredefinedMenuItem::separator()).ok()?;
            for item in &statuses {
                menu.append(item).ok()?;
            }
            menu.append(&PredefinedMenuItem::separator()).ok()?;
            menu.append(&quit).ok()?;
            MenuEvent::set_event_handler(Some(|e: MenuEvent| match e.id.0.as_str() {
                "open" => send(DesktopEvent::Show),
                "quit" => send(DesktopEvent::Quit),
                id => {
                    if let Some((_, a)) = STATUSES.iter().find(|(s, _)| *s == id) {
                        send(DesktopEvent::SetStatus(*a));
                    }
                }
            }));
            TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = e
                    && cfg!(windows)
                {
                    send(DesktopEvent::Show);
                }
            }));
            let shown = TrayState {
                monochrome,
                ..Default::default()
            };
            let builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(shown.tooltip());
            let first = icon(false, shown.monochrome)?;
            #[cfg(target_os = "macos")]
            let builder = if shown.monochrome {
                builder.with_icon_templated(first)
            } else {
                builder.with_icon(first)
            };
            #[cfg(windows)]
            let builder = builder.with_icon(first);
            let icon = builder
                // Windows: left click opens Kumo, right click shows the menu.
                .with_menu_on_left_click(!cfg!(windows))
                .build()
                .map_err(|e| eprintln!("kumo: tray: {e}"))
                .ok()?;
            AVAILABLE.store(true, Ordering::Relaxed);
            Some(Self {
                icon,
                statuses,
                shown,
            })
        }

        pub fn set(&mut self, state: &TrayState) {
            if *state == self.shown {
                return;
            }
            if (state.unread > 0) != (self.shown.unread > 0)
                || (cfg!(target_os = "macos") && state.monochrome != self.shown.monochrome)
            {
                let icon = icon(state.unread > 0, state.monochrome);
                #[cfg(target_os = "macos")]
                let _ = if state.monochrome {
                    self.icon.set_icon_templated(icon)
                } else {
                    self.icon.set_icon(icon)
                };
                #[cfg(windows)]
                let _ = self.icon.set_icon(icon);
            }
            let _ = self.icon.set_tooltip(Some(state.tooltip()));
            #[cfg(target_os = "macos")]
            self.icon
                .set_title((state.unread > 0).then(|| state.unread.to_string()));
            for (item, (_, a)) in self.statuses.iter().zip(STATUSES) {
                item.set_enabled(state.availability.is_some());
                item.set_checked(state.availability == Some(a));
            }
            self.shown = state.clone();
        }
    }
}

#[cfg(not(any(target_os = "macos", windows, target_arch = "wasm32")))]
mod platform {
    use ksni::TrayMethods;
    use ksni::menu::{CheckmarkItem, StandardItem};
    use tokio::sync::watch;

    use super::{AVAILABLE, Ordering, STATUSES, TrayState, icon_rgba, label};
    use crate::desktop::{DesktopEvent, send};

    pub struct Tray {
        tx: watch::Sender<TrayState>,
    }

    struct Item {
        state: TrayState,
        icons: [Vec<ksni::Icon>; 2],
    }

    /// ARGB32 in network byte order, as StatusNotifierItem wants it.
    fn pixmap(unread: bool) -> Vec<ksni::Icon> {
        let (mut data, w, h) = icon_rgba(unread);
        for px in data.as_chunks_mut::<4>().0 {
            px.rotate_right(1);
        }
        vec![ksni::Icon {
            width: w as i32,
            height: h as i32,
            data,
        }]
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "kumo".into()
        }
        fn title(&self) -> String {
            "Kumo".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons[usize::from(self.state.unread > 0)].clone()
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: self.state.tooltip(),
                ..Default::default()
            }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            send(DesktopEvent::Show);
        }
        fn watcher_online(&self) {
            AVAILABLE.store(true, Ordering::Relaxed);
        }
        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            AVAILABLE.store(false, Ordering::Relaxed);
            true
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            let mut items: Vec<ksni::MenuItem<Self>> = vec![
                StandardItem {
                    label: format!("Open {}", crate::APP_SHORT),
                    activate: Box::new(|_: &mut Self| send(DesktopEvent::Show)),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
            ];
            for (_, a) in STATUSES {
                items.push(
                    CheckmarkItem {
                        label: label(a).into(),
                        enabled: self.state.availability.is_some(),
                        checked: self.state.availability == Some(a),
                        activate: Box::new(move |_: &mut Self| send(DesktopEvent::SetStatus(a))),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            items.push(ksni::MenuItem::Separator);
            items.push(
                StandardItem {
                    label: format!("Quit {}", crate::APP_SHORT),
                    activate: Box::new(|_: &mut Self| send(DesktopEvent::Quit)),
                    ..Default::default()
                }
                .into(),
            );
            items
        }
    }

    impl Tray {
        pub fn new(monochrome: bool) -> Option<Self> {
            let first = TrayState {
                monochrome,
                ..Default::default()
            };
            let (tx, mut rx) = watch::channel(first.clone());
            std::thread::Builder::new()
                .name("kumo-tray".into())
                .spawn(move || {
                    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    rt.block_on(async move {
                        let item = Item {
                            state: first,
                            icons: [pixmap(false), pixmap(true)],
                        };
                        let handle = match item.spawn().await {
                            Ok(handle) => handle,
                            Err(e) => {
                                eprintln!("kumo: tray: {e}");
                                return;
                            }
                        };
                        AVAILABLE.store(true, Ordering::Relaxed);
                        while rx.changed().await.is_ok() {
                            let state = rx.borrow_and_update().clone();
                            handle.update(|item| item.state = state).await;
                        }
                    });
                })
                .ok()?;
            Some(Self { tx })
        }

        pub fn set(&mut self, state: &TrayState) {
            self.tx.send_if_modified(|shown| {
                let changed = shown != state;
                if changed {
                    *shown = state.clone();
                }
                changed
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tooltip_says_status_and_unread() {
        assert_eq!(TrayState::default().tooltip(), crate::APP_NAME);
        let s = TrayState {
            unread: 3,
            availability: Some(Availability::Away),
            ..Default::default()
        };
        assert_eq!(
            s.tooltip(),
            format!("{} · Away · 3 unread", crate::APP_NAME)
        );
    }

    #[test]
    fn the_black_and_white_icon_is_black_with_a_dot_while_unread() {
        let (plain, w, h) = glyph_rgba(false);
        let (dotted, ..) = glyph_rgba(true);
        for rgba in [&plain, &dotted] {
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            assert!(rgba.chunks(4).all(|px| px[..3] == [0, 0, 0]));
        }
        let alpha = |rgba: &[u8], x: u32, y: u32| rgba[((y * w + x) * 4 + 3) as usize];
        let svg_to_px = |sx: f32, sy: f32| {
            let (left, top, span) = GLYPH_FRAME;
            (
                ((sx - left) / span * w as f32) as u32,
                ((sy - top) / span * h as f32) as u32,
            )
        };
        let (hx, hy) = svg_to_px(512.0, 398.0);
        assert_eq!(alpha(&plain, hx, hy), 255);
        assert_eq!(alpha(&dotted, hx, hy), 255);
        let (dx, dy) = svg_to_px(664.0, 341.0);
        assert_eq!(alpha(&plain, dx, dy), 0);
        assert_eq!(alpha(&dotted, dx, dy), 255);
        // Between the dot and the head, mid-way through the gap.
        let (gx, gy) = svg_to_px(584.0, 371.0);
        assert_eq!(alpha(&plain, gx, gy), 255);
        assert_eq!(alpha(&dotted, gx, gy), 0);
        let (bx, by) = svg_to_px(512.0, 660.0);
        let (below_x, below_y) = svg_to_px(512.0, 762.0);
        for rgba in [&plain, &dotted] {
            assert_eq!(alpha(rgba, bx, by), 255);
            assert_eq!(alpha(rgba, below_x, below_y), 0);
        }
        assert_eq!(alpha(&plain, 0, 0), 0);
        assert_eq!(alpha(&dotted, w - 1, h - 1), 0);
    }

    #[test]
    fn the_unread_icon_has_a_red_dot() {
        let (plain, w, _) = icon_rgba(false);
        let (dotted, ..) = icon_rgba(true);
        assert_eq!(plain.len(), dotted.len());
        // The dot's centre, near the top right corner.
        let r = (w as f32 * 0.24) as u32;
        let at = (((r + 1) * w + (w - r - 1)) * 4) as usize;
        assert_eq!(&dotted[at..at + 4], &[229, 72, 77, 255]);
        assert_ne!(plain[at..at + 4], dotted[at..at + 4]);
    }
}
