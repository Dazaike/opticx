// WGSL port of the WebGL2 shaders (shaders.ts, nv12-encoder.ts) plus the
// overlay compositing the Electron app did with a 2D canvas.

struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> VsOut {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return VsOut(vec4f(p * 2.0 - 1.0, 0.0, 1.0), vec2f(p.x, 1.0 - p.y));
}

// ---------------------------------------------------------------- NV12 -> RGB

struct Convert {
    kr: f32,
    kb: f32,
    full_range: f32,
    pad: f32,
}
@group(0) @binding(0) var<uniform> convert: Convert;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var tex2: texture_2d<f32>;

@fragment
fn fs_convert(in: VsOut) -> @location(0) vec4f {
    var y = textureLoad(tex, vec2i(in.pos.xy), 0).r;
    var c = textureSampleLevel(tex2, samp, in.uv, 0.0).rg - vec2f(128.0 / 255.0);
    if (convert.full_range < 0.5) {
        y = (y - 16.0 / 255.0) * (255.0 / 219.0);
        c = c * (255.0 / 224.0);
    }
    let kg = 1.0 - convert.kr - convert.kb;
    let r = y + 2.0 * (1.0 - convert.kr) * c.y;
    let b = y + 2.0 * (1.0 - convert.kb) * c.x;
    let g = y - 2.0 * convert.kb * (1.0 - convert.kb) / kg * c.x
        - 2.0 * convert.kr * (1.0 - convert.kr) / kg * c.y;
    return vec4f(clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0)), 1.0);
}

// ---------------------------------------------------------------- mip blit

@fragment
fn fs_blit(in: VsOut) -> @location(0) vec4f {
    return textureSampleLevel(tex, samp, in.uv, 0.0);
}

// ---------------------------------------------------------------- OBS stacks

struct Obs {
    sharpen: f32,
}
@group(0) @binding(0) var<uniform> obs: Obs;

@fragment
fn fs_obs(in: VsOut) -> @location(0) vec4f {
    let px = vec2f(1.0) / vec2f(textureDimensions(tex));
    let uv = in.uv;
    let center = textureSampleLevel(tex, samp, uv, 0.0);
    let northwest = textureSampleLevel(tex, samp, uv + vec2f(-px.x, -px.y), 0.0);
    let north = textureSampleLevel(tex, samp, uv + vec2f(0.0, -px.y), 0.0);
    let northeast = textureSampleLevel(tex, samp, uv + vec2f(px.x, -px.y), 0.0);
    let west = textureSampleLevel(tex, samp, uv + vec2f(-px.x, 0.0), 0.0);
    let east = textureSampleLevel(tex, samp, uv + vec2f(px.x, 0.0), 0.0);
    let southwest = textureSampleLevel(tex, samp, uv + vec2f(-px.x, px.y), 0.0);
    let south = textureSampleLevel(tex, samp, uv + vec2f(0.0, px.y), 0.0);
    let southeast = textureSampleLevel(tex, samp, uv + vec2f(px.x, px.y), 0.0);
    let kernel = center * 8.0 - northwest - north - northeast - west - east - southwest - south - southeast;
    let has_edge = (distance(center.rgb, east.rgb) > 0.0 && distance(center.rgb, west.rgb) > 0.0)
        || (distance(center.rgb, north.rgb) > 0.0 && distance(center.rgb, south.rgb) > 0.0);
    if (has_edge) {
        return clamp(center + kernel * obs.sharpen, vec4f(0.0), vec4f(1.0));
    }
    return center;
}

// ---------------------------------------------------------------- camera

struct Camera {
    matrix: mat3x3f,
    size: vec2f,
    sharpen: f32,
    method: f32,
    cas_quality: f32,
    cas_halo_limit: f32,
    brightness: f32,
    contrast: f32,
    saturation: f32,
    hue: f32,
    gamma: f32,
    opacity: f32,
}
@group(0) @binding(0) var<uniform> cam: Camera;

@vertex
fn vs_camera(@builtin(vertex_index) i: u32) -> VsOut {
    var corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
        vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
    );
    let p = corners[i];
    let pos = cam.matrix * vec3f(p, 1.0);
    return VsOut(vec4f(pos.xy, 0.0, 1.0), vec2f((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5));
}

fn tap(uv: vec2f) -> vec3f {
    // Level 0 so trilinear/anisotropic sampling cannot blur the kernels away.
    return textureSampleLevel(tex, samp, uv, 0.0).rgb;
}

fn rgb_to_hsv(color: vec3f) -> vec3f {
    let k = vec4f(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    let p = mix(vec4f(color.bg, k.wz), vec4f(color.gb, k.xy), step(color.b, color.g));
    let q = mix(vec4f(p.xyw, color.r), vec4f(color.r, p.yzx), step(p.x, color.r));
    let chroma = q.x - min(q.w, q.y);
    return vec3f(
        abs(q.z + (q.w - q.y) / (6.0 * chroma + 1.0e-10)),
        chroma / (q.x + 1.0e-10),
        q.x,
    );
}

fn hsv_to_rgb(color: vec3f) -> vec3f {
    let k = vec4f(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    let p = abs(fract(color.xxx + k.xyz) * 6.0 - k.www);
    return color.z * mix(k.xxx, clamp(p - k.xxx, vec3f(0.0), vec3f(1.0)), color.y);
}

fn apply_cas(source: vec3f, uv: vec2f, px: vec2f) -> vec3f {
    let center = source * source;
    var north = tap(uv + vec2f(0.0, -px.y));
    var south = tap(uv + vec2f(0.0, px.y));
    var west = tap(uv + vec2f(-px.x, 0.0));
    var east = tap(uv + vec2f(px.x, 0.0));
    var northwest = tap(uv + vec2f(-px.x, -px.y));
    var northeast = tap(uv + vec2f(px.x, -px.y));
    var southwest = tap(uv + vec2f(-px.x, px.y));
    var southeast = tap(uv + vec2f(px.x, px.y));
    north *= north;
    south *= south;
    west *= west;
    east *= east;
    northwest *= northwest;
    northeast *= northeast;
    southwest *= southwest;
    southeast *= southeast;

    var minimum = min(min(north, south), min(min(west, east), center));
    var maximum = max(max(north, south), max(max(west, east), center));
    if (cam.cas_quality >= 0.5) {
        minimum = min(minimum, min(min(northwest, northeast), min(southwest, southeast)));
        maximum = max(maximum, max(max(northwest, northeast), max(southwest, southeast)));
    }
    let amplitude = clamp(
        min(minimum, vec3f(1.0) - maximum) / max(maximum, vec3f(1.0e-4)),
        vec3f(0.0),
        vec3f(1.0),
    );
    let strength = clamp(cam.sharpen, 0.0, 100.0) / 100.0;
    let weight = -sqrt(amplitude) * (strength / (8.0 - 3.0 * strength));
    let cas = (center + weight * (north + south + west + east)) / (vec3f(1.0) + weight * 4.0);
    let result = sqrt(clamp(cas, vec3f(0.0), vec3f(1.0)));
    let halo = vec3f(clamp(cam.cas_halo_limit, 0.0, 100.0) * 0.0025);
    return clamp(source + clamp(result - source, -halo, halo), vec3f(0.0), vec3f(1.0));
}

fn apply_obs(source: vec3f, uv: vec2f, px: vec2f) -> vec3f {
    let northwest = tap(uv + vec2f(-px.x, -px.y));
    let north = tap(uv + vec2f(0.0, -px.y));
    let northeast = tap(uv + vec2f(px.x, -px.y));
    let west = tap(uv + vec2f(-px.x, 0.0));
    let east = tap(uv + vec2f(px.x, 0.0));
    let southwest = tap(uv + vec2f(-px.x, px.y));
    let south = tap(uv + vec2f(0.0, px.y));
    let southeast = tap(uv + vec2f(px.x, px.y));
    let kernel = source * 8.0 - northwest - north - northeast - west - east - southwest - south - southeast;
    let has_edge = (distance(source, east) > 0.0 && distance(source, west) > 0.0)
        || (distance(source, north) > 0.0 && distance(source, south) > 0.0);
    let strength = clamp(cam.sharpen, 0.0, 100.0) / 100.0;
    if (has_edge) {
        return clamp(source + kernel * strength, vec3f(0.0), vec3f(1.0));
    }
    return source;
}

fn apply_adaptive(source: vec3f, uv: vec2f, px: vec2f) -> vec3f {
    let north = tap(uv + vec2f(0.0, -px.y));
    let south = tap(uv + vec2f(0.0, px.y));
    let west = tap(uv + vec2f(-px.x, 0.0));
    let east = tap(uv + vec2f(px.x, 0.0));
    let local_min = min(min(north, south), min(west, east));
    let local_max = max(max(north, south), max(west, east));
    let d = local_max - local_min;
    let protection = smoothstep(0.006, 0.08, max(max(d.r, d.g), d.b));
    let detail = source - (north + south + west + east) * 0.25;
    let amount = clamp(cam.sharpen, 0.0, 100.0) * 0.018;
    return clamp(source + detail * amount * protection, vec3f(0.0), vec3f(1.0));
}

fn apply_standard(source: vec3f, uv: vec2f, px: vec2f) -> vec3f {
    let north = tap(uv + vec2f(0.0, -px.y));
    let south = tap(uv + vec2f(0.0, px.y));
    let west = tap(uv + vec2f(-px.x, 0.0));
    let east = tap(uv + vec2f(px.x, 0.0));
    let laplacian = source * 4.0 - north - south - west - east;
    let amount = clamp(cam.sharpen, 0.0, 100.0) * 0.02;
    let delta = clamp(laplacian * amount, vec3f(-0.35), vec3f(0.35));
    return clamp(source + delta, vec3f(0.0), vec3f(1.0));
}

fn apply_sharpen(source: vec3f, uv: vec2f) -> vec3f {
    let m = cam.method;
    var method_radius = 1.25;
    var method_gain = 1.0;
    var edge_start = 0.001;
    var edge_end = 0.008;
    if (m < 1.5 && m >= 0.5) {
        method_radius = 2.0;
        method_gain = 0.65;
    } else if (m < 2.5 && m >= 1.5) {
        method_radius = 0.75;
        method_gain = 1.2;
    } else if (m < 3.5 && m >= 2.5) {
        method_radius = 2.5;
        method_gain = 0.9;
    } else if (m < 6.5 && m >= 5.5) {
        method_radius = 1.0;
        method_gain = 0.6;
    } else if (m < 7.5 && m >= 6.5) {
        method_radius = 3.25;
        method_gain = 0.8;
    } else if (m >= 7.5) {
        method_radius = 1.0;
        method_gain = 1.35;
        edge_start = 0.008;
        edge_end = 0.025;
    } else if (m < 5.5 && m >= 4.5) {
        method_radius = 1.75;
        method_gain = 1.1;
        edge_start = 0.0005;
        edge_end = 0.006;
    }

    let radius = vec2f(method_radius) / max(cam.size, vec2f(1.0));
    var blur = source * 4.0;
    blur += tap(uv + vec2f(-radius.x, -radius.y));
    blur += tap(uv + vec2f(radius.x, -radius.y));
    blur += tap(uv + vec2f(-radius.x, radius.y));
    blur += tap(uv + vec2f(radius.x, radius.y));
    blur += tap(uv + vec2f(0.0, -radius.y)) * 2.0;
    blur += tap(uv + vec2f(0.0, radius.y)) * 2.0;
    blur += tap(uv + vec2f(-radius.x, 0.0)) * 2.0;
    blur += tap(uv + vec2f(radius.x, 0.0)) * 2.0;
    blur *= 1.0 / 16.0;

    var detail = source - blur;
    if (m < 6.5 && m >= 5.5) {
        let north = tap(uv + vec2f(0.0, -radius.y));
        let south = tap(uv + vec2f(0.0, radius.y));
        let west = tap(uv + vec2f(-radius.x, 0.0));
        let east = tap(uv + vec2f(radius.x, 0.0));
        detail = source * 4.0 - north - south - west - east;
    }

    let magnitude = max(max(abs(detail.r), abs(detail.g)), abs(detail.b));
    let edge_weight = smoothstep(edge_start, edge_end, magnitude);
    let amount = clamp(cam.sharpen, 0.0, 100.0) * 0.0225 * method_gain;
    if (m < 4.5 && m >= 3.5) {
        let luma = dot(detail, vec3f(0.2126, 0.7152, 0.0722));
        return clamp(source + vec3f(luma * amount * edge_weight), vec3f(0.0), vec3f(1.0));
    }
    return clamp(source + detail * (amount * edge_weight), vec3f(0.0), vec3f(1.0));
}

@fragment
fn fs_camera(in: VsOut) -> @location(0) vec4f {
    let source = textureSample(tex, samp, in.uv);
    let px = vec2f(1.0) / max(cam.size, vec2f(1.0));
    let m = cam.method;
    var color: vec3f;
    if (m >= 11.5) {
        color = apply_standard(source.rgb, in.uv, px);
    } else if (m >= 10.5) {
        color = apply_obs(source.rgb, in.uv, px);
    } else if (m < 9.5 && m >= 8.5) {
        color = apply_cas(source.rgb, in.uv, px);
    } else if (m >= 9.5) {
        color = apply_adaptive(source.rgb, in.uv, px);
    } else {
        color = apply_sharpen(source.rgb, in.uv);
    }

    color = clamp(color + clamp(cam.brightness, -1.0, 1.0), vec3f(0.0), vec3f(1.0));
    let contrast = clamp(cam.contrast, 0.0, 2.0);
    color = clamp((color - 0.5) * contrast + 0.5, vec3f(0.0), vec3f(1.0));

    var hsv = rgb_to_hsv(color);
    hsv.x = fract(hsv.x + clamp(cam.hue, -180.0, 180.0) / 360.0);
    hsv.y = clamp(hsv.y * clamp(cam.saturation, 0.0, 2.0), 0.0, 1.0);
    color = hsv_to_rgb(hsv);

    let gamma = clamp(cam.gamma, 0.2, 3.0);
    color = pow(clamp(color, vec3f(0.0), vec3f(1.0)), vec3f(1.0 / gamma));
    return vec4f(color, source.a * clamp(cam.opacity, 0.0, 1.0));
}

// ---------------------------------------------------------------- overlays

struct Overlay {
    center: vec2f,
    size: vec2f,
    rot: vec2f,
    flip: vec2f,
    brightness: f32,
    contrast: f32,
    saturation: f32,
    hue: f32,
    opacity: f32,
    blend: u32,
}
@group(0) @binding(0) var<uniform> ov: Overlay;

fn filtered(c_in: vec3f) -> vec3f {
    let lo = vec3f(0.0);
    let hi = vec3f(1.0);
    var c = clamp(c_in * (1.0 + ov.brightness), lo, hi);
    c = clamp((c - 0.5) * ov.contrast + 0.5, lo, hi);
    let s = ov.saturation;
    c = clamp(vec3f(
        dot(c, vec3f(0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s)),
        dot(c, vec3f(0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s)),
        dot(c, vec3f(0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s)),
    ), lo, hi);
    let co = cos(ov.hue);
    let si = sin(ov.hue);
    return clamp(vec3f(
        dot(c, vec3f(0.213 + co * 0.787 - si * 0.213, 0.715 - co * 0.715 - si * 0.715, 0.072 - co * 0.072 + si * 0.928)),
        dot(c, vec3f(0.213 - co * 0.213 + si * 0.143, 0.715 + co * 0.285 + si * 0.140, 0.072 - co * 0.072 - si * 0.283)),
        dot(c, vec3f(0.213 - co * 0.213 - si * 0.787, 0.715 - co * 0.715 + si * 0.715, 0.072 + co * 0.928 + si * 0.072)),
    ), lo, hi);
}

// tex = backdrop, tex2 = overlay image (premultiplied).
@fragment
fn fs_overlay(in: VsOut) -> @location(0) vec4f {
    let back = textureLoad(tex, vec2i(in.pos.xy), 0).rgb;
    let d = in.pos.xy - ov.center;
    let local = vec2f(
        ov.rot.x * d.x + ov.rot.y * d.y,
        -ov.rot.y * d.x + ov.rot.x * d.y,
    ) * ov.flip;
    let uv = local / ov.size + 0.5;
    let texel = textureSample(tex2, samp, uv);
    if (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0)) || texel.a <= 0.0) {
        return vec4f(back, 1.0);
    }
    let cs = filtered(min(texel.rgb / texel.a, vec3f(1.0)));
    var mixed = cs;
    if (ov.blend == 1u) {
        mixed = back * cs;
    } else if (ov.blend == 2u) {
        mixed = back + cs - back * cs;
    } else if (ov.blend == 3u) {
        mixed = select(
            1.0 - 2.0 * (1.0 - cs) * (1.0 - back),
            2.0 * cs * back,
            back <= vec3f(0.5),
        );
    }
    let a = texel.a * ov.opacity;
    return vec4f(mix(back, mixed, a), 1.0);
}

// ---------------------------------------------------------------- blur

struct Blur {
    dir: vec2f,
    offset: vec2f,
    src_size: vec2f,
    sigma: f32,
    lod: f32,
}
@group(0) @binding(0) var<uniform> gauss: Blur;

@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4f {
    let p = floor(in.pos.xy) - gauss.offset;
    let radius = i32(ceil(3.0 * gauss.sigma));
    var sum = vec4f(0.0);
    var norm = 0.0;
    for (var i = -radius; i <= radius; i++) {
        let w = exp(-f32(i * i) / (2.0 * gauss.sigma * gauss.sigma));
        norm += w;
        let q = p + gauss.dir * f32(i);
        if (all(q >= vec2f(0.0)) && all(q < gauss.src_size)) {
            sum += w * textureSampleLevel(tex, samp, (q + 0.5) / gauss.src_size, gauss.lod);
        }
    }
    return sum / norm;
}

// ---------------------------------------------------------------- NV12 pack
// BT.601 limited range, four output bytes per RGBA8 texel.

fn rgb_at(x: i32, y: i32) -> vec3f {
    return textureLoad(tex, vec2i(x, y), 0).rgb;
}

fn luma(c: vec3f) -> f32 {
    return (16.0 + 65.481 * c.r + 128.553 * c.g + 24.966 * c.b) / 255.0;
}

@fragment
fn fs_pack_y(in: VsOut) -> @location(0) vec4f {
    let y = i32(in.pos.y);
    let x = i32(in.pos.x) * 4;
    return vec4f(
        luma(rgb_at(x, y)),
        luma(rgb_at(x + 1, y)),
        luma(rgb_at(x + 2, y)),
        luma(rgb_at(x + 3, y)),
    );
}

fn chroma(x: i32, y: i32) -> vec2f {
    let c = (rgb_at(x, y) + rgb_at(x + 1, y) + rgb_at(x, y + 1) + rgb_at(x + 1, y + 1)) * 0.25;
    let u = 128.0 - 37.797 * c.r - 74.203 * c.g + 112.0 * c.b;
    let v = 128.0 + 112.0 * c.r - 93.786 * c.g - 18.214 * c.b;
    return vec2f(u, v) / 255.0;
}

@fragment
fn fs_pack_uv(in: VsOut) -> @location(0) vec4f {
    let y = i32(in.pos.y) * 2;
    let x = i32(in.pos.x) * 4;
    return vec4f(chroma(x, y), chroma(x + 2, y));
}

// ---------------------------------------------------------------- effects

struct Effect {
    rows: f32,
    amount: f32,
    style: f32,
    seed: f32,
}
@group(0) @binding(0) var<uniform> fx: Effect;

// Square cells, `fx.rows` of them down the picture.
fn grid() -> vec2f {
    let size = vec2f(textureDimensions(tex));
    return vec2f(fx.rows * size.x / size.y, fx.rows);
}

// Mean of one grid cell from an n x n spread of bilinear taps.
fn cell_mean(cell: vec2f, cells: vec2f, n: i32) -> vec3f {
    var sum = vec3f(0.0);
    for (var y = 0; y < n; y++) {
        for (var x = 0; x < n; x++) {
            let uv = (cell + (vec2f(f32(x), f32(y)) + 0.5) / f32(n)) / cells;
            sum += textureSampleLevel(tex, samp, uv, 0.0).rgb;
        }
    }
    return sum / f32(n * n);
}

fn grey(c: vec3f) -> f32 {
    return dot(c, vec3f(0.299, 0.587, 0.114));
}

fn hash(p: vec3f) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.zyx + 31.32);
    return fract((q.x + q.y) * q.z);
}

fn banded(c: vec3f, levels: f32) -> vec3f {
    return round(clamp(c, vec3f(0.0), vec3f(1.0)) * levels) / levels;
}

@fragment
fn fs_pixelate(in: VsOut) -> @location(0) vec4f {
    let g = grid();
    return vec4f(cell_mean(floor(in.uv * g), g, 4), 1.0);
}

@fragment
fn fs_low_quality(in: VsOut) -> @location(0) vec4f {
    let g = grid();
    let cell = floor(in.uv * g);
    if (fx.style < 0.5) {
        // Bad stream: detail quantised per 8x8 block, smeared chroma, banding.
        let pixel = cell_mean(cell, g, 2);
        let block = cell_mean(floor(cell / 8.0), g / 8.0, 4);
        let quant = mix(1.0 / 255.0, 0.25, fx.amount);
        let y = grey(block) + round((grey(pixel) - grey(block)) / quant) * quant;
        let chroma = mix(pixel - vec3f(grey(pixel)), block - vec3f(grey(block)), fx.amount);
        return vec4f(banded(vec3f(y) + chroma, mix(255.0, 16.0, fx.amount)), 1.0);
    }
    // Soft and Old camera: smooth upscale of the low-resolution grid.
    let p = in.uv * g - 0.5;
    let i = floor(p);
    let f = p - i;
    var color = mix(
        mix(cell_mean(i, g, 2), cell_mean(i + vec2f(1.0, 0.0), g, 2), f.x),
        mix(cell_mean(i + vec2f(0.0, 1.0), g, 2), cell_mean(i + vec2f(1.0, 1.0), g, 2), f.x),
        f.y,
    );
    if (fx.style >= 1.5) {
        color = mix(color, vec3f(grey(color)), 0.5 * fx.amount);
        color = color * (1.0 - 0.12 * fx.amount) + 0.06 * fx.amount;
        color += (hash(vec3f(cell, fx.seed)) - 0.5) * 0.25 * fx.amount;
        color = banded(color, mix(255.0, 24.0, fx.amount));
    }
    return vec4f(color, 1.0);
}
