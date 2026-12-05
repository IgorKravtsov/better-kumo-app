//! The tray icon: Kumo's icon with a red dot while something is unread, the count and the
//! status in its tooltip (and next to the icon in the macOS menu bar), and a menu with Open,
//! Available / Away / Focusing and Quit. Picks reach the app as `desktop::DesktopEvent`s.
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
        pub fn new() -> Option<Self> {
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

    use super::{AVAILABLE, Ordering, STATUSES, TrayState, icon_rgba, label};
    use crate::desktop::{DesktopEvent, send};

    pub struct Tray {
        icon: TrayIcon,
        statuses: Vec<CheckMenuItem>,
        shown: TrayState,
    }

    fn icon(unread: bool) -> Option<Icon> {
        let (rgba, w, h) = icon_rgba(unread);
        Icon::from_rgba(rgba, w, h).ok()
    }

    impl Tray {
        /// On the main thread, once the event loop runs.
        pub fn new() -> Option<Self> {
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
            let shown = TrayState::default();
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(shown.tooltip())
                .with_icon(icon(false)?)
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
            if (state.unread > 0) != (self.shown.unread > 0) {
                let _ = self.icon.set_icon(icon(state.unread > 0));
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
        pub fn new() -> Option<Self> {
            let (tx, mut rx) = watch::channel(TrayState::default());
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
                            state: TrayState::default(),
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
        };
        assert_eq!(
            s.tooltip(),
            format!("{} · Away · 3 unread", crate::APP_NAME)
        );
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
