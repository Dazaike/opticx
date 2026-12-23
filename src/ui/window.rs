//! The main window: link buttons on top, the picture, camera controls in a
//! group box and a status line.

use eframe::egui::{
    self, Align2, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use egui_phosphor::regular as icon;
use opticx::{http::Request, net::Status};

use super::{app::App, settings::Tab, stage, theme::*};

const MARGIN: f32 = 12.0;
const TOP: f32 = 32.0;
const UNDER: f32 = 24.0;
const GROUP_HEIGHT: f32 = 62.0;
const FOOTER: f32 = 18.0;
/// Phone zoom change per press of the zoom buttons.
const ZOOM_STEP: f32 = 0.5;

pub fn show(app: &mut App, ui: &mut Ui) {
    let area = ui.max_rect().shrink2(vec2(MARGIN, 10.0));
    let top = Rect::from_min_size(area.min, vec2(area.width(), TOP));
    let footer = Rect::from_min_max(pos2(area.left(), area.bottom() - FOOTER), area.max);
    let group = Rect::from_min_max(
        pos2(area.left(), footer.top() - 6.0 - GROUP_HEIGHT),
        pos2(area.right(), footer.top() - 6.0),
    );
    let under = Rect::from_min_max(
        pos2(area.left(), group.top() - 4.0 - UNDER),
        pos2(area.right(), group.top() - 4.0),
    );
    let preview = Rect::from_min_max(
        pos2(area.left(), top.bottom() + 10.0),
        pos2(area.right(), under.top() - 6.0),
    );

    top_bar(app, ui, top);
    stage::show(app, ui, preview);
    under_bar(app, ui, under);
    controls(app, ui, group);
    status_line(app, ui, footer);
}

/// A square toolbar button holding an icon or a short legend.
fn tool(ui: &mut Ui, id: &str, rect: Rect, legend: &str, size: f32, on: bool) -> Response {
    let response = ui
        .interact(rect, Id::unique(("tool", id)), Sense::click())
        .on_hover_cursor(CursorIcon::Default);
    let (fill, border) = if response.is_pointer_button_down_on() {
        (PRESSED, ACCENT)
    } else if response.hovered() {
        (HOVER, ACCENT)
    } else if on {
        (PRESSED, ACCENT)
    } else {
        (FACE, BORDER)
    };
    let fill = if ui.is_enabled() { fill } else { WINDOW };
    ui.painter()
        .rect(rect, 2, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let color = match (ui.is_enabled(), on) {
        (false, _) => BORDER,
        (true, true) => ACCENT,
        (true, false) => TEXT,
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        legend,
        sans(size),
        color,
    );
    response
}

/// Wi-Fi link and virtual camera toggles, with Start/Stop on the right.
fn top_bar(app: &mut App, ui: &mut Ui, rect: Rect) {
    let session = app.is_connected();
    let wifi = Rect::from_min_size(rect.min, vec2(40.0, TOP));
    let (legend, tip) = match &app.status {
        Status::Connected => (icon::WIFI_HIGH, format!("{} connected", app.phone_name)),
        Status::Connecting => (icon::WIFI_MEDIUM, "Connecting…".to_owned()),
        Status::Error(e) => (icon::WIFI_X, format!("Connection failed: {e}")),
        Status::Disconnected => (icon::WIFI_SLASH, "Phone over Wi-Fi: off".to_owned()),
    };
    if tool(ui, "wifi", wifi, legend, 20.0, session)
        .on_hover_text(tip)
        .clicked()
    {
        toggle_session(app);
    }

    let camera = Rect::from_min_size(pos2(wifi.right() + 8.0, rect.top()), vec2(108.0, TOP));
    let legend = format!("{}  Virtual Cam", icon::VIDEO_CAMERA);
    let tip = if app.vcam_active {
        "Stop broadcasting to Optic X Virtual Cam"
    } else {
        "Broadcast to Optic X Virtual Cam"
    };
    if tool(ui, "vcam", camera, &legend, 13.0, app.vcam_active)
        .on_hover_text(tip)
        .clicked()
    {
        app.toggle_vcam();
    }

    let stop = Rect::from_min_size(pos2(rect.right() - 62.0, rect.top()), vec2(62.0, 26.0));
    let legend = if session { "Stop" } else { "Start" };
    if ui.put(stop, egui::Button::new(legend)).clicked() {
        toggle_session(app);
    }
}

fn toggle_session(app: &mut App) {
    if app.is_connected() {
        app.disconnect();
    } else {
        app.connect();
    }
}

/// Grid and self timer on the left, editor zoom on the right.
fn under_bar(app: &mut App, ui: &mut Ui, rect: Rect) {
    let button = |x: f32, w: f32| Rect::from_min_size(pos2(x, rect.top() + 1.0), vec2(w, 22.0));
    if tool(
        ui,
        "grid",
        button(rect.left(), 28.0),
        icon::GRID_NINE,
        15.0,
        app.show_grid,
    )
    .on_hover_text("Alignment grid")
    .clicked()
    {
        app.show_grid = !app.show_grid;
    }
    let legend = match app.active_timer {
        Some(s) => format!("{} {s}s", icon::TIMER),
        None => icon::TIMER.to_owned(),
    };
    let width = if app.active_timer.is_some() {
        48.0
    } else {
        28.0
    };
    if tool(
        ui,
        "timer",
        button(rect.left() + 34.0, width),
        &legend,
        13.0,
        app.active_timer.is_some(),
    )
    .on_hover_text("Self timer: off, 3s, 5s, 10s")
    .clicked()
    {
        app.active_timer = match app.active_timer {
            None => Some(3),
            Some(3) => Some(5),
            Some(5) => Some(10),
            _ => None,
        };
    }

    let zoom = (app.stage.zoom * 100.0).round();
    if tool(
        ui,
        "view-out",
        button(rect.right() - 54.0, 24.0),
        "−",
        15.0,
        false,
    )
    .on_hover_text(format!("Shrink preview ({zoom}%)"))
    .clicked()
    {
        app.stage.zoom = (app.stage.zoom / 1.15).max(0.35);
    }
    if tool(
        ui,
        "view-in",
        button(rect.right() - 26.0, 26.0),
        "+",
        15.0,
        false,
    )
    .on_hover_text(format!("Enlarge preview ({zoom}%)"))
    .clicked()
    {
        app.stage.zoom = (app.stage.zoom * 1.15).min(4.0);
    }
}

/// The "Camera Controls" group box.
fn controls(app: &mut App, ui: &mut Ui, rect: Rect) {
    let frame = Rect::from_min_max(pos2(rect.left(), rect.top() + 8.0), rect.max);
    ui.painter()
        .rect_stroke(frame, 2, Stroke::new(1.0, GROUP), StrokeKind::Inside);
    let title = ui
        .painter()
        .layout_no_wrap("Camera Controls".to_owned(), sans(11.5), TEXT);
    let at = pos2(rect.left() + 8.0, rect.top() + 8.0 - title.size().y / 2.0);
    ui.painter().rect_filled(
        Rect::from_min_size(at, title.size()).expand2(vec2(3.0, 0.0)),
        0,
        WINDOW,
    );
    ui.painter().galley(at, title, TEXT);

    let mut x = frame.left() + 9.0;
    let y = frame.center().y - 16.0;
    // Fit seven buttons plus "…" in the narrowest window.
    let width = ((frame.width() - 18.0 - 3.0 * 10.0 - 4.0 * 4.0) / 8.0).min(36.0);
    let mut next = |gap: f32| {
        let r = Rect::from_min_size(pos2(x, y), vec2(width, 32.0));
        x += width + gap;
        r
    };

    let zoom = app.zoom;
    if tool(
        ui,
        "zoom-out",
        next(4.0),
        icon::MAGNIFYING_GLASS_MINUS,
        19.0,
        false,
    )
    .on_hover_text(format!("Phone zoom out ({zoom:.1}x)"))
    .clicked()
    {
        app.set_zoom(zoom - ZOOM_STEP);
    }
    if tool(
        ui,
        "zoom-in",
        next(10.0),
        icon::MAGNIFYING_GLASS_PLUS,
        19.0,
        false,
    )
    .on_hover_text(format!("Phone zoom in ({zoom:.1}x)"))
    .clicked()
    {
        app.set_zoom(zoom + ZOOM_STEP);
    }
    if tool(ui, "torch", next(4.0), icon::LIGHTBULB, 19.0, app.torch)
        .on_hover_text("Torch")
        .clicked()
    {
        app.torch = !app.torch;
        app.request(Request::Torch);
    }
    if tool(ui, "af", next(10.0), "AF", 13.0, false)
        .on_hover_text("Autofocus")
        .clicked()
    {
        app.request(Request::Autofocus);
    }
    if tool(
        ui,
        "flip",
        next(4.0),
        icon::FLIP_HORIZONTAL,
        19.0,
        app.scene.transform.flip_h,
    )
    .on_hover_text("Mirror picture")
    .clicked()
    {
        app.scene.transform.flip_h = !app.scene.transform.flip_h;
    }
    if tool(ui, "rotate", next(10.0), icon::ARROW_CLOCKWISE, 19.0, false)
        .on_hover_text("Rotate 90°")
        .clicked()
    {
        let t = &mut app.scene.transform;
        t.rotation = (t.rotation + 90.0) % 360.0;
    }
    let counting = app.countdown.is_some();
    if tool(ui, "snap", next(4.0), icon::FILE_PNG, 19.0, counting)
        .on_hover_text(if counting {
            "Cancel the timer"
        } else {
            "Save a snapshot (Downloads and clipboard)"
        })
        .clicked()
    {
        app.shutter_clicked();
    }

    let more = Rect::from_min_size(
        pos2(frame.right() - 9.0 - width, frame.bottom() - 9.0 - 22.0),
        vec2(width, 22.0),
    );
    if tool(ui, "more", more, "…", 14.0, app.settings.is_some())
        .on_hover_text("All settings, filters and layers")
        .clicked()
    {
        let next = if app.settings.is_some() {
            None
        } else {
            Some(Tab::Camera)
        };
        app.set_settings(ui.ctx(), next);
    }
}

/// Version, phone and battery; errors replace it.
fn status_line(app: &App, ui: &mut Ui, rect: Rect) {
    let error = app.engine.status().vcam_error.clone();
    let battery = app.battery;
    let low = battery.is_some_and(|b| b.level <= 20 && !b.charging);
    let (text, color) = if let Some(e) = error {
        (e, RED)
    } else {
        let state = match app.status {
            _ if app.switching().is_some() => "Configuring…",
            Status::Connected => "Connected",
            Status::Connecting => "Connecting…",
            Status::Error(_) => "Connection failed",
            Status::Disconnected => "Disconnected",
        };
        let mut text = format!("Optic X Studio v{}  ·  {state}", env!("CARGO_PKG_VERSION"));
        if let Some(b) = battery {
            let charging = if b.charging { " charging" } else { "" };
            text += &format!("  ·  Battery {}%{charging}", b.level);
        }
        if app.vcam_active {
            text += "  ·  Broadcasting";
        }
        (text, if low { RED } else { TEXT })
    };
    let galley = ui.painter().layout_no_wrap(text.clone(), sans(11.5), color);
    let x = (rect.center().x - galley.size().x / 2.0).max(rect.left());
    ui.painter().with_clip_rect(rect).galley(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    ui.interact(rect, Id::unique("status-line"), Sense::hover())
        .on_hover_text(text);
}
