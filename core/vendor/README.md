# Vendored crates

## iced_wgpu 0.14.0

A copy of `iced_wgpu` 0.14.0 from crates.io with four memory changes for Kumo (patched in
through `[patch.crates-io]` in `core/Cargo.toml`); each is marked `Kumo:` in the source:

- `src/lib.rs`, `src/triangle.rs`: without MSAA (Kumo turns antialiasing off) canvas meshes are
  drawn in the render pass already open instead of ending it and opening two more. The Metal
  driver keeps ~2.5 MB per render pass in a frame; the demo floor went from 13 passes to 1
  (−32 MB).
- `src/quad.rs`: quad instance buffers start at 128 instances, not 2000 (768 KB per layer); they
  grow on demand.
- `src/image/cache.rs`: the image upload staging belts are dropped after each upload instead of
  keeping their chunks (up to 4 MB) mapped for good.
- `src/image/atlas.rs`, `src/image/raster.rs`, `src/image/cache.rs`, `src/lib.rs`: the image
  atlas lets go of its trailing 16 MB layers once they have been empty for 2 s (only trailing
  ones: entries hold their layer's index), and RGBA pictures in it that went undrawn leave at
  once (upstream waits for the next new picture). iced only ever grew it: 720px camera frames
  left 6 layers (96 MB) after the cameras were gone. The frame that shrinks it waits for the
  GPU, so the old texture goes at once too, and Kumo draws once more 3 s after the cameras
  stop (`Message::VideoGone`) so an idle window gets there. Demo floor, M2: 275 → 197 MB
  after the cameras stop, back to 1 layer when nothing else sits in the upper layers.

Measured on the demo floor (M2 Pro, 2880×1800 window): 153 → ~121 MB idle with these, ~111 MB
with mimalloc v2 as well. Drop the copy when upstream iced_wgpu does the same.

## iced_winit 0.14.1

A copy of `iced_winit` 0.14.1 from crates.io (patched in the same way) with three changes, marked
`Kumo:` in the source.

`src/lib.rs`: an update can say it changed nothing on screen (`iced_winit::quiet::mark`,
Kumo's `crate::quiet`), and when every message in a batch did, no window is redrawn. iced
otherwise redraws every window after any message, and Kumo's heartbeat comes every second.
A quiet batch still rebuilds the widgets, which then lack what they learn at a redraw (a
button's hover status): it runs a redraw event through them, without drawing, or the hover
stops following the pointer.

Why it matters: while an app draws, the M4's GPU driver keeps 45 resource pools of 2 MB each
(`IOGPUMetalResourcePool`, "Owned physical footprint (unmapped) (graphics)" in `footprint`) and
lets them go about 12 seconds after the last frame; the M2 Pro's driver doesn't show them.
Redrawn every second, Kumo held them for good. Measured on the M4 (demo floor, window not
focused): 220 → 112 MB idle. Drop the copy when iced can skip redraws for messages by itself.

`src/clipboard.rs` (browser only): `window_clipboard` has no clipboard in a browser, so iced
could neither paste nor copy there. A page can read the clipboard only in a `paste` event, so
the app hands over each paste's text (`clipboard::web::set_pasted`, read once) before it lets
iced see the paste keystroke, and sets the function that writes copied text
(`clipboard::web::set_writer`, `navigator.clipboard.writeText`). Drop it when iced gets a
browser clipboard of its own.

`src/conversion.rs`: a key pressed with ⌘ (Ctrl on Windows and Linux, not with Alt: Ctrl+Alt is
AltGr on Windows) carries no text. winit gives ⌘1 the text "1" on a Mac (and Ctrl+1 on X11), and a
focused text field inserts any text it gets, so a shortcut such as the status card's ⌘1…9 also
typed its digit into the field. Not in a browser, where the page's own text events are kept.
Drop it when iced's fields ignore text sent with a shortcut modifier.

## iced_selection 0.5.0

A copy of `iced_selection` 0.5.0 from crates.io (patched in the same way) with four changes, marked
`Kumo:` in `src/text.rs` and `src/text/rich.rs`, and `src/group.rs`:

- ⌘C and ⌘A (Ctrl on Windows and Linux) are matched with `Key::to_latin`, as iced's own text
  widgets do: the typed letter on a Latin layout, the key's place on others. The crate matched only
  the typed letter, so on a Cyrillic layout, where that key types "с", selected chat text was not
  copied.
- They read the modifiers from the keystroke itself, not from the widget's memory of them, which
  misses a ⌘ pressed before the widget existed or while it was out of view.
- ⌘⇧C (Ctrl+Shift+C) is not Copy: it is Kumo's key for Chat, and would overwrite the
  clipboard with the selection.
- `group(content)` (`src/group.rs`) shares one selection among the texts inside it, as a
  browser page does: a drag that starts in one chat message goes on into those above and below,
  and ⌘C copies them all in reading order. Upstream has the same idea unfinished
  (`feat/global-selectable`).

Bumping `iced_selection` past 0.5 makes cargo skip the patch with only a warning: carry the changes
over. Drop the copy when upstream does the same.
