# Changelog

All notable changes to this project are documented here, in the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [v2.0.1] - 2026-12-23

### Added
- Pixelation filter with a 0-100 slider, under `…` → Filters → Effects.
- Low-quality filter with a Bad stream, Soft or Old camera style and a 0-100 "Quality loss" slider.
- Both affect the whole picture, including pasted layers, in the preview, virtual camera and snapshots.

## [v2.0.0] - 2026-12-23

A from-scratch Rust rewrite of v1.3.37 (`09b4e17`). The DirectShow filter and the phone protocol are unchanged.

### Added
- Rust app (egui, wgpu, Media Foundation) replacing the Electron app.
- Compact dark window: picture, camera control buttons, and a `…` panel with Camera, Filters, Transform and Layers tabs.
- Preview zoom buttons and a self-timer button on the main window.
- Prebuilt `opticx-vcam.dll` attached to the release, for manual `regsvr32` registration.
- Headless end-to-end check: `cargo run --release --example smoke`.

### Changed
- The preview shows the picture exactly as it is broadcast; the camera outline appears only while dragging.
- Snapshots are always 3840x2160, and overlays are broadcast at full 4K resolution.
- The virtual camera keeps broadcasting while you drag.
- Distributed as a single portable `.exe`.

### Fixed
- The camera opacity slider now has a visible effect.
- Moving or resizing an overlay follows the cursor when the preview is zoomed.
- The "stretch" fit mode and rotation angles other than 90° steps are kept after a restart.

### Removed
- The Electron app, its NSIS installer and the two native Node add-ons.
- The local WebSocket video bridge on port 8999.
- Unused phone controls with no UI: ISO, shutter speed, manual focus, AF mode, white balance.
