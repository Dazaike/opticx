export interface CameraInfo {
  activeCamera: number;
  cameras: Array<{ id: number; name: string }>;
  zoomMin: number;
  zoomMax: number;
  currentZoom: number;
  evMin: number;
  evMax: number;
  currentEv: number;
  torch: boolean;
  afMode: number;
}

export interface BatteryInfo {
  level: number;
  state: number;
  charging: boolean;
}

export interface StreamConfig {
  host: string;
  port: number;
  width: number;
  height: number;
  format: 'avc' | 'hevc' | 'jpg';
  fps?: number;
}

export type SharpenMethod = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12;
export type CasQuality = 0 | 1;
export type TextureFilterMode = 0 | 1 | 2 | 3; // 0 Nearest, 1 Bilinear, 2 Trilinear, 3 Anisotropic


export interface FilterSettings {
  sharpen: number;     // 0 - 100 (default: 0)
  sharpenMethod: SharpenMethod;
  casQuality: CasQuality; // Standard five-tap or diagonal-aware
  casHaloLimit: number;  // 0 - 100 (default: 100)
  obsSharpenPasses: number; // 1 - 4 (default: 1)
  brightness: number;  // -1.0 - 1.0 (default: 0.0)
  contrast: number;    // 0.0 - 2.0 (default: 1.0)
  saturation: number;  // 0.0 - 2.0 (default: 1.0)
  hue: number;         // -180 - 180 (degrees, default: 0)
  gamma: number;       // 0.2 - 3.0 (default: 1.0)
  opacity: number;     // 0.0 - 1.0 (default: 1.0)
  textureFilter: TextureFilterMode; // GPU sampling mode for the source video texture (default: 1)
  anisotropy: number;  // 1 - 16, active only when textureFilter is Anisotropic (default: 1)
}

export interface TransformSettings {
  rotation: number;    // 0, 90, 180, 270 degrees
  flipH: boolean;
  flipV: boolean;
  scaleX: number;
  scaleY: number;
  offsetX: number;     // normalized [-1, 1]
  offsetY: number;     // normalized [-1, 1]
  fitMode: 'contain' | 'cover' | 'stretch' | 'original';
}

export interface OverlayFilters {
  brightness: number;  // -1.0 - 1.0 (default: 0.0)
  contrast: number;    // 0.0 - 2.0 (default: 1.0)
  saturation: number;  // 0.0 - 2.0 (default: 1.0)
  hue: number;         // -180 - 180 (degrees, default: 0)
  blur?: number;       // 0 - 20 (px, default: 0)
}

export const DEFAULT_OVERLAY_FILTERS: OverlayFilters = {
  brightness: 0.0,
  contrast: 1.0,
  saturation: 1.0,
  hue: 0,
  blur: 0
};

export interface OverlayItem {
  id: string;
  name: string;
  imageDataUrl: string;
  x: number;          // normalized [0, 1]
  y: number;          // normalized [0, 1]
  width: number;      // normalized [0, 1]
  height: number;     // normalized [0, 1]
  rotation?: number;  // 0, 90, 180, 270 (degrees)
  flipH?: boolean;
  flipV?: boolean;
  opacity: number;    // 0.0 - 1.0
  blendMode: 'normal' | 'multiply' | 'screen' | 'overlay';
  visible: boolean;
  filters: OverlayFilters;
}
