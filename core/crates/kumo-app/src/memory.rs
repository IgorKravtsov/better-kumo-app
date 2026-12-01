//! Memory policy. Kumo runs on mimalloc set to give freed pages back to the system at once.
//!
//! Loading a Floor decodes hundreds of MB of short-lived pictures (user uploads can be
//! 6000×4000). Measured on the same Floor (macOS, retina): the system allocator keeps ~425 MB of
//! freed large blocks resident (footprint ~580 MB, `malloc_zone_pressure_relief` doesn't help);
//! mimalloc with its default purge delay ~245 MB; with no delay ~170 MB.

/// `mi_option_purge_delay` in mimalloc.h (v2): right after `mi_option_eager_commit_delay` (14).
/// The Rust bindings don't export it.
const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;

pub fn return_freed_memory_at_once() {
    // SAFETY: sets a global mimalloc option before any thread is started.
    unsafe {
        libmimalloc_sys::mi_option_set(MI_OPTION_PURGE_DELAY, 0);
    }
}
