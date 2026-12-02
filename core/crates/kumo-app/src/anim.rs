//! Motion, after T3 Code: surfaces that slide or pop in use its "drawer" curve,
//! `cubic-bezier(0.32, 0.72, 0, 1)`, over ~200 ms.

use std::time::Duration;

use web_time::Instant;

use iced::animation::{Animation, Easing};

pub const QUICK: Duration = Duration::from_millis(180);
pub const PANEL: Duration = Duration::from_millis(240);
/// A switch's knob and colour.
pub const SWITCH: Duration = Duration::from_millis(150);
/// Hover colours fading in and out.
pub const HOVER: Duration = Duration::from_millis(120);

/// CSS `cubic-bezier(0.32, 0.72, 0, 1)`.
pub fn drawer(t: f32) -> f32 {
    cubic_bezier(0.32, 0.72, 0.0, 1.0, t)
}

/// A CSS cubic Bézier timing function: solve x(s) = t, return y(s).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let bez = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    let dbez = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
    };
    let mut s = t;
    for _ in 0..8 {
        let err = bez(x1, x2, s) - t;
        let d = dbez(x1, x2, s);
        if err.abs() < 1e-5 || d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    bez(y1, y2, s)
}

/// An on/off animation with the drawer curve.
pub fn toggle(initial: bool, duration: Duration) -> Animation<bool> {
    Animation::new(initial)
        .easing(Easing::Custom(drawer))
        .duration(duration)
}

/// 0 → 1 progress of an on/off animation.
pub fn progress(a: &Animation<bool>, now: Instant) -> f32 {
    a.interpolate(0.0, 1.0, now)
}

/// As [`progress`], but at its end at once when the system asks for less motion.
pub fn gentle(a: &Animation<bool>, now: Instant) -> f32 {
    if reduced() {
        f32::from(u8::from(a.value()))
    } else {
        progress(a, now)
    }
}

/// Whether the system asks for less motion (macOS: Reduce motion; GNOME: animations off),
/// read once: Settings' transitions ([`gentle`]) then jump to their end.
pub fn reduced() -> bool {
    static REDUCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REDUCED.get_or_init(system_reduces_motion)
}

#[cfg(target_os = "macos")]
fn system_reduces_motion() -> bool {
    crate::macos::reduce_motion()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_reduces_motion() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "false")
}

#[cfg(not(unix))]
fn system_reduces_motion() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawer_curve_is_monotonic_and_front_loaded() {
        assert!(drawer(0.0).abs() < 1e-4);
        assert!((drawer(1.0) - 1.0).abs() < 1e-4);
        assert!(
            drawer(0.25) > 0.6,
            "decelerating: most of the move happens early"
        );
        let mut last = 0.0;
        for i in 1..=20 {
            let v = drawer(i as f32 / 20.0);
            assert!(v >= last - 1e-4);
            last = v;
        }
    }
}
