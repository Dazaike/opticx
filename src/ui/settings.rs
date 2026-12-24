//! The "…" panel: every setting in tabs of standard controls.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use opticx::{
    http::Request,
    scene::{BlendMode, Filters, FitMode, OverlayFilters, Transform},
};

use super::{
    app::{App, Resolution},
    overlays,
    theme::*,
};

pub const WIDTH: f32 = 310.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Camera,
    Filters,
    Transform,
    Layers,
}

/// Sharpening methods with their short descriptions, indexed by method id.
const METHODS: [(&str, &str); 13] = [
    ("Adaptive", "Balanced edges"),
    ("Soft", "Low halo"),
    ("Crisp", "Fine detail"),
    ("Clarity", "Broad detail"),
    ("Luma Detail", "No color shift"),
    ("Unsharp Mask", "Classic local contrast"),
    ("Laplacian", "Defined edges"),
    ("High Pass", "Large-scale detail"),
    ("Edge Mask", "Suppresses texture noise"),
    ("AMD FidelityFX CAS", "Contrast adaptive"),
    ("Adaptive Sharpen", "Local contrast mask"),
    ("OBS Sharpness", "Exact OBS kernel"),
    ("Standard", "Plain uniform sharpen"),
];

const SAMPLING: [&str; 4] = ["Nearest", "Bilinear", "Trilinear", "Anisotropic"];

pub fn show(app: &mut App, ui: &mut Ui) {
    let Some(tab) = app.settings else { return };
    egui::Panel::right("settings")
        .exact_size(WIDTH)
        .resizable(false)
        .frame(egui::Frame::new().fill(WINDOW).inner_margin(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (value, label) in [
                    (Tab::Camera, "Camera"),
                    (Tab::Filters, "Filters"),
                    (Tab::Transform, "Transform"),
                    (Tab::Layers, "Layers"),
                ] {
                    if ui.selectable_label(tab == value, label).clicked() {
                        app.settings = Some(value);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(icon::X).on_hover_text("Close settings").clicked() {
                        app.set_settings(ui.ctx(), None);
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| match tab {
                    Tab::Camera => camera(app, ui),
                    Tab::Filters => filters(app, ui),
                    Tab::Transform => transform(app, ui),
                    Tab::Layers => layers(app, ui),
                });
        });
}

/// A titled box, like a Win32 group box.
fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(egui::RichText::new(title).font(bold(12.0)));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    ui.add_space(4.0);
}

/// A labelled slider; double-click restores `default`.
fn slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f64,
    default: f32,
) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(76.0, 18.0),
            egui::Label::new(label).halign(egui::Align::Min),
        );
        let response = ui.add(egui::Slider::new(value, range).step_by(step));
        if response.double_clicked() || response.interact(Sense::click()).double_clicked() {
            *value = default;
            return true;
        }
        response.changed()
    })
    .inner
}

fn combo<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    current: &mut T,
    options: &[(T, String)],
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(76.0, 18.0),
            egui::Label::new(label).halign(egui::Align::Min),
        );
        let selected = options
            .iter()
            .find(|(v, _)| v == current)
            .map_or("", |(_, l)| l.as_str());
        egui::ComboBox::from_id_salt(label)
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for (value, text) in options {
                    changed |= ui.selectable_value(current, *value, text).changed();
                }
            });
    });
    changed
}

fn camera(app: &mut App, ui: &mut Ui) {
    group(ui, "Stream", |ui| {
        let mut resolution = app.resolution;
        let options = [
            (Resolution::Uhd, "4K UHD (3840x2160)".to_owned()),
            (Resolution::Fhd, "1080p (1920x1080)".to_owned()),
            (Resolution::Hd, "720p (1280x720)".to_owned()),
            (Resolution::Sd, "480p (640x480)".to_owned()),
        ];
        let switching = app.switching().is_some();
        ui.add_enabled_ui(!switching, |ui| {
            if combo(ui, "Resolution", &mut resolution, &options) {
                app.set_resolution(resolution);
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized(
                vec2(76.0, 18.0),
                egui::Label::new("Frame rate").halign(egui::Align::Min),
            );
            for fps in [30, 60] {
                if ui.radio(app.fps == fps, format!("{fps} FPS")).clicked() && app.fps != fps {
                    app.set_fps(fps);
                }
            }
        });
    });
    group(ui, "Phone camera", |ui| {
        let mut camera = app.active_camera;
        let options: Vec<_> = app.cameras.clone();
        if combo(ui, "Lens", &mut camera, &options) {
            app.active_camera = camera;
            app.request(Request::Camera(camera));
        }
        let mut zoom = app.zoom;
        if slider(ui, "Zoom", &mut zoom, 1.0..=10.0, 0.1, 1.0) {
            app.set_zoom(zoom);
        }
        if slider(ui, "Exposure", &mut app.ev, -4.0..=4.0, 1.0, 0.0) {
            app.request(Request::Ev(app.ev.round() as i32));
        }
        ui.horizontal(|ui| {
            if ui.checkbox(&mut app.torch, "Torch").changed() {
                app.request(Request::Torch);
            }
            if ui.button("Autofocus").clicked() {
                app.request(Request::Autofocus);
            }
        });
    });
    group(ui, "Snapshot", |ui| {
        ui.horizontal(|ui| {
            ui.label("Self timer");
            for (value, label) in [
                (None, "Off"),
                (Some(3), "3s"),
                (Some(5), "5s"),
                (Some(10), "10s"),
            ] {
                ui.radio_value(&mut app.active_timer, value, label);
            }
        });
        ui.checkbox(&mut app.show_grid, "Show alignment grid");
    });
}

fn filters(app: &mut App, ui: &mut Ui) {
    if ui.button("Reset all").clicked() {
        app.scene.filters = Filters::default();
    }
    let f = &mut app.scene.filters;
    group(ui, "Effects", |ui| {
        slider(ui, "Pixelation", &mut f.pixelate, 0.0..=100.0, 1.0, 0.0);
        combo(
            ui,
            "Low quality",
            &mut f.low_quality_style,
            &[
                (0, "Bad stream".to_owned()),
                (1, "Soft".to_owned()),
                (2, "Old camera".to_owned()),
            ],
        );
        slider(
            ui,
            "Quality loss",
            &mut f.low_quality,
            0.0..=100.0,
            1.0,
            0.0,
        );
    });
    group(ui, "Sharpening", |ui| {
        let options: Vec<_> = METHODS
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (i as u32, (*name).to_owned()))
            .collect();
        combo(ui, "Method", &mut f.sharpen_method, &options);
        ui.label(
            egui::RichText::new(METHODS[f.sharpen_method.min(12) as usize].1)
                .small()
                .color(MUTED),
        );
        slider(ui, "Amount", &mut f.sharpen, 0.0..=100.0, 1.0, 0.0);
        if f.sharpen_method == 11 {
            let mut passes = f.obs_sharpen_passes as f32;
            slider(ui, "OBS stacks", &mut passes, 1.0..=4.0, 1.0, 1.0);
            f.obs_sharpen_passes = passes as u32;
        }
        if f.sharpen_method == 9 {
            combo(
                ui,
                "CAS quality",
                &mut f.cas_quality,
                &[(0, "Standard".to_owned()), (1, "Diagonal".to_owned())],
            );
            slider(
                ui,
                "Halo limit",
                &mut f.cas_halo_limit,
                0.0..=100.0,
                1.0,
                100.0,
            );
        }
    });
    group(ui, "Texture sampling", |ui| {
        let options: Vec<_> = SAMPLING
            .iter()
            .enumerate()
            .map(|(i, name)| (i as u32, (*name).to_owned()))
            .collect();
        combo(ui, "Filter", &mut f.texture_filter, &options);
        ui.add_enabled_ui(f.texture_filter == 3, |ui| {
            let mut anisotropy = f.anisotropy as f32;
            slider(ui, "Anisotropy", &mut anisotropy, 1.0..=16.0, 1.0, 1.0);
            f.anisotropy = anisotropy as u32;
        });
    });
    group(ui, "Color", |ui| {
        slider(ui, "Brightness", &mut f.brightness, -1.0..=1.0, 0.02, 0.0);
        slider(ui, "Contrast", &mut f.contrast, 0.0..=2.0, 0.02, 1.0);
        slider(ui, "Saturation", &mut f.saturation, 0.0..=2.0, 0.02, 1.0);
        slider(ui, "Hue", &mut f.hue, -180.0..=180.0, 1.0, 0.0);
        slider(ui, "Gamma", &mut f.gamma, 0.2..=3.0, 0.05, 1.0);
        slider(ui, "Opacity", &mut f.opacity, 0.0..=1.0, 0.01, 1.0);
    });
}

fn transform(app: &mut App, ui: &mut Ui) {
    let t = &mut app.scene.transform;
    group(ui, "Orientation", |ui| {
        let mut rotation = t.rotation.rem_euclid(360.0).round();
        if slider(ui, "Rotation", &mut rotation, 0.0..=359.0, 1.0, 0.0) {
            t.rotation = rotation;
        }
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Rotate 90°", icon::ARROW_CLOCKWISE))
                .clicked()
            {
                t.rotation = (t.rotation + 90.0) % 360.0;
            }
            ui.checkbox(&mut t.flip_h, "Flip H");
            ui.checkbox(&mut t.flip_v, "Flip V");
        });
    });
    group(ui, "Position", |ui| {
        ui.horizontal(|ui| {
            ui.label("Fit");
            ui.radio_value(&mut t.fit_mode, FitMode::Contain, "Contain");
            ui.radio_value(&mut t.fit_mode, FitMode::Cover, "Cover");
            ui.radio_value(&mut t.fit_mode, FitMode::Stretch, "Stretch");
        });
        ui.horizontal(|ui| {
            if ui.button("Snap to center").clicked() {
                (t.offset_x, t.offset_y) = (0.0, 0.0);
            }
            if ui.button("Reset").clicked() {
                *t = Transform::default();
            }
        });
        ui.label(
            egui::RichText::new("Drag the picture to pan, double-click it to reset.")
                .small()
                .color(MUTED),
        );
    });
    let mut message = None;
    group(ui, "Settings as JSON", |ui| {
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked()
                && let Ok(text) = serde_json::to_string_pretty(t)
            {
                ui.ctx().copy_text(text);
                message = Some("Transform copied");
            }
            if ui.button("Paste").clicked() {
                let merged = arboard::Clipboard::new()
                    .and_then(|mut c| c.get_text())
                    .ok()
                    .and_then(|text| t.merged(&text));
                message = Some(match merged {
                    Some(next) => {
                        *t = next;
                        "Transform pasted"
                    }
                    None => "Ignored: invalid JSON",
                });
            }
        });
    });
    if let Some(message) = message {
        app.json_note = Some((Instant::now(), message));
        ui.ctx().request_repaint_after(Duration::from_millis(2050));
    }
    if let Some((at, message)) = app.json_note
        && at.elapsed() < Duration::from_secs(2)
    {
        ui.label(egui::RichText::new(message).small().color(MUTED));
    }
}

fn layers(app: &mut App, ui: &mut Ui) {
    if ui
        .button(format!("{} Paste image (Ctrl+V)", icon::CLIPBOARD))
        .clicked()
    {
        overlays::paste_image(app);
    }
    if app.scene.overlays.is_empty() {
        ui.label(
            egui::RichText::new(
                "No layers. Copy an image and paste it to place it on the picture.",
            )
            .color(MUTED),
        );
        return;
    }
    group(ui, "Layers", |ui| {
        let ids: Vec<u64> = app.scene.overlays.iter().rev().map(|o| o.id).collect();
        for id in ids {
            layer_row(app, ui, id);
        }
    });
    let Some(id) = app.editor.selected else {
        return;
    };
    let Some(o) = app.scene.overlays.iter_mut().find(|o| o.id == id) else {
        return;
    };
    group(ui, "Selected layer", |ui| {
        slider(ui, "Opacity", &mut o.opacity, 0.0..=1.0, 0.05, 1.0);
        combo(
            ui,
            "Blend",
            &mut o.blend,
            &[
                (BlendMode::Normal, "Normal".to_owned()),
                (BlendMode::Multiply, "Multiply".to_owned()),
                (BlendMode::Screen, "Screen".to_owned()),
                (BlendMode::Overlay, "Overlay".to_owned()),
            ],
        );
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} {}°", icon::ARROW_CLOCKWISE, o.rotation))
                .clicked()
            {
                o.rotation = (o.rotation + 90) % 360;
            }
            ui.checkbox(&mut o.flip_h, "Flip H");
            ui.checkbox(&mut o.flip_v, "Flip V");
        });
        let f = &mut o.filters;
        slider(ui, "Brightness", &mut f.brightness, -1.0..=1.0, 0.02, 0.0);
        slider(ui, "Contrast", &mut f.contrast, 0.0..=2.0, 0.02, 1.0);
        slider(ui, "Saturation", &mut f.saturation, 0.0..=2.0, 0.02, 1.0);
        slider(ui, "Hue", &mut f.hue, -180.0..=180.0, 1.0, 0.0);
        slider(ui, "Blur", &mut f.blur, 0.0..=20.0, 0.5, 0.0);
        if ui.button("Reset adjustments").clicked() {
            o.filters = OverlayFilters::default();
            (o.rotation, o.flip_h, o.flip_v) = (0, false, false);
        }
    });
}

/// Thumbnail, name, visibility and delete for one layer.
fn layer_row(app: &mut App, ui: &mut Ui, id: u64) {
    let selected = app.editor.selected == Some(id);
    let Some(o) = app.scene.overlays.iter_mut().find(|o| o.id == id) else {
        return;
    };
    let mut delete = false;
    ui.horizontal(|ui| {
        ui.checkbox(&mut o.visible, "").on_hover_text("Visible");
        let thumb = overlays::thumbnail(&mut app.thumbnails, ui.ctx(), o);
        ui.add(egui::Image::new(thumb).fit_to_exact_size(vec2(22.0, 22.0)));
        if ui.selectable_label(selected, &o.name).clicked() {
            app.editor.selected = Some(id);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = egui::Button::new(icon::TRASH).fill(Color32::TRANSPARENT);
            delete = ui.add(button).on_hover_text("Delete").clicked();
        });
    });
    if delete {
        overlays::remove(app, id);
    }
}
