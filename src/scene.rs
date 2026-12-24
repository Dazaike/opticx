//! Editable scene state: camera filters, transform and image overlays.

use std::{path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filters {
    pub sharpen: f32,
    pub sharpen_method: u32,
    pub cas_quality: u32,
    pub cas_halo_limit: f32,
    pub obs_sharpen_passes: u32,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
    pub gamma: f32,
    pub opacity: f32,
    /// 0 nearest, 1 bilinear, 2 trilinear, 3 anisotropic.
    pub texture_filter: u32,
    pub anisotropy: u32,
    /// Effect sliders, `0..=100`, applied to the whole composed picture.
    pub pixelate: f32,
    pub low_quality: f32,
    /// 0 bad stream, 1 soft, 2 old camera.
    pub low_quality_style: u32,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            sharpen: 0.0,
            sharpen_method: 0,
            cas_quality: 0,
            cas_halo_limit: 100.0,
            obs_sharpen_passes: 1,
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
            gamma: 1.0,
            opacity: 1.0,
            texture_filter: 1,
            anisotropy: 1,
            pixelate: 0.0,
            low_quality: 0.0,
            low_quality_style: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FitMode {
    #[default]
    Contain,
    Cover,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Transform {
    /// Degrees, clockwise-positive in GL y-up space (as the WebGL renderer).
    pub rotation: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub fit_mode: FitMode,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            fit_mode: FitMode::Contain,
        }
    }
}

impl Transform {
    /// Applies a partial JSON object on top of `self`; `None` if it is not a
    /// JSON object or any field has the wrong type.
    pub fn merged(&self, json: &str) -> Option<Self> {
        let serde_json::Value::Object(patch) = serde_json::from_str(json).ok()? else {
            return None;
        };
        let mut base = serde_json::to_value(self).ok()?;
        base.as_object_mut()?.extend(patch);
        serde_json::from_value(base).ok()
    }

    fn path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join("opticx").join("transform.json"))
    }

    /// Last saved transform, or the default if missing or unreadable.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        let Ok(json) = serde_json::to_vec_pretty(self) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, json) {
            eprintln!("saving {}: {e}", path.display());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayFilters {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
    pub blur: f32,
}

impl Default for OverlayFilters {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
            blur: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
}

/// Decoded pixels of a pasted image (straight alpha RGBA8). Compared by
/// `Arc` identity in [`Overlay`].
pub struct OverlayImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PartialEq for OverlayImage {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone, PartialEq)]
pub struct Overlay {
    pub id: u64,
    pub name: String,
    pub image: Arc<OverlayImage>,
    /// Box in normalized stage coordinates (top-left origin).
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Degrees clockwise: 0, 90, 180 or 270.
    pub rotation: u32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub visible: bool,
    pub filters: OverlayFilters,
}

#[derive(Clone, Default, PartialEq)]
pub struct Scene {
    pub filters: Filters,
    pub transform: Transform,
    pub overlays: Vec<Overlay>,
    /// Width of the editor frame in UI points; overlay blur radii are in
    /// this unit (as CSS px were in the editor).
    pub editor_width: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_transform_json_merges_over_current() {
        let current = Transform {
            rotation: 90.0,
            flip_h: true,
            ..Default::default()
        };
        let merged = current
            .merged(r#"{"offsetX":0.25,"fitMode":"cover"}"#)
            .unwrap();
        assert_eq!(merged.rotation, 90.0);
        assert!(merged.flip_h);
        assert_eq!(merged.offset_x, 0.25);
        assert_eq!(merged.fit_mode, FitMode::Cover);
        assert!(current.merged("not json").is_none());
        assert!(current.merged("[1]").is_none());
        assert!(current.merged(r#"{"rotation":"x"}"#).is_none());
    }
}
