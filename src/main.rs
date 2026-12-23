#![windows_subsystem = "windows"]

mod tray;
mod ui;

use std::sync::Arc;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID, core::w};

/// The Win32 window of the eframe root viewport.
fn window_handle(cc: &eframe::CreationContext) -> Result<isize, String> {
    match cc.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(h) => Ok(h.hwnd.get()),
        other => Err(format!("unexpected window handle {other:?}")),
    }
}

fn main() -> eframe::Result {
    // SAFETY: a static, NUL-terminated string.
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("com.opticx.studio"));
    }
    let icon = image::load_from_memory(include_bytes!("../assets/opticx-icon.png"))
        .expect("bundled icon")
        .resize_exact(256, 256, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Optic X Studio")
            .with_inner_size([480.0, 500.0])
            .with_min_inner_size([420.0, 440.0])
            .with_icon(Arc::new(egui::IconData {
                width: 256,
                height: 256,
                rgba: icon.into_raw(),
            })),
        // The stage shows video pixels as composed; no dithering noise on them.
        dithering: false,
        ..Default::default()
    };
    eframe::run_native(
        "Optic X Studio",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)?))),
    )
}
