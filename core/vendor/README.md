# Vendored crates

## iced_wgpu 0.14.0

A copy of `iced_wgpu` 0.14.0 from crates.io with three memory changes for Kumo (patched in
through `[patch.crates-io]` in `core/Cargo.toml`); each is marked `Kumo:` in the source:

- `src/lib.rs`, `src/triangle.rs`: without MSAA (Kumo turns antialiasing off) canvas meshes are
  drawn in the render pass already open instead of ending it and opening two more. The Metal
  driver keeps ~2.5 MB per render pass in a frame; the demo floor went from 13 passes to 1
  (−32 MB).
- `src/quad.rs`: quad instance buffers start at 128 instances, not 2000 (768 KB per layer); they
  grow on demand.
- `src/image/cache.rs`: the image upload staging belts are dropped after each upload instead of
  keeping their chunks (up to 4 MB) mapped for good.

Measured on the demo floor (M2 Pro, 2880×1800 window): 153 → ~121 MB idle with these, ~111 MB
with mimalloc v2 as well. Drop the copy when upstream iced_wgpu does the same.
