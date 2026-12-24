# Optic X Studio v2.0.1

Your phone is a better camera than the $40 webcam you were about to buy. This puts it on your PC, in Discord, in OBS, anywhere that accepts a webcam. We rewrote the whole thing in Rust and dragged an entire Chromium install out behind the shed. `you're welcome`

A small dark window with a picture in it and the buttons you actually press. Phone video goes through the Windows hardware H.264 decoder, gets processed on the GPU, and lands in a DirectShow virtual camera named **OpticX Cam**.

## What it does

- **Start / Stop** the phone stream (4K, 1080p, 720p or 480p).
- **Virtual Cam** broadcast at 30 or 60 FPS, always 3840x2160 into the filter.
- Phone zoom, exposure, torch, autofocus and lens switching.
- Mirror, rotate, fit and drag-to-pan with centre snapping.
- 13 sharpening methods and the usual colour sliders, behind the `…` button.
- Pixelation and fake low quality (bad stream, soft, old camera), each on a slider, for when 4K is too much of you.
- Paste an image with `Ctrl+V` and place it on the picture: blend modes, colour adjustments, blur.
- PNG snapshots to Downloads and the clipboard, with a 3 / 5 / 10 s self-timer.
- Closes to the tray and keeps broadcasting.

## Install

Grab both files from the [latest release](../../releases/latest):

- `Optic-X-Studio-2.0.1-x64.exe`: the whole app. No installer. Run it. It is unsigned, so SmartScreen will act concerned.
- `opticx-vcam.dll`: the virtual camera filter.

## Requirements

Read this part. It saves you an issue.

- Windows 10 or 11, x64, with a GPU that decodes H.264. There is no software fallback.
- A DroidCam-compatible app serving video from your phone.
- **The phone address is hardcoded to `192.168.1.184:4747`.** Yours is different. Change `HOST` in [`src/ui/app.rs`](src/ui/app.rs) and build. `checkmate settings menus`
- For the virtual camera: the OpticX Cam filter, registered once. The `.exe` does not install it.

## The camera filter

Put the DLL where it will live forever, *then* register it from an Administrator shell:

```powershell
regsvr32 "C:\path\to\opticx-vcam.dll"
```

Building it yourself needs Visual Studio Build Tools 2022 and the Windows SDK:

```powershell
cmake -S native/opticx-vcam -B native/opticx-vcam/build -G "Visual Studio 17 2022" -A x64
cmake --build native/opticx-vcam/build --config Release
```

Details in [`native/opticx-vcam/README.md`](native/opticx-vcam/README.md). Already ran a 1.3.x build with the camera working? The filter is registered. Do nothing.

## Build

```powershell
cargo build --release          # target\release\opticx.exe
cargo test                     # needs a GPU, obviously
cargo run --release --example smoke -- <phone-ip> 30
```

The smoke test runs phone to virtual camera with no window. If it prints frames and your camera app shows black, the filter is the problem.

## Changes

See [CHANGELOG.md](CHANGELOG.md). The Electron version lives on at the [`v1.3.37`](../../tree/v1.3.37) tag, for archaeologists.
