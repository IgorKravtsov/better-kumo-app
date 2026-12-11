//! libwebrtc's macOS audio module builds its 48 kHz → device-rate converter when playout starts
//! and refuses a later format change whenever the output's channel count differs from the
//! microphone's (mono here), so voices play at the wrong pitch until playout restarts.
//!
//! Every output device is watched, not only the one playing: libwebrtc's device names and ids
//! do not map onto CoreAudio's reliably, and a needless restart costs a moment of audio.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// (nominal rate in Hz, output channels) by CoreAudio device id.
pub type Formats = BTreeMap<u32, (u32, u32)>;
/// One reading: `None` for a device listed whose format could not be read.
pub type Reading = BTreeMap<u32, Option<(u32, u32)>>;

/// At most one restart this often: a virtual device or a player flapping between rates would
/// otherwise cut the call's audio every few seconds.
const SPACING: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct OutputWatch {
    /// Every device's format as of the last restart (or as first seen). A device missing from a
    /// reading is kept, so one coming back in another format counts as changed.
    known: Option<Formats>,
    last: Option<Formats>,
    /// A known device changed format since the last restart. Only a restart clears it:
    /// libwebrtc does take a change to a mono output (a Bluetooth headset's call profile), so a
    /// format that comes and goes again leaves a converter built for the passing one.
    changed: bool,
    /// The first reading failed (wholly or for some device): the format playout started with
    /// is unknown, so the first settled reading restarts it once to be sure.
    doubt: bool,
    restarted: Option<Instant>,
    skipped: u32,
}

/// Readings left out in a row for a known device that could not be read; after that the
/// device is left out instead, or one half-removed device would hide every other's change.
const SKIPS: u32 = 5;

impl OutputWatch {
    /// True: restart playout now. A restart waits for a reading seen twice in a row: a Bluetooth
    /// headset changing profile goes through several formats in a second or two.
    /// `None`: the devices could not be listed.
    pub fn sample(&mut self, now: Instant, reading: Option<Reading>) -> bool {
        let Some(reading) = reading else {
            self.doubt |= self.known.is_none();
            return false;
        };
        let Some(known) = &mut self.known else {
            self.changed = self.doubt || reading.values().any(Option::is_none);
            let formats: Formats = reading
                .into_iter()
                .filter_map(|(id, f)| Some((id, f?)))
                .collect();
            self.last = Some(formats.clone());
            self.known = Some(formats);
            return false;
        };
        // A known device that could not be read (often mid-change) leaves this reading out.
        if reading
            .iter()
            .any(|(id, f)| f.is_none() && known.contains_key(id))
        {
            self.skipped += 1;
            if self.skipped <= SKIPS {
                return false;
            }
        } else {
            self.skipped = 0;
        }
        let formats: Formats = reading
            .into_iter()
            .filter_map(|(id, f)| Some((id, f?)))
            .collect();
        self.changed |= formats
            .iter()
            .any(|(id, f)| known.get(id).is_some_and(|was| was != f));
        let settled = self.last.as_ref() == Some(&formats);
        self.last = Some(formats.clone());
        if !self.changed {
            known.extend(formats);
            return false;
        }
        let spaced = self
            .restarted
            .is_none_or(|t| now.saturating_duration_since(t) >= SPACING);
        if !settled || !spaced {
            return false;
        }
        known.extend(formats);
        self.changed = false;
        self.restarted = Some(now);
        true
    }
}

/// `None` where the devices could not be listed (or there is no CoreAudio).
pub fn read() -> Option<Reading> {
    #[cfg(target_os = "macos")]
    return coreaudio::reading();
    #[cfg(not(target_os = "macos"))]
    None
}

#[cfg(target_os = "macos")]
mod coreaudio {
    use super::Reading;
    use std::ffi::c_void;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyDataSize(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
        ) -> i32;
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
    }

    const fn fourcc(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }
    const SYSTEM_OBJECT: u32 = 1;
    const DEVICES: u32 = fourcc(b"dev#");
    const NOMINAL_RATE: u32 = fourcc(b"nsrt");
    const STREAM_CONFIGURATION: u32 = fourcc(b"slay");
    const GLOBAL: u32 = fourcc(b"glob");
    const OUTPUT: u32 = fourcc(b"outp");

    /// The property's bytes, in u64s so an `AudioBufferList` inside is aligned.
    fn property(object: u32, selector: u32, scope: u32) -> Option<(Vec<u64>, usize)> {
        let address = Address {
            selector,
            scope,
            element: 0,
        };
        let mut size = 0u32;
        // SAFETY: a valid address and out-pointer; CoreAudio writes only `size`.
        let status = unsafe {
            AudioObjectGetPropertyDataSize(object, &address, 0, std::ptr::null(), &mut size)
        };
        if status != 0 || size == 0 {
            return None;
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: `data` holds at least `size` bytes.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                &address,
                0,
                std::ptr::null(),
                &mut size,
                data.as_mut_ptr().cast(),
            )
        };
        (status == 0).then_some((data, size as usize))
    }

    fn bytes(data: &[u64], len: usize) -> &[u8] {
        // SAFETY: plain bytes of an owned buffer, `len` within it.
        unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), len.min(data.len() * 8)) }
    }

    fn u32_at(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }

    /// The sum over the `AudioBufferList`: u32 count, padding, then 16-byte buffers whose
    /// first u32 is their channel count.
    fn output_channels(device: u32) -> Option<u32> {
        let (data, len) = property(device, STREAM_CONFIGURATION, OUTPUT)?;
        let b = bytes(&data, len);
        let n = u32_at(b, 0)? as usize;
        (0..n).map(|i| u32_at(b, 8 + i * 16)).sum()
    }

    fn nominal_rate(device: u32) -> Option<u32> {
        let (data, len) = property(device, NOMINAL_RATE, GLOBAL)?;
        let b = bytes(&data, len);
        let rate = f64::from_ne_bytes(b.get(..8)?.try_into().ok()?);
        Some(rate.round() as u32)
    }

    pub fn reading() -> Option<Reading> {
        let (data, len) = property(SYSTEM_OBJECT, DEVICES, GLOBAL)?;
        let b = bytes(&data, len);
        Some(
            (0..len / 4)
                .filter_map(|i| u32_at(b, i * 4))
                .filter_map(|device| match output_channels(device) {
                    Some(0) => None,
                    Some(channels) => Some((device, nominal_rate(device).map(|r| (r, channels)))),
                    None => Some((device, None)),
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(list: &[(u32, u32, u32)]) -> Reading {
        list.iter().map(|&(id, r, c)| (id, Some((r, c)))).collect()
    }

    /// Feeds the readings a second apart from `t`; the verdicts.
    fn run(w: &mut OutputWatch, t: Instant, readings: &[Reading]) -> Vec<bool> {
        readings
            .iter()
            .enumerate()
            .map(|(k, r)| w.sample(t + Duration::from_secs(k as u64), Some(r.clone())))
            .collect()
    }

    #[test]
    fn a_format_change_restarts_once_it_holds() {
        let a = f(&[(1, 48_000, 2)]);
        let b = f(&[(1, 44_100, 2)]);
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            Instant::now(),
            &[a.clone(), a, b.clone(), b.clone(), b],
        );
        assert_eq!(v, [false, false, false, true, false]);
    }

    #[test]
    fn a_channel_change_counts_too() {
        let mut w = OutputWatch::default();
        let a = f(&[(7, 16_000, 1)]);
        let b = f(&[(7, 48_000, 2)]);
        assert_eq!(
            run(&mut w, Instant::now(), &[a, b.clone(), b]),
            [false, false, true]
        );
    }

    #[test]
    fn a_format_that_comes_and_goes_restarts_too() {
        let a = f(&[(1, 48_000, 2)]);
        let mono = f(&[(1, 24_000, 1)]);
        let mut w = OutputWatch::default();
        let v = run(&mut w, Instant::now(), &[a.clone(), mono, a.clone(), a]);
        assert_eq!(v, [false, false, false, true]);
    }

    #[test]
    fn a_changing_format_restarts_once_it_settles() {
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            Instant::now(),
            &[
                f(&[(1, 48_000, 2)]),
                f(&[(1, 24_000, 1)]),
                f(&[(1, 16_000, 1)]),
                f(&[(1, 16_000, 1)]),
            ],
        );
        assert_eq!(v, [false, false, false, true]);
    }

    #[test]
    fn devices_coming_and_going_do_not_restart_unless_back_changed() {
        let one = f(&[(1, 48_000, 2)]);
        let both = f(&[(1, 48_000, 2), (2, 44_100, 2)]);
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            Instant::now(),
            &[one.clone(), both.clone(), both, one.clone(), one],
        );
        assert_eq!(v, [false; 5]);
        let back = f(&[(1, 48_000, 2), (2, 96_000, 2)]);
        let v = run(&mut w, Instant::now(), &[back.clone(), back]);
        assert_eq!(
            v,
            [false, true],
            "device 2 left at 44.1 and came back at 96"
        );
    }

    #[test]
    fn a_failed_read_does_not_hide_a_change() {
        let a = f(&[(1, 48_000, 2)]);
        let b = f(&[(1, 44_100, 2)]);
        let unread = Reading::from([(1, None)]);
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            Instant::now(),
            &[a.clone(), b.clone(), unread.clone(), b.clone()],
        );
        assert_eq!(v, [false, false, false, true]);
        let mut w = OutputWatch::default();
        let v = run(&mut w, Instant::now(), &[a, unread, b.clone(), b]);
        assert_eq!(v, [false, false, false, true]);
    }

    #[test]
    fn restarts_are_spaced() {
        let t = Instant::now();
        let a = f(&[(1, 48_000, 2)]);
        let b = f(&[(1, 44_100, 2)]);
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            t,
            &[
                a.clone(),
                b.clone(),
                b.clone(),
                a.clone(),
                a.clone(),
                a.clone(),
            ],
        );
        assert_eq!(
            v,
            [false, false, true, false, false, false],
            "flapping back: held"
        );
        assert!(
            w.sample(t + SPACING + Duration::from_secs(2), Some(a)),
            "and done once spaced"
        );
    }

    #[test]
    fn a_failed_first_read_restarts_once_settled() {
        let a = f(&[(1, 44_100, 2)]);
        let t = Instant::now();
        let mut w = OutputWatch::default();
        assert!(!w.sample(t, None));
        let v = run(&mut w, t, &[a.clone(), a.clone(), a.clone()]);
        assert_eq!(v, [false, true, false]);
        let mut w = OutputWatch::default();
        let v = run(
            &mut w,
            t,
            &[Reading::from([(1, None)]), a.clone(), a.clone(), a],
        );
        assert_eq!(v, [false, false, true, false]);
    }

    #[test]
    fn a_device_that_stays_unreadable_does_not_hide_the_others() {
        let mut w = OutputWatch::default();
        let mut v = run(
            &mut w,
            Instant::now(),
            &[f(&[(1, 48_000, 2), (2, 48_000, 2)])],
        );
        let changed = Reading::from([(1, None), (2, Some((44_100, 2)))]);
        v.extend(run(&mut w, Instant::now(), &vec![changed; 7]));
        assert_eq!(v.iter().filter(|r| **r).count(), 1, "{v:?}");
    }
}
