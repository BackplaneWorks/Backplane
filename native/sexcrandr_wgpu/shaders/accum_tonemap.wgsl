// Progressive HDR Accumulation + Subtle Optical Bloom + Blender 5 AgX Medium High Contrast

struct AccumUniforms {
    sampleIndex : f32, // 1.0 on first sample, increments 2.0, 3.0 ...
    exposure    : f32, // EV stops
    bloomAmount : f32, // subtle optical Fog Glow (0.045 default)
    vignette    : f32, // subtle macro-prime corner vignette (0.075 default)
    toneMode    : f32, // 0=AgX Medium High, 1=ACES, 2=Linear
    width       : f32,
    height      : f32,
    filterMode  : f32, // 0 = native, 1 = realtime, 2 = settled raster
    coc         : vec4<f32>,
};

@group(0) @binding(0) var<uniform> uPost : AccumUniforms;
@group(0) @binding(1) var sLinear : sampler;
@group(0) @binding(2) var tCurrent : texture_2d<f32>;
@group(0) @binding(3) var tHistory : texture_2d<f32>;

@group(0) @binding(4) var tDepth : texture_depth_2d;

struct VsOut {
    @builtin(position) pos : vec4<f32>,
    @location(0) uv        : vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid : u32) -> VsOut {
    let x = f32((vid << 1u) & 2u);
    let y = f32(vid & 2u);
    var out : VsOut;
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

// Separable thin-lens preview. The variance of either projected axis of
// a uniform disk of radius R is R^2 / 4. Reject sharp foreground samples
// to keep nearby silhouettes from bleeding into distant surfaces.
fn previewBlur(px : vec2<i32>, axis : vec2<i32>, center : vec3<f32>) -> vec3<f32> {
    let z = textureLoad(tDepth, px, 0);
    let radius = min(18.0, abs(z * uPost.coc.x + uPost.coc.y));
    if (radius < 0.5) { return center; }
    let hi = vec2<i32>(vec2<f32>(uPost.width, uPost.height)) - 1;
    var sum = center;
    var total = 1.0;
    let count = min(10, i32(ceil(radius)));
    for (var i = 1; i <= count; i++) {
        let r = round(f32(i) * max(1.0, radius / f32(count)));
        let kernel = exp(-1.65 * r * r / (radius * radius));
        for (var sign = -1; sign <= 1; sign += 2) {
            let q = clamp(px + axis * (i32(r) * sign), vec2<i32>(0), hi);
            let tap = textureLoad(tCurrent, q, 0);
            let tz = textureLoad(tDepth, q, 0);
            let tr = abs(tz * uPost.coc.x + uPost.coc.y);
            let visible = select(smoothstep(r - 1.0, r + 0.5, tr), 1.0, tz >= z);
            let w = visible * tap.a * kernel;
            sum += tap.rgb * w;
            total += w;
        }
    }
    return sum / total;
}

// Pass A: Running HDR average (writes RGBA32Float accumulation target)
@fragment
fn fs_accum(in : VsOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(clamp(in.uv * vec2<f32>(uPost.width, uPost.height),
                             vec2<f32>(0.0), vec2<f32>(uPost.width - 1.0, uPost.height - 1.0)));
    let cur = textureLoad(tCurrent, px, 0);
    if (uPost.sampleIndex <= 1.5) {
        if (uPost.filterMode == 1.0 && cur.a > 0.99) {
            return vec4<f32>(previewBlur(px, vec2<i32>(1,0), cur.rgb), cur.a);
        }
        return cur;
    }
    let prev = textureLoad(tHistory, px, 0);
    let w = 1.0 / uPost.sampleIndex;
    return mix(prev, cur, w);
}

// Approximation of the Blender 5 AgX Medium High Contrast display transform
fn agxCurveScalar(x : f32) -> f32 {
    let kGrey : f32 = -2.4739311883;
    let kContrast : f32 = 1.2;
    let kMinEV : f32 = -12.47393;
    let kRangeEV : f32 = 16.5;
    let kPivot : f32 = 10.0 / 16.5;
    let kLevel : f32 = 0.48929125;
    let kSlope : f32 = 2.396491;

    let lg = (log2(max(x, 1e-10)) - kGrey) * kContrast + kGrey;
    let n = clamp((lg - kMinEV) / kRangeEV, 0.0, 1.0);
    let d = (n - kPivot) * kSlope;
    let lim = select(0.562127, 0.719617, d >= 0.0);
    let pwr = select(1.525021, 1.489628, d >= 0.0);
    return d / pow(1.0 + pow(abs(d) / lim, pwr), 1.0 / pwr) + kLevel;
}

fn tonemapAgXMediumHigh(rec709Lin : vec3<f32>) -> vec3<f32> {
    let v = max(rec709Lin, vec3<f32>(0.0));
    // Inset Rec.709 -> AgX working primaries
    let a = vec3<f32>(
        0.573793 * v.x + 0.345088 * v.y + 0.081119 * v.z,
        0.094147 * v.x + 0.830934 * v.y + 0.074919 * v.z,
        0.083802 * v.x + 0.081830 * v.y + 0.834368 * v.z
    );
    let s = vec3<f32>(agxCurveScalar(a.x), agxCurveScalar(a.y), agxCurveScalar(a.z));
    // Outset AgX -> display-encoded Rec.2020 -> linear Rec.2020 -> linear Rec.709 -> sRGB
    let o = max(vec3<f32>(0.0), vec3<f32>(
         1.057168 * s.x - 0.039414 * s.y - 0.017754 * s.z,
        -0.023556 * s.x + 0.984542 * s.y + 0.039014 * s.z,
        -0.266861 * s.x + 0.149165 * s.y + 1.117696 * s.z
    ));
    let rec2020 = pow(o, vec3<f32>(2.4));
    let lin709 = max(vec3<f32>(0.0), vec3<f32>(
         1.6605 * rec2020.x - 0.5876 * rec2020.y - 0.0728 * rec2020.z,
        -0.1246 * rec2020.x + 1.1329 * rec2020.y - 0.0083 * rec2020.z,
        -0.0182 * rec2020.x - 0.1006 * rec2020.y + 1.1187 * rec2020.z
    ));
    return lin709;
}

fn linearToSrgb(c : vec3<f32>) -> vec3<f32> {
    let cl = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = cl * 12.92;
    let hi = 1.055 * pow(cl, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, cl <= vec3<f32>(0.0031308));
}

// Pass B: Subtle optical Fog Glow bloom + AgX Medium High Contrast + Vignette + sRGB output
@fragment
fn fs_tonemap(in : VsOut) -> @location(0) vec4<f32> {
    let res = vec2<f32>(uPost.width, uPost.height);
    let px = vec2<i32>(clamp(in.uv * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
    let hdrSample = textureLoad(tCurrent, px, 0);
    let expMult = exp2(uPost.exposure);
    var hdr = hdrSample.rgb * expMult;

    // Single-sample preview: blend across high-contrast diagonals only.
    // Axial line work and all progressive captures keep their native detail.
    if (uPost.filterMode == 1.0 && uPost.sampleIndex < 1.5 && hdrSample.a > 0.99) {
        let hi = vec2<i32>(res) - 1;
        let n = textureLoad(tCurrent, max(px - vec2<i32>(0,1), vec2<i32>(0)), 0);
        let s = textureLoad(tCurrent, min(px + vec2<i32>(0,1), hi), 0);
        let w = textureLoad(tCurrent, max(px - vec2<i32>(1,0), vec2<i32>(0)), 0);
        let e = textureLoad(tCurrent, min(px + vec2<i32>(1,0), hi), 0);
        let luma = vec3<f32>(0.2126, 0.7152, 0.0722);
        let dx = abs(dot(e.rgb - w.rgb, luma));
        let dy = abs(dot(n.rgb - s.rgb, luma));
        let contrast = min(dx,dy) / (0.03 + max(max(dx,dy), dot(hdrSample.rgb, luma)));
        let coverage = min(min(n.a, s.a), min(w.a, e.a));
        let weight = 0.36 * coverage * smoothstep(0.15, 0.80, contrast);
        // Filter in a compressed domain so a subpixel glint can't wash out its neighbours.
        let avg = (sqrt(n.rgb) + sqrt(s.rgb) + sqrt(w.rgb) + sqrt(e.rgb)) * 0.25;
        hdr = mix(hdr, avg * avg * expMult, weight);

        hdr = previewBlur(px, vec2<i32>(0,1), hdr / expMult) * expMult;
    }

    // Compact reconstruction filter for the raster box samples. Accumulate
    // in scene linear space before tone mapping to keep fine specular energy.
    if (uPost.filterMode == 2.0 && uPost.sampleIndex >= 4.0 && hdrSample.a > 0.99) {
        let hi = vec2<i32>(res) - 1;
        let n = textureLoad(tCurrent, max(px - vec2<i32>(0,1), vec2<i32>(0)), 0);
        let s = textureLoad(tCurrent, min(px + vec2<i32>(0,1), hi), 0);
        let w = textureLoad(tCurrent, max(px - vec2<i32>(1,0), vec2<i32>(0)), 0);
        let e = textureLoad(tCurrent, min(px + vec2<i32>(1,0), hi), 0);
        let coverage = min(min(n.a, s.a), min(w.a, e.a));
        hdr = mix(hdr, (n.rgb + s.rgb + e.rgb + w.rgb) * (0.25 * expMult), 0.40 * coverage);
    }

    // A finite set of aperture samples leaves copies of bright edges
    // roughly R/sqrt(N) pixels apart. Reconstruct only those sparse areas.
    // Fade out as sampling converges and protect in-focus neighbours.
    if (uPost.sampleIndex >= 4.0 && hdrSample.a > 0.99 && uPost.coc.x != 0.0) {
        let depth = textureLoad(tDepth, px, 0);
        let coc = abs(depth * uPost.coc.x + uPost.coc.y);
        let spacing = coc * inverseSqrt(uPost.sampleIndex);
        if (spacing > 0.55) {
            let radius = clamp(1.12 * spacing, 1.0, 5.0);
            let hi = vec2<i32>(res) - 1;
            var total = 1.0;
            var sum = hdr;
            var axis = vec2<f32>(1.0, 0.0);
            for (var j = 0; j < 24; j++) {
                let t = (f32(j) + 0.5) / 24.0;
                let delta = axis * (sqrt(t) * radius);
                let q = clamp(px + vec2<i32>(round(delta)), vec2<i32>(0), hi);
                let tap = textureLoad(tCurrent, q, 0);
                let tr = abs(textureLoad(tDepth, q, 0) * uPost.coc.x + uPost.coc.y);
                let weight = tap.a * exp(-1.6 * t) * smoothstep(0.15 * coc, 0.6 * coc, tr);
                sum += tap.rgb * (weight * expMult);
                total += weight;
                axis = vec2<f32>(-0.737369 * axis.x - 0.675490 * axis.y,
                                   0.675490 * axis.x - 0.737369 * axis.y);
            }
            hdr = mix(hdr, sum / total, smoothstep(0.55, 1.35, spacing));
        }
    }

    // Lightweight optical Fog Glow (12-tap wide ring around bright specular highlights > 1.2)
    if (uPost.bloomAmount > 0.001) {
        var glow = vec3<f32>(0.0);
        let radii = array<f32, 3>(3.5, 9.0, 20.0);
        let rWeights = array<f32, 3>(0.50, 0.32, 0.18);
        for (var r = 0; r < 3; r = r + 1) {
            let rad = radii[r];
            for (var k = 0; k < 4; k = k + 1) {
                let ang = f32(k) * 1.5707963 + f32(r) * 0.52;
                let off = vec2<f32>(cos(ang), sin(ang)) * (rad / res);
                let tapPx = vec2<i32>(clamp((in.uv + off) * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
                let tap = textureLoad(tCurrent, tapPx, 0).rgb * expMult;
                let luma = dot(tap, vec3<f32>(0.2126, 0.7152, 0.0722));
                let bright = max(0.0, luma - 1.15) / max(luma, 1e-4);
                glow += tap * (bright * rWeights[r] * 0.25);
            }
        }
        hdr += glow * uPost.bloomAmount;
    }

    // Gentle physical macro-prime corner vignetting (~7.5% at corners, zero at center)
    let d2 = dot(in.uv - vec2<f32>(0.5), in.uv - vec2<f32>(0.5)) * 2.0;
    hdr *= 1.0 - clamp(d2 * uPost.vignette, 0.0, 0.35);

    var linOut : vec3<f32>;
    if (uPost.toneMode < 0.5) {
        linOut = tonemapAgXMediumHigh(hdr);
    } else if (uPost.toneMode < 1.5) {
        // ACES Narkowicz fallback
        let a = 2.51; let b = 0.03; let c = 2.43; let d = 0.59; let e = 0.14;
        linOut = clamp((hdr * (a * hdr + b)) / (hdr * (c * hdr + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        linOut = clamp(hdr, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // Triangular IGN dither to eliminate 8-bit dark-studio banding
    let n = fract(52.9829189 * fract(0.06711056 * f32(px.x) + 0.00583715 * f32(px.y))) - 0.5;
    let srgb = clamp(linearToSrgb(linOut) + vec3<f32>(n / 255.0), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(srgb, hdrSample.a);
}
