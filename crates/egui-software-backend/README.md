# egui_software_backend (copy in the Trebuchet tree)

A CPU renderer for egui: it rasterises egui's meshes itself, only redraws what changed and shows the picture with
softbuffer, without OpenGL or Direct3D. Trebuchet draws its window with it on computers without a graphics card
(Windows Server, virtual machines, remote sessions), see `crates/trebuchet-app/src/window.rs`.

This is a copy of [egui_software_backend 0.0.3](https://github.com/DGriffin91/egui_software_backend) by Griffin and
contributors, licensed MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). The published crate is made for egui 0.34;
Trebuchet uses egui 0.36.

## What was changed

- egui 0.36: `ahash` as a dependency of its own (egui no longer re-exports it), several texture updates per frame
  (`TexturesDelta::set`), the new `ViewportBuilder::monitor` and `ViewportCommand::SetMonitor`.
- Window runner (`src/winit.rs`):
  - `ViewportCommand::StartDrag` and `BeginResize` move and resize the window (Trebuchet has its own title bar).
  - `ViewportCommand::Screenshot` answers with the drawn picture.
  - A frame egui asks for "in n seconds" is drawn then, not at once (a clock that asked for a frame a second drew
    frames without end).
  - At most 30 frames a second (nothing else limits a window drawn by the CPU).
- Left out: the tests, examples and the `test_render` feature (they need egui_kittest and reference pictures).
- Formatted with the rustfmt settings of this workspace.
