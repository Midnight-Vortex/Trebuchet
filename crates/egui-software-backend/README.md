# egui_software_backend (copy in the Trebuchet tree)

A CPU renderer for egui: it rasterises egui's meshes itself, only redraws what changed and shows the picture with
softbuffer, without OpenGL or Direct3D. Trebuchet draws its window with it on computers without a graphics card
(Windows Server, virtual machines, remote sessions), see `crates/trebuchet-app/src/window.rs`.

This is a copy of [egui_software_backend 0.0.3](https://github.com/DGriffin91/egui_software_backend) by Griffin and
contributors, licensed MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). The published crate is made for egui 0.34;
Trebuchet uses egui 0.38.

## What was changed

- egui 0.36: `ahash` as a dependency of its own (egui no longer re-exports it), several texture updates per frame
  (`TexturesDelta::set`), the new `ViewportBuilder::monitor` and `ViewportCommand::SetMonitor`.
- egui 0.38: screenshots go to a `ScreenshotCallback` instead of an event, `ColorImage` pixels through `pixels()`,
  `ImageData::resolution`, `ViewportCommand::RequestPaintWhileHidden` (nothing to do: every frame is drawn), and
  `Primitive::Clear` is skipped (it clears to transparent for native content; the window buffer is opaque and Trebuchet
  draws no `Shape::Clear`).
- Window runner (`src/winit.rs`):
  - `ViewportCommand::StartDrag` and `BeginResize` move and resize the window (Trebuchet has its own title bar).
  - `ViewportCommand::Screenshot` hands the drawn picture to its callback.
  - A frame egui asks for "in n seconds" is drawn then, not at once (a clock that asked for a frame a second drew
    frames without end).
  - At most 40 frames a second (nothing else limits a window drawn by the CPU).
  - Only what changed is copied to the window (`EguiSoftwareRender::blit_changes_to_buffer`, softbuffer's
    `present_with_damage`), and nothing when the picture stayed the same. Before, every frame cleared and filled the
    whole buffer and copied the whole window. The whole window is drawn for a new buffer, when Windows declared a
    part of the window invalid (`GetUpdateRect`) and after it was moved, covered or got the focus. Only on Windows:
    elsewhere every frame is still copied as a whole.
  - Texture updates are cleared once applied (egui 0.36 checks that in debug builds).
- The renderer compares raw meshes and clips before pixel conversion. It retains one source mesh per cached
  primitive and invalidates affected entries on texture updates. Reordered layers dirty their tiles.
- Window updates copy the composited canvas over a zero background. The public overlay path still alpha blends.
- Trebuchet enables `rayon`. Small jobs run serially. Large redraws with many objects use per-tile draw lists.
- Left out: the tests, examples and the `test_render` feature (they need egui_kittest and reference pictures).
- Formatted with the rustfmt settings of this workspace.
