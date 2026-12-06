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

/// With `KUMO_MEM_LOG` set, a line a minute on stderr: the GPU memory Metal has given this
/// process (textures, buffers, the window's drawables), to tell a growing atlas from the rest.
pub fn log_gpu_memory() {
    #[cfg(target_os = "macos")]
    if std::env::var_os("KUMO_MEM_LOG").is_some() {
        std::thread::spawn(|| {
            loop {
                if let Some(bytes) = metal_allocated() {
                    eprintln!("mem: Metal allocated {} MB", bytes / 1_000_000);
                }
                std::thread::sleep(std::time::Duration::from_secs(
                    std::env::var("KUMO_MEM_EVERY")
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(60),
                ));
            }
        });
    }
}

/// `MTLDevice.currentAllocatedSize` summed over the devices (wgpu draws with one of them).
#[cfg(target_os = "macos")]
fn metal_allocated() -> Option<u64> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCopyAllDevices() -> *mut AnyObject;
    }
    // SAFETY: a +1 NSArray of MTLDevice, released below; `count`, `objectAtIndex:` and
    // `currentAllocatedSize` are plain getters.
    unsafe {
        let devices = MTLCopyAllDevices();
        if devices.is_null() {
            return None;
        }
        let count: usize = msg_send![devices, count];
        let mut total = 0u64;
        for i in 0..count {
            let device: *mut AnyObject = msg_send![devices, objectAtIndex: i];
            let size: usize = msg_send![device, currentAllocatedSize];
            total += size as u64;
        }
        let _: () = msg_send![devices, release];
        Some(total)
    }
}
