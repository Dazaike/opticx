export const vertexShaderSource = `#version 300 es
in vec2 a_position;
in vec2 a_texCoord;

uniform mat3 u_matrix;

out vec2 v_texCoord;

void main() {
    // Apply affine transform matrix
    vec3 pos = u_matrix * vec3(a_position, 1.0);
    gl_Position = vec4(pos.xy, 0.0, 1.0);
    v_texCoord = a_texCoord;
}
`;

export const fragmentShaderSource = `#version 300 es
precision highp float;

in vec2 v_texCoord;
uniform sampler2D u_image;
uniform vec2 u_textureSize;

// Post-processing parameters. Values are clamped in the shader so stale UI
// state or programmatic callers cannot produce invalid output.
uniform float u_sharpen;      // 0.0 to 100.0
uniform float u_sharpenMethod;
uniform float u_casQuality;
uniform float u_casHaloLimit;
uniform float u_brightness;   // -1.0 to 1.0
uniform float u_contrast;     // 0.0 to 2.0
uniform float u_saturation;   // 0.0 to 2.0
uniform float u_hue;          // -180.0 to 180.0, degrees
uniform float u_gamma;        // 0.2 to 3.0
uniform float u_opacity;      // 0.0 to 1.0

out vec4 fragColor;


vec3 rgbToHsv(vec3 color) {
    vec4 K = vec4(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    vec4 p = mix(vec4(color.bg, K.wz), vec4(color.gb, K.xy), step(color.b, color.g));
    vec4 q = mix(vec4(p.xyw, color.r), vec4(color.r, p.yzx), step(p.x, color.r));
    float chroma = q.x - min(q.w, q.y);
    return vec3(
        abs(q.z + (q.w - q.y) / (6.0 * chroma + 1.0e-10)),
        chroma / (q.x + 1.0e-10),
        q.x
    );
}

vec3 hsvToRgb(vec3 color) {
    vec4 K = vec4(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    vec3 p = abs(fract(color.xxx + K.xyz) * 6.0 - K.www);
    return color.z * mix(K.xxx, clamp(p - K.xxx, 0.0, 1.0), color.y);
}

vec3 applyFidelityFxCas(vec3 source) {
    // FidelityFX CAS is specified for linear light. Approximate the required
    // conversion around its five-tap contrast-adaptive filter.
    //
    // All neighbor taps below use textureLod(..., 0.0) rather than texture()
    // so the edge-detection math always sees true full-resolution detail —
    // if Trilinear/Anisotropic sampling is selected, the GPU's automatic
    // mip-level selection would otherwise hand these taps an already-blurred
    // mip level, collapsing the local contrast this filter measures to near
    // zero and silently disabling sharpening.
    vec2 pixel = vec2(1.0) / max(u_textureSize, vec2(1.0));
    vec3 center = source * source;
    vec3 north = textureLod(u_image, v_texCoord + vec2(0.0, -pixel.y), 0.0).rgb;
    vec3 south = textureLod(u_image, v_texCoord + vec2(0.0,  pixel.y), 0.0).rgb;
    vec3 west = textureLod(u_image, v_texCoord + vec2(-pixel.x, 0.0), 0.0).rgb;
    vec3 east = textureLod(u_image, v_texCoord + vec2( pixel.x, 0.0), 0.0).rgb;
    vec3 northwest = textureLod(u_image, v_texCoord + vec2(-pixel.x, -pixel.y), 0.0).rgb;
    vec3 northeast = textureLod(u_image, v_texCoord + vec2( pixel.x, -pixel.y), 0.0).rgb;
    vec3 southwest = textureLod(u_image, v_texCoord + vec2(-pixel.x,  pixel.y), 0.0).rgb;
    vec3 southeast = textureLod(u_image, v_texCoord + vec2( pixel.x,  pixel.y), 0.0).rgb;
    north *= north;
    south *= south;
    west *= west;
    east *= east;
    northwest *= northwest;
    northeast *= northeast;
    southwest *= southwest;
    southeast *= southeast;

    vec3 minimum = min(min(north, south), min(min(west, east), center));
    vec3 maximum = max(max(north, south), max(max(west, east), center));
    if (u_casQuality >= 0.5) {
        minimum = min(minimum, min(min(northwest, northeast), min(southwest, southeast)));
        maximum = max(maximum, max(max(northwest, northeast), max(southwest, southeast)));
    }
    vec3 amplitude = clamp(min(minimum, vec3(1.0) - maximum) / max(maximum, vec3(1.0e-4)), 0.0, 1.0);
    float strength = clamp(u_sharpen, 0.0, 100.0) / 100.0;
    vec3 weight = -sqrt(amplitude) * (strength / (8.0 - 3.0 * strength));
    vec3 cas = (center + weight * (north + south + west + east)) / (vec3(1.0) + weight * 4.0);
    vec3 result = sqrt(clamp(cas, 0.0, 1.0));
    float haloLimit = clamp(u_casHaloLimit, 0.0, 100.0) * 0.0025;
    return clamp(source + clamp(result - source, -haloLimit, haloLimit), 0.0, 1.0);
}

vec3 applyObsSharpness(vec3 source) {
    vec2 pixel = vec2(1.0) / max(u_textureSize, vec2(1.0));
    vec3 northwest = textureLod(u_image, v_texCoord + vec2(-pixel.x, -pixel.y), 0.0).rgb;
    vec3 north = textureLod(u_image, v_texCoord + vec2(0.0, -pixel.y), 0.0).rgb;
    vec3 northeast = textureLod(u_image, v_texCoord + vec2( pixel.x, -pixel.y), 0.0).rgb;
    vec3 west = textureLod(u_image, v_texCoord + vec2(-pixel.x, 0.0), 0.0).rgb;
    vec3 east = textureLod(u_image, v_texCoord + vec2( pixel.x, 0.0), 0.0).rgb;
    vec3 southwest = textureLod(u_image, v_texCoord + vec2(-pixel.x,  pixel.y), 0.0).rgb;
    vec3 south = textureLod(u_image, v_texCoord + vec2(0.0,  pixel.y), 0.0).rgb;
    vec3 southeast = textureLod(u_image, v_texCoord + vec2( pixel.x,  pixel.y), 0.0).rgb;
    vec3 kernel = source * 8.0 - northwest - north - northeast - west - east - southwest - south - southeast;
    bool hasEdge = (distance(source, east) > 0.0 && distance(source, west) > 0.0)
        || (distance(source, north) > 0.0 && distance(source, south) > 0.0);
    float strength = clamp(u_sharpen, 0.0, 100.0) / 100.0;
    return hasEdge ? clamp(source + kernel * strength, 0.0, 1.0) : source;
}

vec3 applyAdaptiveSharpen(vec3 source) {
    vec2 pixel = vec2(1.0) / max(u_textureSize, vec2(1.0));
    vec3 north = textureLod(u_image, v_texCoord + vec2(0.0, -pixel.y), 0.0).rgb;
    vec3 south = textureLod(u_image, v_texCoord + vec2(0.0,  pixel.y), 0.0).rgb;
    vec3 west = textureLod(u_image, v_texCoord + vec2(-pixel.x, 0.0), 0.0).rgb;
    vec3 east = textureLod(u_image, v_texCoord + vec2( pixel.x, 0.0), 0.0).rgb;
    vec3 localMin = min(min(north, south), min(west, east));
    vec3 localMax = max(max(north, south), max(west, east));
    float localContrast = max(max(localMax.r - localMin.r, localMax.g - localMin.g), localMax.b - localMin.b);
    float protection = smoothstep(0.006, 0.08, localContrast);
    vec3 detail = source - (north + south + west + east) * 0.25;
    float amount = clamp(u_sharpen, 0.0, 100.0) * 0.018;
    return clamp(source + detail * amount * protection, 0.0, 1.0);
}
vec3 applyStandardSharpen(vec3 source) {
    // Textbook unsharp-mask kernel — uniform contrast boost from neighboring
    // pixels, no edge-detection gating. This is the "plain" sharpen most
    // basic photo/video tools (and browser image sharpening) apply: it
    // strengthens flat, low-detail regions the same as busy edges, unlike
    // this app's other edge-protected methods.
    vec2 pixel = vec2(1.0) / max(u_textureSize, vec2(1.0));
    vec3 north = textureLod(u_image, v_texCoord + vec2(0.0, -pixel.y), 0.0).rgb;
    vec3 south = textureLod(u_image, v_texCoord + vec2(0.0,  pixel.y), 0.0).rgb;
    vec3 west = textureLod(u_image, v_texCoord + vec2(-pixel.x, 0.0), 0.0).rgb;
    vec3 east = textureLod(u_image, v_texCoord + vec2( pixel.x, 0.0), 0.0).rgb;
    vec3 laplacian = source * 4.0 - north - south - west - east;
    float amount = clamp(u_sharpen, 0.0, 100.0) * 0.02;
    // Bound the boost itself (not just the final clamp) so a hard-contrast
    // edge (hair against skin/background) can't overshoot to pure
    // white/black — that hard clipping is what reads as "count every pixel".
    vec3 delta = clamp(laplacian * amount, vec3(-0.35), vec3(0.35));
    return clamp(source + delta, 0.0, 1.0);
}

vec3 applySharpen(vec3 source) {
    float methodRadius = 1.25;
    float methodGain = 1.0;
    float edgeStart = 0.001;
    float edgeEnd = 0.008;
    if (u_sharpenMethod < 1.5 && u_sharpenMethod >= 0.5) {
        methodRadius = 2.0;
        methodGain = 0.65;
    } else if (u_sharpenMethod < 2.5 && u_sharpenMethod >= 1.5) {
        methodRadius = 0.75;
        methodGain = 1.2;
    } else if (u_sharpenMethod < 3.5 && u_sharpenMethod >= 2.5) {
        methodRadius = 2.5;
        methodGain = 0.9;
    } else if (u_sharpenMethod < 6.5 && u_sharpenMethod >= 5.5) {
        methodRadius = 1.0;
        methodGain = 0.6;
    } else if (u_sharpenMethod < 7.5 && u_sharpenMethod >= 6.5) {
        methodRadius = 3.25;
        methodGain = 0.8;
    } else if (u_sharpenMethod >= 7.5) {
        methodRadius = 1.0;
        methodGain = 1.35;
        edgeStart = 0.008;
        edgeEnd = 0.025;
    } else if (u_sharpenMethod < 5.5 && u_sharpenMethod >= 4.5) {
        methodRadius = 1.75;
        methodGain = 1.1;
        edgeStart = 0.0005;
        edgeEnd = 0.006;
    }

    vec2 radius = vec2(methodRadius) / max(u_textureSize, vec2(1.0));
    vec3 blur = source * 4.0;
    blur += textureLod(u_image, v_texCoord + vec2(-radius.x, -radius.y), 0.0).rgb;
    blur += textureLod(u_image, v_texCoord + vec2( radius.x, -radius.y), 0.0).rgb;
    blur += textureLod(u_image, v_texCoord + vec2(-radius.x,  radius.y), 0.0).rgb;
    blur += textureLod(u_image, v_texCoord + vec2( radius.x,  radius.y), 0.0).rgb;
    blur += textureLod(u_image, v_texCoord + vec2(0.0, -radius.y), 0.0).rgb * 2.0;
    blur += textureLod(u_image, v_texCoord + vec2(0.0,  radius.y), 0.0).rgb * 2.0;
    blur += textureLod(u_image, v_texCoord + vec2(-radius.x, 0.0), 0.0).rgb * 2.0;
    blur += textureLod(u_image, v_texCoord + vec2( radius.x, 0.0), 0.0).rgb * 2.0;
    blur *= 1.0 / 16.0;

    vec3 detail = source - blur;
    if (u_sharpenMethod < 6.5 && u_sharpenMethod >= 5.5) {
        vec3 north = textureLod(u_image, v_texCoord + vec2(0.0, -radius.y), 0.0).rgb;
        vec3 south = textureLod(u_image, v_texCoord + vec2(0.0,  radius.y), 0.0).rgb;
        vec3 west = textureLod(u_image, v_texCoord + vec2(-radius.x, 0.0), 0.0).rgb;
        vec3 east = textureLod(u_image, v_texCoord + vec2( radius.x, 0.0), 0.0).rgb;
        detail = source * 4.0 - north - south - west - east;
    }

    float detailMagnitude = max(max(abs(detail.r), abs(detail.g)), abs(detail.b));
    float edgeWeight = smoothstep(edgeStart, edgeEnd, detailMagnitude);
    float amount = clamp(u_sharpen, 0.0, 100.0) * 0.0225 * methodGain;
    if (u_sharpenMethod < 4.5 && u_sharpenMethod >= 3.5) {
        float lumaDetail = dot(detail, vec3(0.2126, 0.7152, 0.0722));
        return clamp(source + vec3(lumaDetail * amount * edgeWeight), 0.0, 1.0);
    }
    return clamp(source + detail * (amount * edgeWeight), 0.0, 1.0);
}

void main() {
    vec4 source = texture(u_image, v_texCoord);
    vec3 color = u_sharpenMethod >= 11.5
        ? applyStandardSharpen(source.rgb)
        : u_sharpenMethod >= 10.5
        ? applyObsSharpness(source.rgb)
        : u_sharpenMethod < 9.5 && u_sharpenMethod >= 8.5
        ? applyFidelityFxCas(source.rgb)
        : u_sharpenMethod >= 9.5
        ? applyAdaptiveSharpen(source.rgb)
        : applySharpen(source.rgb);

    // Tone
    color = clamp(color + clamp(u_brightness, -1.0, 1.0), 0.0, 1.0);
    float contrast = clamp(u_contrast, 0.0, 2.0);
    color = clamp((color - 0.5) * contrast + 0.5, 0.0, 1.0);

    // Color
    vec3 hsv = rgbToHsv(color);
    hsv.x = fract(hsv.x + clamp(u_hue, -180.0, 180.0) / 360.0);
    hsv.y = clamp(hsv.y * clamp(u_saturation, 0.0, 2.0), 0.0, 1.0);
    color = hsvToRgb(hsv);

    // Display response and transparency
    float gamma = clamp(u_gamma, 0.2, 3.0);
    color = pow(clamp(color, 0.0, 1.0), vec3(1.0 / gamma));
    fragColor = vec4(color, source.a * clamp(u_opacity, 0.0, 1.0));
}
`;
export const obsSharpnessFragmentShaderSource = `#version 300 es
precision highp float;

in vec2 v_texCoord;
uniform sampler2D u_image;
uniform vec2 u_textureSize;
uniform float u_sharpen;
out vec4 fragColor;

void main() {
    // textureLod(..., 0.0) everywhere: this shader's first pass reads the
    // user-selected-filter video texture directly, so a mipmap-blurred tap
    // would otherwise silently zero out the sharpen kernel exactly like the
    // main fragment shader's methods (see comment above applyFidelityFxCas).
    vec2 pixel = vec2(1.0) / max(u_textureSize, vec2(1.0));
    vec4 center = textureLod(u_image, v_texCoord, 0.0);
    vec4 northwest = textureLod(u_image, v_texCoord + vec2(-pixel.x, -pixel.y), 0.0);
    vec4 north = textureLod(u_image, v_texCoord + vec2(0.0, -pixel.y), 0.0);
    vec4 northeast = textureLod(u_image, v_texCoord + vec2(pixel.x, -pixel.y), 0.0);
    vec4 west = textureLod(u_image, v_texCoord + vec2(-pixel.x, 0.0), 0.0);
    vec4 east = textureLod(u_image, v_texCoord + vec2(pixel.x, 0.0), 0.0);
    vec4 southwest = textureLod(u_image, v_texCoord + vec2(-pixel.x, pixel.y), 0.0);
    vec4 south = textureLod(u_image, v_texCoord + vec2(0.0, pixel.y), 0.0);
    vec4 southeast = textureLod(u_image, v_texCoord + vec2(pixel.x, pixel.y), 0.0);
    vec4 kernel = center * 8.0 - northwest - north - northeast - west - east - southwest - south - southeast;
    bool hasEdge = (distance(center.rgb, east.rgb) > 0.0 && distance(center.rgb, west.rgb) > 0.0)
        || (distance(center.rgb, north.rgb) > 0.0 && distance(center.rgb, south.rgb) > 0.0);
    fragColor = hasEdge ? clamp(center + kernel * u_sharpen, 0.0, 1.0) : center;
}
`;
