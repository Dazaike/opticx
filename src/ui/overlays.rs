//! Pasted image layers: paste, select, move, resize and the context menu.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Id, Key, Order, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, pos2, vec2,
};
use opticx::{
    gpu::MAX_OVERLAY_EDGE,
    scene::{BlendMode, Overlay, OverlayFilters, OverlayImage},
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};

use super::{app::App, settings::Tab, stage::View, theme::*};

#[derive(Default)]
pub struct State {
    pub selected: Option<u64>,
    pub drag: Option<Drag>,
    /// Context menu position and target layer.
    pub menu: Option<(Pos2, u64)>,
    next_id: u64,
    paste_down: bool,
}

pub struct Drag {
    id: u64,
    resize: bool,
    start: Pos2,
    origin: (f32, f32, f32, f32),
}

/// Image height over width.
fn aspect(o: &Overlay) -> f32 {
    o.image.height as f32 / o.image.width.max(1) as f32
}

/// The layer's box on screen before editor zoom.
fn rect(o: &Overlay, view: View) -> Rect {
    let size = view.frame.size();
    Rect::from_min_size(
        view.frame.min + vec2(o.x * size.x, o.y * size.y),
        vec2(o.width * size.x, o.height * size.y),
    )
}

fn handle(r: Rect) -> Rect {
    Rect::from_min_max(r.max - vec2(5.0, 5.0), r.max + vec2(4.0, 4.0))
}

fn selected(app: &App) -> Option<&Overlay> {
    let id = app.editor.selected?;
    app.scene.overlays.iter().find(|o| o.id == id && o.visible)
}

pub fn get_mut(app: &mut App, id: u64) -> Option<&mut Overlay> {
    app.scene.overlays.iter_mut().find(|o| o.id == id)
}

/// Topmost visible layer under `p`.
pub fn at(app: &App, p: Pos2, view: View) -> Option<u64> {
    let p = view.unzoom(p);
    app.scene
        .overlays
        .iter()
        .rev()
        .find(|o| o.visible && rect(o, view).contains(p))
        .map(|o| o.id)
}

fn on_handle(app: &App, p: Pos2, view: View) -> bool {
    selected(app).is_some_and(|o| handle(rect(o, view)).contains(view.unzoom(p)))
}

/// Starts a move or resize if `p` is on a layer.
pub fn press(app: &mut App, p: Pos2, view: View) -> bool {
    let resize = on_handle(app, p, view);
    let Some(id) = (if resize {
        app.editor.selected
    } else {
        at(app, p, view)
    }) else {
        return false;
    };
    let Some(o) = get_mut(app, id) else {
        return false;
    };
    let origin = (o.x, o.y, o.width, o.height);
    app.editor.selected = Some(id);
    app.editor.drag = Some(Drag {
        id,
        resize,
        start: p,
        origin,
    });
    true
}

pub fn drag(app: &mut App, p: Pos2, view: View) {
    let Some(d) = &app.editor.drag else { return };
    let (id, resize, start, (x, y, width, height)) = (d.id, d.resize, d.start, d.origin);
    if p == start {
        return;
    }
    let stage = view.frame.size();
    let delta = (p - start) / (stage * view.zoom);
    let Some(o) = get_mut(app, id) else { return };
    if resize {
        // Box sizes are fractions of a non-square stage, so correct the image
        // aspect by the stage aspect to keep the box hugging the image.
        o.width = (width + delta.x).clamp(0.02, 3.0);
        o.height = (o.width * aspect(o) * (stage.x / stage.y)).clamp(0.02, 3.0);
    } else {
        o.x = (x + delta.x).clamp(-0.5, 1.5);
        o.y = (y + delta.y).clamp(-0.5, 1.5);
        o.width = width;
        o.height = height;
    }
}

pub fn cursor(app: &App, p: Pos2, view: View) -> Option<CursorIcon> {
    let resizing = app.editor.drag.as_ref().is_some_and(|d| d.resize);
    if resizing || on_handle(app, p, view) {
        Some(CursorIcon::ResizeNwSe)
    } else if app.editor.drag.is_some() || at(app, p, view).is_some() {
        Some(CursorIcon::Move)
    } else {
        None
    }
}

pub fn remove(app: &mut App, id: u64) {
    app.scene.overlays.retain(|o| o.id != id);
    app.thumbnails.remove(&id);
    if app.editor.selected == Some(id) {
        app.editor.selected = None;
    }
}

fn add(app: &mut App, overlay: Overlay) {
    app.editor.selected = Some(overlay.id);
    app.scene.overlays.push(overlay);
}

fn next_id(app: &mut App) -> u64 {
    app.editor.next_id += 1;
    app.editor.next_id
}

/// Ctrl+V pastes a clipboard image; Delete or Backspace removes the selection.
pub fn keyboard(app: &mut App, ctx: &egui::Context) {
    // egui swallows Ctrl+V when the clipboard holds only an image, so read the
    // keyboard state directly.
    let focused = ctx.input(|i| i.focused);
    // SAFETY: GetAsyncKeyState has no preconditions.
    let down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
    let paste = focused && down(i32::from(VK_CONTROL.0)) && down(i32::from(b'V'));
    if paste && !app.editor.paste_down {
        paste_image(app);
    }
    app.editor.paste_down = paste;

    if let Some(id) = app.editor.selected
        && ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
    {
        remove(app, id);
    }
}

/// Adds the clipboard image as a new layer; does nothing if there is none.
pub fn paste_image(app: &mut App) {
    let Ok(clip) = arboard::Clipboard::new().and_then(|mut c| c.get_image()) else {
        return;
    };
    let (width, height) = (clip.width as u32, clip.height as u32);
    let Some(mut image) = image::RgbaImage::from_raw(width, height, clip.bytes.into_owned()) else {
        return;
    };
    if width == 0 || height == 0 {
        return;
    }
    if width.max(height) > MAX_OVERLAY_EDGE {
        let scale = MAX_OVERLAY_EDGE as f32 / width.max(height) as f32;
        image = image::imageops::resize(
            &image,
            ((width as f32 * scale) as u32).max(1),
            ((height as f32 * scale) as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
    }
    let image = Arc::new(OverlayImage {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    });
    let width = 0.28;
    let stage_aspect = app.stage.frame.x / app.stage.frame.y.max(1.0);
    let id = next_id(app);
    let name = format!("Pasted Image {}", app.scene.overlays.len() + 1);
    let height = width * stage_aspect * (image.height as f32 / image.width as f32);
    add(
        app,
        Overlay {
            id,
            name,
            image,
            x: 0.05,
            y: 0.05,
            width,
            height,
            rotation: 0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            filters: OverlayFilters::default(),
        },
    );
}

/// Small preview of a layer's image for the sidebar list.
pub fn thumbnail<'a>(
    cache: &'a mut std::collections::HashMap<u64, TextureHandle>,
    ctx: &egui::Context,
    o: &Overlay,
) -> &'a TextureHandle {
    cache.entry(o.id).or_insert_with(|| {
        let img = &o.image;
        let scale = (48.0 / img.width.max(img.height) as f32).min(1.0);
        let (w, h) = (
            ((img.width as f32 * scale) as u32).max(1),
            ((img.height as f32 * scale) as u32).max(1),
        );
        // Nearest sampling of the source avoids copying the full image.
        let mut small = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let sy = y * img.height / h;
            for x in 0..w {
                let i = ((sy * img.width + x * img.width / w) * 4) as usize;
                small.extend_from_slice(&img.rgba[i..i + 4]);
            }
        }
        ctx.load_texture(
            format!("overlay-{}", o.id),
            ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &small),
            TextureOptions::LINEAR,
        )
    })
}

/// Outlines, corner markers and the resize handle over the preview.
pub fn paint_selection(app: &App, ui: &Ui, view: View) {
    let painter = ui.painter_at(view.frame);
    let hover = ui
        .input(|i| i.pointer.hover_pos())
        .and_then(|p| at(app, p, view));
    let zoom = |p: Pos2| view.frame.center() + (p - view.frame.center()) * view.zoom;
    let k = view.zoom;
    for o in app.scene.overlays.iter().filter(|o| o.visible) {
        let r = rect(o, view);
        let r = Rect::from_min_max(zoom(r.min), zoom(r.max));
        if app.editor.selected != Some(o.id) {
            if hover == Some(o.id) {
                painter.rect_stroke(r, 0, Stroke::new(1.0, white(0.4)), StrokeKind::Outside);
            }
            continue;
        }
        painter.rect_stroke(
            r.expand(2.0),
            0,
            Stroke::new(4.0, white(0.07)),
            StrokeKind::Outside,
        );
        painter.rect_stroke(r, 0, Stroke::new(1.0, white(0.8)), StrokeKind::Outside);
        let stroke = Stroke::new(2.0 * k, Color32::WHITE);
        let m = r.expand(3.0 * k);
        let l = 8.0 * k;
        for (corner, dx, dy) in [
            (m.left_top(), l, l),
            (m.right_top(), -l, l),
            (m.left_bottom(), l, -l),
            (m.right_bottom(), -l, -l),
        ] {
            painter.line_segment([corner, corner + vec2(dx, 0.0)], stroke);
            painter.line_segment([corner, corner + vec2(0.0, dy)], stroke);
        }
        let h = handle(rect(o, view));
        painter.rect(
            Rect::from_min_max(zoom(h.min), zoom(h.max)),
            2,
            Color32::WHITE,
            Stroke::new(1.0, WINDOW),
            StrokeKind::Inside,
        );
    }
}

#[derive(Clone, Copy)]
enum Action {
    ActualSize,
    Fit,
    Fill,
    Scale(f32),
    Rotate,
    FlipH,
    FlipV,
    Center,
    ResetTransform,
    StudioControls,
    Duplicate,
    Delete,
}

pub fn context_menu(app: &mut App, ctx: &egui::Context) {
    let Some((at, id)) = app.editor.menu else {
        return;
    };
    let Some(mut overlay) = app.scene.overlays.iter().find(|o| o.id == id).cloned() else {
        app.editor.menu = None;
        return;
    };
    let screen = ctx.content_rect();
    let backdrop = egui::Area::new(Id::unique("layer-menu-backdrop"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.allocate_exact_size(screen.size(), Sense::click_and_drag())
                .1
        })
        .inner;

    let pos = pos2(
        at.x.min(screen.right() - 252.0).max(screen.left()),
        at.y.min(screen.bottom() - 330.0).max(screen.top()),
    );
    let mut action = None;
    let menu = egui::Area::new(Id::unique("layer-menu"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(232.0);
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                ui.spacing_mut().slider_width = 110.0;
                menu_body(ui, &mut overlay, &mut action);
            });
        });
    ctx.move_to_top(menu.response.layer_id);

    // Sliders and toggles edit the copy.
    if let Some(o) = get_mut(app, id) {
        *o = overlay;
    }
    if let Some(action) = action {
        apply(app, ctx, id, action);
    } else if backdrop.clicked()
        || backdrop.secondary_clicked()
        || ctx.input(|i| i.key_pressed(Key::Escape))
    {
        app.editor.menu = None;
    }
}

/// A row of buttons; returns the action of the one pressed.
fn row(ui: &mut Ui, items: &[(&str, Action)]) -> Option<Action> {
    let mut picked = None;
    ui.horizontal(|ui| {
        for (label, action) in items {
            if ui.button(*label).clicked() {
                picked = Some(*action);
            }
        }
    });
    picked
}

fn menu_body(ui: &mut Ui, o: &mut Overlay, action: &mut Option<Action>) {
    ui.label(egui::RichText::new(&o.name).font(bold(12.0)));
    ui.separator();
    let rows: [&[(&str, Action)]; 4] = [
        &[
            ("Actual size", Action::ActualSize),
            ("Fit", Action::Fit),
            ("Fill", Action::Fill),
        ],
        &[
            ("25%", Action::Scale(0.25)),
            ("50%", Action::Scale(0.5)),
            ("75%", Action::Scale(0.75)),
            ("100%", Action::Scale(1.0)),
        ],
        &[
            ("+90°", Action::Rotate),
            ("Flip H", Action::FlipH),
            ("Flip V", Action::FlipV),
        ],
        &[
            ("Center", Action::Center),
            ("Reset angle/flip", Action::ResetTransform),
        ],
    ];
    for items in rows {
        if let Some(picked) = row(ui, items) {
            *action = Some(picked);
        }
    }
    ui.separator();
    let f = &mut o.filters;
    for (label, value, range, step) in [
        ("Brightness", &mut f.brightness, -1.0..=1.0, 0.02),
        ("Saturation", &mut f.saturation, 0.0..=2.0, 0.02),
        ("Blur", &mut f.blur, 0.0..=20.0, 0.5),
    ] {
        ui.add(egui::Slider::new(value, range).step_by(step).text(label));
    }
    if ui.link("Layer settings…").clicked() {
        *action = Some(Action::StudioControls);
    }
    ui.separator();
    if let Some(picked) = row(
        ui,
        &[("Duplicate", Action::Duplicate), ("Delete", Action::Delete)],
    ) {
        *action = Some(picked);
    }
}

fn apply(app: &mut App, ctx: &egui::Context, id: u64, action: Action) {
    let frame = app.stage.frame;
    let stage_aspect = frame.x / frame.y.max(1.0);
    let mut close = true;
    match action {
        Action::StudioControls => {
            app.editor.selected = Some(id);
            app.set_settings(ctx, Some(Tab::Layers));
        }
        Action::Duplicate => {
            let new_id = next_id(app);
            if let Some(o) = get_mut(app, id) {
                let copy = Overlay {
                    id: new_id,
                    name: format!("{} (Copy)", o.name),
                    x: o.x + 0.03,
                    y: o.y + 0.03,
                    ..o.clone()
                };
                add(app, copy);
            }
        }
        Action::Delete => remove(app, id),
        _ => {
            let Some(o) = get_mut(app, id) else { return };
            // Image aspect expressed in stage fractions.
            let ratio = stage_aspect * aspect(o);
            match action {
                Action::ActualSize => {
                    o.width = (o.image.width as f32 / frame.x).clamp(0.04, 3.0);
                    o.height = (o.image.height as f32 / frame.y).clamp(0.04, 3.0);
                }
                Action::Fit | Action::Fill => {
                    let fit = matches!(action, Action::Fit);
                    let limit = if fit { 0.85 } else { 1.0 };
                    let (mut w, mut h) = (limit, limit * ratio);
                    if (fit && h > limit) || (!fit && h < limit) {
                        h = limit;
                        w = h / ratio;
                    }
                    (o.width, o.height) = (w, h);
                    (o.x, o.y) = ((1.0 - w) / 2.0, (1.0 - h) / 2.0);
                }
                Action::Scale(w) => (o.width, o.height) = (w, w * ratio),
                Action::Center => (o.x, o.y) = ((1.0 - o.width) / 2.0, (1.0 - o.height) / 2.0),
                Action::Rotate => {
                    o.rotation = (o.rotation + 90) % 360;
                    close = false;
                }
                Action::FlipH => {
                    o.flip_h = !o.flip_h;
                    close = false;
                }
                Action::FlipV => {
                    o.flip_v = !o.flip_v;
                    close = false;
                }
                Action::ResetTransform => {
                    (o.rotation, o.flip_h, o.flip_v) = (0, false, false);
                    close = false;
                }
                _ => unreachable!("handled above"),
            }
        }
    }
    if close {
        app.editor.menu = None;
    }
}
