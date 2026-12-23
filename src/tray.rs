//! Tray icon, menu and close-to-tray window visibility.

use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use eframe::egui::{self, ViewportCommand};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow},
};

const SIZE: u32 = 32;
const TITLE: &str = "Optic X Studio";

pub fn hide_window(hwnd: isize) {
    // SAFETY: any HWND value is accepted; a stale one is a no-op.
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut c_void), SW_HIDE);
    }
}

/// eframe runs no frames for a hidden window, so this talks to Win32 directly.
fn show_window(hwnd: isize) {
    let hwnd = HWND(hwnd as *mut c_void);
    // SAFETY: as above.
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// The app icon with a bright green pip in the top-right corner.
fn with_broadcast_dot(base: &[u8]) -> Vec<u8> {
    let mut rgba = base.to_vec();
    let (cx, cy, radius) = (26i32, 6i32, 5i32);
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let d = (x - cx).pow(2) + (y - cy).pow(2);
            if d > radius * radius {
                continue;
            }
            let ring = d > (radius - 1) * (radius - 1);
            let i = ((y * SIZE as i32 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(if ring {
                &[80, 220, 20, 255]
            } else {
                &[64, 255, 48, 255]
            });
        }
    }
    rgba
}

pub struct Tray {
    icon: TrayIcon,
    idle: Vec<u8>,
    live: Vec<u8>,
    broadcasting: bool,
}

impl Tray {
    pub fn new(
        hwnd: isize,
        quit: Arc<AtomicBool>,
        ctx: egui::Context,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let idle = image::load_from_memory(include_bytes!("../assets/opticx-icon.png"))?
            .resize_exact(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
            .to_rgba8()
            .into_raw();
        let live = with_broadcast_dot(&idle);

        let menu = Menu::new();
        let show = MenuItem::new("Show Optic X Studio", true, None);
        let exit = MenuItem::new("Quit Optic X Studio", true, None);
        menu.append(&show)?;
        menu.append(&exit)?;

        let icon = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(idle.clone(), SIZE, SIZE)?)
            .with_tooltip(TITLE)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;

        let reveal = {
            let ctx = ctx.clone();
            move || {
                show_window(hwnd);
                ctx.request_repaint();
            }
        };
        let on_click = reveal.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                on_click();
            }
        }));
        let exit = exit.id().clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == exit {
                quit.store(true, Ordering::SeqCst);
                reveal();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                reveal();
            }
        })));

        Ok(Self {
            icon,
            idle,
            live,
            broadcasting: false,
        })
    }

    pub fn set_broadcasting(&mut self, broadcasting: bool) {
        if broadcasting == self.broadcasting {
            return;
        }
        self.broadcasting = broadcasting;
        let (rgba, tip) = if broadcasting {
            (&self.live, "Optic X Studio — Broadcasting")
        } else {
            (&self.idle, TITLE)
        };
        match Icon::from_rgba(rgba.clone(), SIZE, SIZE) {
            Ok(icon) => {
                if let Err(e) = self.icon.set_icon(Some(icon)) {
                    eprintln!("tray icon: {e}");
                }
            }
            Err(e) => eprintln!("tray icon: {e}"),
        }
        if let Err(e) = self.icon.set_tooltip(Some(tip)) {
            eprintln!("tray tooltip: {e}");
        }
    }
}
