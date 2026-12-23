//! The preview: the composed picture, pan/zoom, guides and on-picture notices.

use std::time::Duration;

use eframe::{
    egui::{
        self, Align2, Color32, CursorIcon, Event, Id, PointerButton, Rect, Sense, Shape, Stroke,
        StrokeKind, Ui, Vec2, pos2, vec2,
    },
    egui_wgpu::wgpu,
};
use egui_phosphor::regular as icon;
use opticx::{gpu::Canvas, net::Status, scene::Transform, transform};

use super::{
    app::{App, TOAST_DURATION},
    overlays,
    theme::*,
};

/// Magnetic snap distance, in NDC units.
const SNAP: f32 = 0.055;
/// The picture fills the preview, exactly as it is broadcast.
const INSET: f32 = 1.0;
pub struct State {
    preview: Option<Preview>,
    /// Editor-only magnification of the stage.
    pub zoom: f32,
    /// Unsnapped offset while the camera is being dragged.
    camera_drag: Option<Vec2>,
    /// Size of the 16:9 frame in points.
    pub frame: Vec2,
}

impl Default for State {
    fn default() -> Self {
        Self {
            preview: None,
            zoom: 1.0,
            camera_drag: None,
            frame: vec2(1280.0, 720.0),
        }
    }
}

struct Preview {
    canvas: Canvas,
    ids: [egui::TextureId; 2],
}

/// Mapping between the screen and the zoomed editor frame.
#[derive(Clone, Copy)]
pub struct View {
    pub frame: Rect,
    pub zoom: f32,
}

impl View {
    /// The frame after editor zoom about its centre.
    pub fn zoomed(&self) -> Rect {
        Rect::from_center_size(self.frame.center(), self.frame.size() * self.zoom)
    }

    /// Screen position to un-zoomed frame position.
    pub fn unzoom(&self, p: egui::Pos2) -> egui::Pos2 {
        let c = self.frame.center();
        c + (p - c) / self.zoom
    }
}

fn snapped(offset: f32) -> bool {
    offset.abs() < 0.001
}

/// Draws the preview into `area`, framed like a picture box.
pub fn show(app: &mut App, ui: &mut Ui, area: Rect) {
    let room = area.shrink(1.0);
    let width = room
        .width()
        .min(room.height() * 16.0 / 9.0)
        .floor()
        .max(16.0);
    let frame = Rect::from_center_size(room.center(), vec2(width, (width * 9.0 / 16.0).floor()));
    app.stage.frame = frame.size();
    app.scene.editor_width = frame.width();

    let zoom = app.stage.zoom;
    input(app, ui, area, View { frame, zoom });
    let view = View {
        frame,
        zoom: app.stage.zoom,
    };
    let texture = compose(app, ui.ctx(), frame.size());

    ui.painter().rect_stroke(
        frame.expand(1.0),
        0,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let painter = ui.painter_at(frame);
    painter.rect_filled(frame, 0, Color32::BLACK);
    painter.image(
        texture,
        view.zoomed(),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    if app.engine.status().source.is_none() {
        no_signal(app, &painter, frame);
    } else if app.editor.selected.is_none() {
        camera_guides(app, ui, view);
    }
    if app.show_grid {
        grid(&painter, view.zoomed(), view.zoom);
    }
    overlays::paint_selection(app, ui, view);
    snap_badge(app, ui, frame);
    toast(app, ui.ctx(), &painter, frame);
    flash_and_countdown(app, ui, frame);
}

fn no_signal(app: &App, painter: &egui::Painter, frame: Rect) {
    let detail = match (app.switching(), &app.status) {
        (Some(r), _) => format!("Configuring {}…", r.name()),
        (None, Status::Disconnected) => "Press Start to use the phone camera".to_owned(),
        (None, Status::Connecting) => format!("Connecting to {}…", app.phone_name),
        (None, Status::Error(_)) => "Connection failed — retrying".to_owned(),
        (None, Status::Connected) => "Waiting for video…".to_owned(),
    };
    painter.text(
        frame.center(),
        Align2::CENTER_CENTER,
        detail,
        sans(12.5),
        Color32::from_gray(150),
    );
}

/// The saved confirmation (or failure) along the bottom of the picture.
fn toast(app: &mut App, ctx: &egui::Context, painter: &egui::Painter, frame: Rect) {
    let Some((started, result)) = &app.toast else {
        return;
    };
    let age = started.elapsed();
    if age >= TOAST_DURATION {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(TOAST_DURATION - age);
    let (color, message) = match result {
        Ok(()) => (
            GREEN,
            format!("{} Saved to Downloads and clipboard", icon::CHECK),
        ),
        Err(e) => (RED, format!("{} {e}", icon::X)),
    };
    let galley = painter.layout_no_wrap(message, sans(12.0), color);
    let size = galley.size() + vec2(20.0, 10.0);
    let rect = Rect::from_min_size(
        pos2(
            frame.center().x - size.x / 2.0,
            frame.bottom() - size.y - 8.0,
        ),
        size,
    );
    painter.rect(
        rect,
        2,
        WINDOW,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// Renders the editor composition into the preview canvas, returning the
/// texture to draw.
fn compose(app: &mut App, ctx: &egui::Context, frame: Vec2) -> egui::TextureId {
    let ppp = ctx.pixels_per_point().min(2.0);
    let (w, h) = (
        (frame.x * ppp).round().max(1.0) as u32,
        (frame.y * ppp).round().max(1.0) as u32,
    );
    let device = &app.render.device;
    let stale = app
        .stage
        .preview
        .as_ref()
        .is_none_or(|p| (p.canvas.width, p.canvas.height) != (w, h));
    if stale {
        let mut renderer = app.render.renderer.write();
        if let Some(old) = app.stage.preview.take() {
            for id in old.ids {
                renderer.free_texture(&id);
            }
        }
        let canvas = Canvas::new(device, w, h);
        let ids = [0, 1].map(|i| {
            renderer.register_native_texture(device, canvas.view(i), wgpu::FilterMode::Linear)
        });
        app.stage.preview = Some(Preview { canvas, ids });
    }
    let preview = app.stage.preview.as_ref().expect("just created");
    let source = app.engine.status().source.clone();
    let mut encoder = device.create_command_encoder(&Default::default());
    let out = app.compositor.compose(
        &mut encoder,
        &preview.canvas,
        source.as_ref(),
        &app.scene,
        INSET,
        0.0,
    );
    app.render.queue.submit([encoder.finish()]);
    preview.ids[out]
}

/// Wheel zoom, drag to pan or move overlays, double-click to reset.
fn input(app: &mut App, ui: &mut Ui, area: Rect, view: View) {
    let response = ui.interact(area, Id::unique("stage"), Sense::click_and_drag());
    let pointer = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos());

    if response.contains_pointer() {
        let steps: Vec<f32> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::MouseWheel { delta, .. } if delta.y != 0.0 => Some(delta.y),
                    _ => None,
                })
                .collect()
        });
        for step in steps {
            let factor = if step > 0.0 { 1.08 } else { 0.92 };
            app.stage.zoom = (app.stage.zoom * factor).clamp(0.35, 4.0);
        }
    }

    let (pressed, down, position) = ui.input(|i| {
        (
            i.pointer.button_pressed(PointerButton::Primary),
            i.pointer.button_down(PointerButton::Primary),
            i.pointer.latest_pos(),
        )
    });
    if pressed
        && response.contains_pointer()
        && let Some(p) = position
        && !overlays::press(app, p, view)
    {
        app.editor.selected = None;
        let t = app.scene.transform;
        app.stage.camera_drag = Some(vec2(t.offset_x, t.offset_y));
    }

    if down {
        if let Some(raw) = &mut app.stage.camera_drag {
            let delta = ui.input(|i| i.pointer.delta());
            if delta != Vec2::ZERO {
                let scale = 300.0 * app.stage.zoom.max(0.001);
                *raw += vec2(delta.x, -delta.y) / scale;
                let snap = |v: f32| if v.abs() < SNAP { 0.0 } else { v };
                app.scene.transform.offset_x = snap(raw.x);
                app.scene.transform.offset_y = snap(raw.y);
            }
        }
        if let Some(p) = position {
            overlays::drag(app, p, view);
        }
    } else {
        app.stage.camera_drag = None;
        app.editor.drag = None;
    }

    if response.double_clicked()
        && response
            .interact_pointer_pos()
            .is_some_and(|p| overlays::at(app, p, view).is_none())
    {
        app.scene.transform = Transform::default();
    }
    if response.secondary_clicked()
        && let Some(p) = response.interact_pointer_pos()
        && let Some(id) = overlays::at(app, p, view)
    {
        app.editor.selected = Some(id);
        app.editor.menu = Some((p, id));
    }

    if let Some(p) = pointer {
        let cursor = overlays::cursor(app, p, view).unwrap_or(if app.stage.camera_drag.is_some() {
            CursorIcon::Grabbing
        } else if view.frame.contains(p) {
            CursorIcon::Grab
        } else {
            CursorIcon::Default
        });
        if response.contains_pointer() || down {
            ui.ctx().set_cursor_icon(cursor);
        }
    }
}

/// The camera outline, its centred "home" outline and the snap guides.
fn camera_guides(app: &App, ui: &Ui, view: View) {
    let painter = ui.painter_at(view.frame);
    let rect = view.zoomed();
    let k = view.zoom;
    let canvas = (
        app.stage.frame.x.max(1.0) as u32,
        app.stage.frame.y.max(1.0) as u32,
    );
    let source = app
        .engine
        .status()
        .source
        .as_ref()
        .map(|s| (s.width, s.height));
    let quad = |t: &Transform| {
        transform::quad(&transform::matrix(t, source, canvas, INSET)).map(|p| {
            rect.min
                + vec2(
                    (p[0] + 1.0) / 2.0 * rect.width(),
                    (1.0 - p[1]) / 2.0 * rect.height(),
                )
        })
    };
    let t = app.scene.transform;
    let dragging = app.stage.camera_drag.is_some();
    let (snap_x, snap_y) = (snapped(t.offset_x), snapped(t.offset_y));
    let both = snap_x && snap_y;
    let moved = t.offset_x.abs() > 0.002 || t.offset_y.abs() > 0.002;

    let opacity = ui.ctx().animate_bool_with_time(
        Id::unique("center-home"),
        moved || dragging,
        if dragging { 0.0 } else { 0.2 },
    );
    if opacity > 0.0 {
        let center = quad(&Transform {
            offset_x: 0.0,
            offset_y: 0.0,
            ..t
        });
        painter.add(Shape::convex_polygon(
            center.to_vec(),
            fade(Color32::from_rgba_unmultiplied(56, 189, 248, 10), opacity),
            Stroke::NONE,
        ));
        let mut outline = center.to_vec();
        outline.push(center[0]);
        if both {
            painter.add(Shape::closed_line(
                center.to_vec(),
                Stroke::new(5.0 * k, fade(SKY, 0.25 * opacity)),
            ));
            painter.add(Shape::closed_line(
                center.to_vec(),
                Stroke::new(1.5 * k, fade(SKY, opacity)),
            ));
        } else {
            painter.extend(Shape::dashed_line(
                &outline,
                Stroke::new(1.5 * k, fade(white(0.45), opacity)),
                6.0 * k,
                4.0 * k,
            ));
        }
        let cross = Stroke::new(1.5 * k, fade(if both { SKY } else { white(0.4) }, opacity));
        let c = rect.center();
        painter.line_segment([c - vec2(10.0 * k, 0.0), c + vec2(10.0 * k, 0.0)], cross);
        painter.line_segment([c - vec2(0.0, 10.0 * k), c + vec2(0.0, 10.0 * k)], cross);
    }

    if dragging {
        let guide = |a, b| {
            painter.extend(Shape::dashed_line(
                &[a, b],
                Stroke::new(1.0 * k, SKY),
                4.0 * k,
                4.0 * k,
            ));
        };
        let c = rect.center();
        if snap_x {
            guide(pos2(c.x, rect.top()), pos2(c.x, rect.bottom()));
        }
        if snap_y {
            guide(pos2(rect.left(), c.y), pos2(rect.right(), c.y));
        }
    }

    if !dragging {
        return;
    }
    let corners = quad(&t);
    painter.add(Shape::closed_line(
        corners.to_vec(),
        Stroke::new(3.5 * k, black(0.45)),
    ));
    painter.add(Shape::closed_line(
        corners.to_vec(),
        Stroke::new(1.5 * k, Color32::WHITE),
    ));
    for p in corners {
        painter.circle(p, 3.5 * k, Color32::WHITE, Stroke::new(1.5 * k, ACCENT));
    }
}

fn snap_badge(app: &App, ui: &Ui, frame: Rect) {
    let t = app.scene.transform;
    if app.stage.camera_drag.is_none() || !snapped(t.offset_x) || !snapped(t.offset_y) {
        return;
    }
    let painter = ui.painter_at(frame);
    let glyph = painter.layout_no_wrap(icon::CROSSHAIR.to_owned(), sans(12.0), SKY);
    let label = painter.layout_no_wrap("SNAPPED TO CENTER".to_owned(), sans(11.0), SKY);
    let size = vec2(
        glyph.size().x + label.size().x + 30.0,
        label.size().y + 10.0,
    );
    let badge = Rect::from_min_size(
        pos2(frame.center().x - size.x / 2.0, frame.top() + 16.0),
        size,
    );
    painter.rect(
        badge,
        size.y / 2.0,
        black(0.7),
        Stroke::new(1.0, fade(SKY, 0.6)),
        StrokeKind::Inside,
    );
    let y = badge.center().y;
    let glyph_w = glyph.size().x;
    painter.galley(
        pos2(badge.left() + 12.0, y - glyph.size().y / 2.0),
        glyph,
        SKY,
    );
    painter.galley(
        pos2(badge.left() + 18.0 + glyph_w, y - label.size().y / 2.0),
        label,
        SKY,
    );
}

fn grid(painter: &egui::Painter, rect: Rect, k: f32) {
    let stroke = Stroke::new(k, white(0.33));
    for i in 1..3 {
        let x = rect.left() + rect.width() * i as f32 / 3.0;
        let y = rect.top() + rect.height() * i as f32 / 3.0;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], stroke);
    }
}

fn flash_and_countdown(app: &mut App, ui: &Ui, area: Rect) {
    let painter = ui.painter_at(area);
    if let Some(c) = &app.countdown {
        let remaining = c.remaining();
        if remaining > 0 {
            // Each number pops in from 135% and settles over 0.4 s.
            let t = (c.started.elapsed().as_secs_f32().fract() / 0.4).min(1.0);
            let ease = 1.0 - (1.0 - t).powi(3);
            let font = bold(128.0 * (1.35 - 0.35 * ease));
            let number = remaining.to_string();
            painter.text(
                area.center() + vec2(0.0, 4.0),
                Align2::CENTER_CENTER,
                &number,
                font.clone(),
                black(ease),
            );
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                &number,
                font,
                fade(Color32::WHITE, ease),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }
    if let Some(started) = app.flash {
        let t = started.elapsed().as_secs_f32() / 0.35;
        if t >= 1.0 {
            app.flash = None;
        } else {
            let alpha = 0.95 * (1.0 - t).powi(2);
            painter.rect_filled(area, 0, fade(Color32::WHITE, alpha));
            ui.ctx().request_repaint();
        }
    }
}
