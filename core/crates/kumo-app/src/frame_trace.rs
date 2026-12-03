//! `KUMO_FRAME_TRACE=1`: once a second, on stderr, how smoothly the window was drawn: the
//! redraws and the time between them, the time spent in `update`, `view` and the map's layers
//! (and how often a cached layer was drawn again), and which messages arrived. Read once; off,
//! every call here is one load of a flag.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use web_time::Instant;

pub fn on() -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| crate::os::env("KUMO_FRAME_TRACE").is_some_and(|v| v != "0"));
    *ON
}

/// What is timed besides `update` and `view`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Span {
    Update,
    View,
    /// The map's layers, each canvas `draw`.
    Floor,
    People,
    Overhead,
    Labels,
    /// A cached layer drawn again (inside `Floor` or `Overhead`).
    FloorCache,
    OverheadCache,
}

#[derive(Default)]
struct Stat {
    n: u32,
    total: Duration,
    max: Duration,
}

struct Trace {
    since: Instant,
    last_draw: Option<Instant>,
    intervals: Vec<f32>,
    /// The animations' steps (`frame_clock`), in ms.
    steps: Vec<f32>,
    /// Your avatar's pace at each frame while it walks, in px/s.
    paces: Vec<f32>,
    spans: BTreeMap<Span, Stat>,
    messages: BTreeMap<String, u32>,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

fn with(f: impl FnOnce(&mut Trace)) {
    TRACE.with_borrow_mut(|t| {
        let now = Instant::now();
        let t = t.get_or_insert_with(|| Trace {
            since: now,
            last_draw: None,
            intervals: Vec::new(),
            steps: Vec::new(),
            paces: Vec::new(),
            spans: BTreeMap::new(),
            messages: BTreeMap::new(),
        });
        f(t);
        if now - t.since >= Duration::from_secs(1) {
            eprintln!("{}", report(t, now - t.since));
            t.since = now;
            t.intervals.clear();
            t.steps.clear();
            t.paces.clear();
            t.spans.clear();
            t.messages.clear();
        }
    });
}

/// The window is being drawn (the map's avatars are drawn on every redraw).
pub fn drawn() {
    if !on() {
        return;
    }
    let now = Instant::now();
    with(|t| {
        // A gap of more than half a second is idle time, not a slow frame.
        if let Some(last) = t.last_draw
            && now - last < Duration::from_millis(500)
        {
            t.intervals.push((now - last).as_secs_f32() * 1000.0);
        }
        t.last_draw = Some(now);
    });
}

/// An animation frame moved things on by `dt` seconds.
pub fn step(dt: f32) {
    if !on() {
        return;
    }
    with(|t| t.steps.push(dt * 1000.0));
}

/// Your avatar moved `px` world pixels in `dt` seconds on screen this frame.
pub fn walked(px: f32, dt: f32) {
    if !on() || px <= 0.0 || dt <= 0.0 {
        return;
    }
    with(|t| t.paces.push(px / dt));
}

/// Times `f` as `span`.
pub fn time<T>(span: Span, f: impl FnOnce() -> T) -> T {
    if !on() {
        return f();
    }
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    with(|t| {
        let s = t.spans.entry(span).or_default();
        s.n += 1;
        s.total += took;
        s.max = s.max.max(took);
    });
    out
}

/// A message arrived: counted by its name (and its inner one's, for `Backend(Event)` and the
/// like).
pub fn message(m: &impl std::fmt::Debug) {
    if !on() {
        return;
    }
    let name = name(m);
    with(|t| *t.messages.entry(name).or_default() += 1);
}

/// The start of a value's `Debug`: its variant and the variant inside, without formatting the
/// rest (an image's bytes, an office snapshot).
fn name(m: &impl std::fmt::Debug) -> String {
    struct Head {
        out: String,
        opened: u8,
    }
    impl std::fmt::Write for Head {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            for c in s.chars() {
                match c {
                    '(' | '{' if self.opened == 0 => {
                        self.opened = 1;
                        self.out.push('(');
                    }
                    '(' | '{' | ')' | '}' | ',' | ' ' | '"' if self.opened > 0 => {
                        if self.out.ends_with('(') {
                            self.out.pop();
                        } else {
                            self.out.push(')');
                        }
                        return Err(std::fmt::Error);
                    }
                    ' ' => return Err(std::fmt::Error),
                    c => self.out.push(c),
                }
                if self.out.len() > 40 {
                    return Err(std::fmt::Error);
                }
            }
            Ok(())
        }
    }
    let mut head = Head {
        out: String::new(),
        opened: 0,
    };
    let _ = write!(head, "{m:?}");
    head.out
}

fn percentile(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f32 * p).round() as usize;
    sorted[i]
}

/// The mean distance of `intervals` from whole multiples of `period`.
fn jitter(intervals: &[f32], period: f32) -> f32 {
    if intervals.is_empty() || period <= 0.0 {
        return 0.0;
    }
    intervals
        .iter()
        .map(|v| (v - (v / period).round().max(1.0) * period).abs())
        .sum::<f32>()
        / intervals.len() as f32
}

fn report(t: &Trace, over: Duration) -> String {
    let mut s = String::new();
    let mut iv = t.intervals.clone();
    iv.sort_by(f32::total_cmp);
    let p50 = percentile(&iv, 0.5);
    // A frame that took longer than one and a half of the usual is a visible hitch.
    let hitches = iv.iter().filter(|v| **v > p50 * 1.5).count();
    // How far the frames start from whole refreshes (taking the median for one): the wobble
    // `frame_clock` takes out of the animations.
    let wobble = jitter(&iv, p50);
    let _ = write!(
        s,
        "frames: {} in {:.2}s | interval p50 {:.1} p95 {:.1} max {:.1} ms, {} hitches, jitter {:.1} ms",
        iv.len() + usize::from(t.last_draw.is_some_and(|l| l >= t.since)),
        over.as_secs_f32(),
        p50,
        percentile(&iv, 0.95),
        iv.last().copied().unwrap_or(0.0),
        hitches,
        wobble,
    );
    if !t.steps.is_empty() {
        let _ = write!(
            s,
            " | animation steps {}, jitter {:.1} ms",
            t.steps.len(),
            jitter(&t.steps, p50)
        );
    }
    if t.paces.len() > 2 {
        // How evenly you walk: the spread of the pace from frame to frame.
        let mean = t.paces.iter().sum::<f32>() / t.paces.len() as f32;
        let var = t.paces.iter().map(|p| (p - mean).powi(2)).sum::<f32>() / t.paces.len() as f32;
        let _ = write!(
            s,
            " | walk {:.0} px/s ±{:.0}%",
            mean,
            var.sqrt() / mean * 100.0
        );
    }
    for (span, st) in &t.spans {
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        let _ = write!(
            s,
            " | {span:?} n={} avg {:.2} max {:.2} ms",
            st.n,
            ms(st.total) / st.n.max(1) as f32,
            ms(st.max),
        );
    }
    let mut msgs: Vec<_> = t.messages.iter().collect();
    msgs.sort_by(|a, b| b.1.cmp(a.1));
    s.push_str(" | msgs:");
    for (name, n) in msgs {
        let _ = write!(s, " {name}×{n}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    #[allow(dead_code)]
    enum Inner {
        SpaceChanged,
        Image(Vec<u8>),
    }

    #[derive(Debug)]
    #[allow(dead_code)]
    enum Outer {
        Frame,
        Backend(Inner),
        Loaded(String, Vec<u8>),
        Move { x: f32 },
    }

    #[test]
    fn names_stop_at_the_inner_variant() {
        assert_eq!(name(&Outer::Frame), "Frame");
        assert_eq!(
            name(&Outer::Backend(Inner::SpaceChanged)),
            "Backend(SpaceChanged)"
        );
        assert_eq!(
            name(&Outer::Backend(Inner::Image(vec![1; 10_000]))),
            "Backend(Image)"
        );
        assert_eq!(name(&Outer::Loaded("a".into(), vec![])), "Loaded");
        assert_eq!(name(&Outer::Move { x: 1.0 }), "Move");
    }

    #[test]
    fn percentiles_of_sorted_intervals() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(percentile(&v, 0.5), 3.0);
        assert_eq!(percentile(&v, 1.0), 5.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
        assert_eq!(jitter(&[8.0, 16.0, 4.0], 8.0), 4.0 / 3.0);
    }
}
