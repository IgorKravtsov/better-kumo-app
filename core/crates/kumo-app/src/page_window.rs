//! The bundled Relay's pages (Settings → Meetings, pairing) in a window of their own, as Better
//! Kumo shows them, rather than in the browser. iced owns Kumo's event loop, so the window
//! is a second Kumo process (`kumo --page-window <url>`) with the system WebView in it. Kumo
//! writes a section (`#meetings`) on its stdin to show it again; the window closes with Kumo,
//! when its stdin ends.

/// The argument that makes this process the page window.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const ARG: &str = "--page-window";

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::io::{BufRead, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::Mutex;

    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::{NewWindowResponse, WebViewBuilder};

    enum UserEvent {
        Show(String),
        Title(String),
        Quit,
    }

    static OPEN: Mutex<Option<(Child, ChildStdin)>> = Mutex::new(None);

    /// Shows `url` (its `#section`) in the page window, opening it unless it is open.
    pub fn open(url: &str) -> Result<(), String> {
        let mut open = OPEN.lock().map_err(|e| e.to_string())?;
        if let Some((child, stdin)) = open.as_mut()
            && matches!(child.try_wait(), Ok(None))
        {
            let section = url.split_once('#').map_or("", |(_, s)| s);
            if writeln!(stdin, "#{section}")
                .and_then(|()| stdin.flush())
                .is_ok()
            {
                return Ok(());
            }
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe)
            .arg(super::ARG)
            .arg(url)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        *open = Some((child, stdin));
        Ok(())
    }

    /// The page window's own process: runs until the window closes or Kumo goes.
    pub fn run(url: &str) {
        let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        #[cfg(target_os = "macos")]
        {
            // No second Kumo in the Dock: the window comes forward on its own.
            use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
            event_loop.set_activation_policy(ActivationPolicy::Accessory);
        }
        let proxy = event_loop.create_proxy();
        let stdin_proxy = event_loop.create_proxy();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let _ = stdin_proxy.send_event(UserEvent::Show(line));
            }
            let _ = stdin_proxy.send_event(UserEvent::Quit);
        });
        let window = match WindowBuilder::new()
            .with_title("Kumo")
            .with_inner_size(LogicalSize::new(880.0, 640.0))
            .with_min_inner_size(LogicalSize::new(560.0, 420.0))
            .build(&event_loop)
        {
            Ok(w) => w,
            Err(e) => {
                eprintln!("kumo: page window: {e}");
                return;
            }
        };
        let origin = origin(url);
        let webview = WebViewBuilder::new()
            .with_url(url)
            .with_document_title_changed_handler(move |title| {
                let _ = proxy.send_event(UserEvent::Title(title));
            })
            // The Relay's own pages stay here; links elsewhere open in the browser.
            .with_navigation_handler(move |to| {
                let here = origin.as_deref().is_some_and(|o| origin_of(&to) == Some(o));
                if !here && (to.starts_with("http://") || to.starts_with("https://")) {
                    let _ = open::that_detached(&to);
                }
                here
            })
            .with_new_window_req_handler(|to, _| {
                if to.starts_with("http://") || to.starts_with("https://") {
                    let _ = open::that_detached(&to);
                }
                NewWindowResponse::Deny
            })
            .build(&window);
        let webview = match webview {
            Ok(w) => w,
            Err(e) => {
                eprintln!("kumo: page window: {e}");
                return;
            }
        };
        window.set_focus();
        event_loop.run(move |event, _, flow| {
            *flow = ControlFlow::Wait;
            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                }
                | Event::UserEvent(UserEvent::Quit) => *flow = ControlFlow::Exit,
                Event::UserEvent(UserEvent::Title(title)) => window.set_title(&title),
                Event::UserEvent(UserEvent::Show(section)) => {
                    if section.len() > 1 {
                        let _ = webview.evaluate_script(&format!(
                            "window.betterKumo && window.betterKumo.show ? window.betterKumo.show({0:?}) : (location.hash = {0:?});",
                            section.trim_start_matches('#')
                        ));
                    }
                    window.set_visible(true);
                    window.set_focus();
                }
                _ => {}
            }
        });
    }

    fn origin(url: &str) -> Option<String> {
        origin_of(url).map(str::to_string)
    }

    /// `scheme://host:port` of a link.
    fn origin_of(url: &str) -> Option<&str> {
        let rest = url.split_once("://")?.1;
        let end = rest.find(['/', '#', '?']).unwrap_or(rest.len());
        Some(&url[..url.len() - rest.len() + end])
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_origin_is_scheme_host_and_port() {
            assert_eq!(
                super::origin_of("http://127.0.0.1:4000/settings#meetings"),
                Some("http://127.0.0.1:4000")
            );
            assert_eq!(
                super::origin_of("https://kumospace.com"),
                Some("https://kumospace.com")
            );
            assert_eq!(super::origin_of("about:blank"), None);
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub use native::{open, run};

/// Elsewhere the browser shows it.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn open(url: &str) -> Result<(), String> {
    crate::os::open_url(url);
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn run(_url: &str) {}
