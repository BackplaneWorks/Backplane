// Stage 1 Full-Screen Deferred PBR Studio & HDRI Lighting Pass
// Evaluates:
//  - 4 physical studio softboxes (quadratic scrims) + negative-fill gobos
//  - Anisotropic Smith GGX + energy-conserving multiscattering compensation
//  - Clearcoat (IOR 1.50), thin-wall warm-ivory dielectric SSS wrap, routed FR4 strata
//  - Shadow map PCF + 12-step screen-space contact shadows + 8-tap horizon GTAO
//  - Screen-space glossy reflections (SSR) on board clearcoat & metallic components
//  - True 360° equirectangular HDRI environment mode + Stage 2 RT GI/reflection blend hook

struct StudioPanel {
    center : vec4<f32>, // xyz world position, w cotangent of half spread
    right : vec4<f32>,  // xyz unit basis, w half width
    up : vec4<f32>,     // xyz unit basis, w half height
    normal : vec4<f32>, // xyz emitting direction, w area
    radiance : vec4<f32>,
};

struct LightingUniforms {
    viewProj      : mat4x4<f32>,
    invViewProj   : mat4x4<f32>,
    lightVP       : mat4x4<f32>,
    cameraPos     : vec4<f32>, // xyz = eye, w = topPlaneY
    studio        : vec4<f32>, // x = invDiag (0 in HDRI mode), y = boardTopY, z = studioExposureScale, w = envRotRad
    lightParams   : vec4<f32>, // x = keyIntensity, y = envIntensity, z = isLightMode, w = hdriMode (0=studio, 1=hdri)
    screenParams  : vec4<f32>, // x = width, y = height, z = sampleIdx, w = rtBlend (0 in Stage 1, 1 in Stage 2)
    keyDir        : vec4<f32>, // xyz = world direction toward key light, w = shadowBias
    bgParams      : vec4<f32>, // rgb = bgColor, w = gradient (-1), desk (0), transparent (1)
    panels : array<StudioPanel, 4>,
};

@group(0) @binding(0) var<uniform> uLight : LightingUniforms;
@group(0) @binding(1) var sLinear : sampler;
@group(0) @binding(2) var sClamp  : sampler;
@group(0) @binding(3) var tRT0    : texture_2d<f32>; // albedo.rgb, ao
@group(0) @binding(4) var tRT1    : texture_2d<f32>; // worldNormal.xyz, roughness
@group(0) @binding(5) var tRT2    : texture_2d<f32>; // coatNormal.xyz, clearcoat
@group(0) @binding(6) var tRT3    : texture_2d<f32>; // metallic, coatRoughness/matSheen, aniso/floorSh, roleId
@group(0) @binding(7) var tRT4    : texture_2d<f32>; // worldTangent.xyz, reflectance
@group(0) @binding(8) var tDepth  : texture_depth_2d;
@group(0) @binding(9) var tShadow : texture_depth_2d;
@group(0) @binding(10) var tHdri  : texture_2d<f32>;
@group(0) @binding(11) var tRtGI  : texture_2d<f32>; // Stage 2 RT indirect + reflection buffer (1x1 black in Stage 1)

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

const PI : f32 = 3.14159265359;

fn ign(pixel : vec2<f32>, frame : f32) -> f32 {
    let p = pixel + vec2<f32>(frame * 5.588238, frame * 5.588238);
    return fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y));
}

fn reconstructWorldPos(uv : vec2<f32>, depth : f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, depth, 1.0);
    let wp = uLight.invViewProj * ndc;
    return wp.xyz / wp.w;
}

fn studioRotate(v : vec3<f32>) -> vec3<f32> {
    let a = -uLight.studio.w;
    let c = cos(a);
    let s = sin(a);
    return vec3<f32>(c * v.x - s * v.z, v.y, s * v.x + c * v.z);
}

fn studioEdge(x : f32, width : f32) -> f32 {
    let e = vec2<f32>(1.0 - x, 1.0 + x) / max(width, 1e-4);
    let n = e * inverseSqrt(vec2<f32>(1.0) + e * e);
    return 0.5 * (n.x + n.y);
}

// Approximate the dome reflection cards by convolving each rectangle
// with the projected GGX footprint. The flags attenuate the dome only.
fn domeCard(d : vec3<f32>, axisPos : vec3<f32>, size : vec2<f32>, width : f32) -> f32 {
    let axis = normalize(axisPos);
    let c = dot(d, axis);
    if (c <= 0.15) { return 0.0; }
    let right = normalize(vec3<f32>(axis.z, 0.0, -axis.x));
    let scale = (2.0 * length(axisPos)) / size;
    let uv = vec2<f32>(dot(d, right), dot(d, cross(axis, right))) * scale / c;
    let blur = scale * width / c + 0.06;
    let coverage = studioEdge(uv.x, blur.x) * studioEdge(uv.y, blur.y);
    let q = uv / (1.0 + blur);
    return coverage * max(0.45, 1.0 - 0.28 * dot(q,q));
}

fn domeReflection(ray : vec3<f32>, rough : f32) -> vec3<f32> {
    let d = studioRotate(ray) * vec3<f32>(-1, 1, -1);
    let width = 2.0 * rough * rough;
    let y = d.y - 0.12;
    let flag = abs(d.x) > 0.65 && abs(d.y) < 0.48;
    var env = vec3<f32>(0.82,0.90,1.0) * select(0.014 + 0.065 * exp(-10.0 * y * y), 0.002, flag);
    // Subtle lower-hemisphere studio bounce so vertical metallic sidewalls don't collapse to pitch black
    let downBounce = smoothstep(0.08, -0.45, ray.y);
    env += vec3<f32>(0.085, 0.088, 0.098) * downBounce;
    env += vec3<f32>(1.0,0.96,0.90) * 1.4 * domeCard(d, vec3<f32>(-16,16,10), vec2<f32>(18,22), width);
    env += vec3<f32>(0.76,0.88,1.0) * 2.2 * domeCard(d, vec3<f32>(18,12,-16), vec2<f32>(24,7), width);
    env += vec3<f32>(0.96,0.97,1.0) * 1.5 * domeCard(d, vec3<f32>(-4,24,-10), vec2<f32>(12,12), width);
    return env * (0.45 * uLight.lightParams.y / 0.6);
}

// Project the reflected GGX footprint onto each emitter. Integrate the
// two projected axes analytically instead of sampling a sparse grid that
// aliases on curved metal and narrow strips.
fn studioPanelsAniso(world : vec3<f32>, view : vec3<f32>, n : vec3<f32>, tangentW : vec3<f32>,
                     roughT : f32, roughB : f32) -> vec3<f32> {
    let ray = reflect(-view, n);
    let nv = max(0.001, dot(n, view));
    let bitangentW = cross(n, tangentW);
    let ta = (nv * tangentW + dot(tangentW, view) * n) * (2.0 * roughT * roughT);
    let ba = (nv * bitangentW + dot(bitangentW, view) * n) * (2.0 * roughB * roughB);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let sb = uLight.panels[i];
        let axis = -sb.normal.xyz;
        let c = dot(ray, axis);
        if (c <= 0.05) { continue; }
        let q = sb.center.xyz - world;
        let t = dot(q, axis) / c;
        if (t <= 0.0) { continue; }
        let right = sb.right.xyz / sb.right.w;
        let up = sb.up.xyz / sb.up.w;
        let h = ray * t - q;
        let uv = vec2<f32>(dot(h, right), dot(h, up));
        let a = ta - ray * (dot(ta, axis) / c);
        let b = ba - ray * (dot(ba, axis) / c);
        let sx = vec2<f32>(dot(a, right), dot(b, right));
        let sy = vec2<f32>(dot(a, up), dot(b, up));
        let blur = t * vec2<f32>(length(sx), length(sy)) + 0.002;
        let coverage = studioEdge(uv.x, blur.x) * studioEdge(uv.y, blur.y);
        let sampleUV = clamp(uv / (1.0 + blur), vec2<f32>(-1), vec2<f32>(1));
        let r = max(0.0, 1.0 - length(sampleUV));
        let scrim = mix(0.35 + 0.90 * r * r, 0.468, min(1.0, 0.5 * length(blur)));
        let delta = q + sb.right.xyz * (sb.right.w * sampleUV.x) + sb.up.xyz * (sb.up.w * sampleUV.y);
        let tangent = length(cross(delta, axis)) / (t * c);
        sum += sb.radiance.rgb * (coverage * scrim * max(0.0, 1.0 - tangent * sb.center.w));
    }
    return sum;
}

// Mean scrim transmission is 0.35 + 0.90*pi/24. Include off-axis
// spread and the finite aperture's contribution to the mean tangent.
struct PanelResponse {
    diffuse : vec3<f32>,
    broadSpec : vec3<f32>,
};

fn studioLighting(p : vec3<f32>, n : vec3<f32>, view : vec3<f32>, rough : f32,
                  shadow : f32, ao : f32) -> PanelResponse {
    var sum : PanelResponse;
    let nv = max(0.001, dot(n, view));
    for (var i = 0; i < 4; i++) {
        let sb = uLight.panels[i];
        let q = sb.center.xyz - p;
        let d2 = max(dot(q,q), 1e-8);
        let l = q * inverseSqrt(d2);
        let nl = max(0.0, dot(n,l));
        let c = max(0.0, -dot(l, sb.normal.xyz));
        let footprint = (sb.right.w * sb.right.w + sb.up.w * sb.up.w) / d2;
        let spread = max(0.0, c - sb.center.w * sqrt(max(0.0, 1.0 - c*c) + 0.19 * footprint));
        let visibility = select(ao, shadow, i == 0);
        let weight = sb.radiance.rgb * (0.468 * spread * visibility * sb.normal.w / (PI * d2));
        sum.diffuse += weight * nl;

        // For wide lobes, use the emitter solid angle and a GGX half vector.
        // A reflection ray alone misses the tails of off-axis lights.
        let h = normalize(l + view);
        let nh = max(0.0, dot(n, h));
        let a2 = rough * rough * rough * rough + footprint / 12.0;
        let d = nh * nh * (a2 - 1.0) + 1.0;
        let gv = nl * sqrt(nv * nv * (1.0 - a2) + a2);
        let gl = nv * sqrt(nl * nl * (1.0 - a2) + a2);
        sum.broadSpec += weight * (a2 * nl / max(1e-8, 2.0 * d * d * (gv + gl)));
    }
    return sum;
}

fn studioPanels(world : vec3<f32>, view : vec3<f32>, n : vec3<f32>, roughness : f32) -> vec3<f32> {
    var t = cross(n, view);
    if (length(t) > 1e-4) {
        t = normalize(t);
    } else {
        t = normalize(cross(n, select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.x) < 0.9)));
    }
    return studioPanelsAniso(world, view, n, t, roughness, roughness);
}

// Height-correlated Smith GGX directional albedo (matches Filament V8 & Cycles multiscattering)
fn ggxEnergy(alpha : f32, nv : f32) -> f32 {
    let t = nv / (nv + alpha);
    let basis = vec4<f32>(1.0, t, t * t, t * t * t);
    let loss = vec4<f32>(0.07346, -0.41386, 2.73212, -2.43561)
        + alpha * (vec4<f32>(-0.18107, 0.11451, 0.69862, -2.57781)
        + alpha * (vec4<f32>(0.18501, 5.43337, -12.37942, 21.93563)
        + alpha * vec4<f32>(-0.05309, -2.23232, 4.98890, -9.67176)));
    return clamp(1.0 - (1.0 - t) * dot(basis, loss), 0.30, 1.0);
}

fn sampleHdriDir(dir : vec3<f32>, mipLod : f32) -> vec3<f32> {
    let d = normalize(studioRotate(dir));
    let u = fract(atan2(d.z, d.x) / (2.0 * PI) + 0.5);
    let v = clamp(acos(clamp(d.y, -1.0, 1.0)) / PI, 0.001, 0.999);
    return textureSampleLevel(tHdri, sLinear, vec2<f32>(u, v), mipLod).rgb;
}

// --- Shadow map PCF (multi-sample) + true contact-hardening PCSS (1 spp realtime) ---
fn sampleShadowMap(worldPos : vec3<f32>, N : vec3<f32>, noise : f32) -> f32 {
    let bias = uLight.keyDir.w;
    let sp = uLight.lightVP * vec4<f32>(worldPos + N * bias, 1.0);
    let ndc = sp.xyz / sp.w;
    let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (suv.x < 0.002 || suv.x > 0.998 || suv.y < 0.002 || suv.y > 0.998 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let texel = 1.0 / f32(textureDimensions(tShadow, 0).x);
    let ang = noise * 6.2831853;

    // 1 spp Realtime preview: physical Percentage-Closer Soft Shadows (PCSS) matching the wide Key softbox
    if (uLight.screenParams.z <= 1.5) {
        let searchR = texel * 26.0;
        var blockerSum = 0.0;
        var blockerCnt = 0.0;
        for (var i = 0; i < 12; i = i + 1) {
            let fi = f32(i);
            let r = sqrt((fi + 0.5) / 12.0) * searchR;
            let a = fi * 2.39996323 + ang;
            let d = textureSampleLevel(tShadow, sClamp, clamp(suv + vec2<f32>(cos(a), sin(a)) * r, vec2<f32>(0.001), vec2<f32>(0.999)), 0);
            if (d + 0.00010 < ndc.z) {
                blockerSum += d;
                blockerCnt += 1.0;
            }
        }
        if (blockerCnt < 0.5) {
            return 1.0;
        }
        let avgBlocker = blockerSum / blockerCnt;
        let receiverDist = max(0.0, ndc.z - avgBlocker);
        // Contact-hardening penumbra: tight at pad contact (~3 texels), silky wide softbox falloff on tall parts (~26 texels)
        let penumbraR = clamp(3.0 + receiverDist * 3000.0, 3.0, 26.0) * texel;
        var lit = 0.0;
        for (var i = 0; i < 24; i = i + 1) {
            let fi = f32(i);
            let r = sqrt((fi + 0.5) / 24.0) * penumbraR;
            let a = fi * 2.39996323 + ang;
            let d = textureSampleLevel(tShadow, sClamp, clamp(suv + vec2<f32>(cos(a), sin(a)) * r, vec2<f32>(0.001), vec2<f32>(0.999)), 0);
            lit += select(0.0, 1.0, ndc.z <= d + 0.00010);
        }
        return lit / 24.0;
    }

    let rot = mat2x2<f32>(cos(ang), -sin(ang), sin(ang), cos(ang));
    let poisson = array<vec2<f32>, 8>(
        vec2<f32>(-0.613, 0.617), vec2<f32>(0.170, -0.040),
        vec2<f32>(-0.299, 0.791), vec2<f32>(0.645, 0.521),
        vec2<f32>(-0.816, -0.071), vec2<f32>(0.040, -0.836),
        vec2<f32>(-0.345, -0.587), vec2<f32>(0.785, -0.453)
    );
    var lit = 0.0;
    for (var i = 0; i < 8; i = i + 1) {
        let off = (rot * poisson[i]) * (texel * 2.2);
        let d = textureSampleLevel(tShadow, sClamp, suv + off, 0);
        lit += select(0.0, 1.0, ndc.z <= d + 0.00008);
    }
    return lit * 0.125;
}

fn screenSpaceContactShadow(worldPos : vec3<f32>, lightDir : vec3<f32>, noise : f32) -> f32 {
    let maxDist = 0.009; // 9 mm fine contact shadow reach (under SMD pins & QFN bodies)
    let steps = 12;
    let stepLen = maxDist / f32(steps);
    let res = uLight.screenParams.xy;
    var vis = 1.0;
    for (var i = 1; i <= steps; i = i + 1) {
        let d = (f32(i) - 0.5 + (noise - 0.5) * 0.7) * stepLen;
        let sampleP = worldPos + lightDir * d;
        let clip = uLight.viewProj * vec4<f32>(sampleP, 1.0);
        if (clip.w <= 0.0) { break; }
        let ndc = clip.xyz / clip.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) { break; }
        let px = vec2<i32>(clamp(uv * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
        let sceneZ = textureLoad(tDepth, px, 0);
        if (sceneZ >= 0.99999) { continue; }
        let sceneP = reconstructWorldPos((vec2<f32>(px) + 0.5) / res, sceneZ);
        let diff = dot(sceneP - sampleP, lightDir);
        let thick = length(sceneP - sampleP);
        // Ray is behind scene geometry within thin component thickness
        if (ndc.z > sceneZ + 0.00008 && thick < 0.0055 && diff > -0.002) {
            let fade = 1.0 - f32(i) / f32(steps);
            vis = min(vis, mix(1.0, 0.22, fade));
            break;
        }
    }
    return vis;
}

// --- Screen-Space Horizon GTAO (8-tap jittered, accumulates cleanly across samples) ---
fn computeGTAO(uv : vec2<f32>, worldPos : vec3<f32>, N : vec3<f32>, noise : f32) -> f32 {
    let res = uLight.screenParams.xy;
    let radiusPx = clamp(res.y * 0.022, 8.0, 26.0);
    let maxDistM = 0.012; // 12 mm cavity AO radius
    var occ = 0.0;
    for (var i = 0; i < 8; i = i + 1) {
        let ang = (f32(i) + noise) * (PI * 0.25);
        let dir2 = vec2<f32>(cos(ang), sin(ang));
        let rFrac = fract(noise * 1.618 + f32(i) * 0.125) * 0.85 + 0.15;
        let tapUv = uv + dir2 * (radiusPx * rFrac / res);
        if (tapUv.x < 0.0 || tapUv.x > 1.0 || tapUv.y < 0.0 || tapUv.y > 1.0) { continue; }
        let px = vec2<i32>(clamp(tapUv * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
        let z = textureLoad(tDepth, px, 0);
        if (z >= 0.99999) { continue; }
        let sp = reconstructWorldPos((vec2<f32>(px) + 0.5) / res, z);
        let v = sp - worldPos;
        let dist = length(v);
        if (dist < 0.00015 || dist > maxDistM) { continue; }
        let nd = dot(N, v / dist);
        let falloff = 1.0 - smoothstep(maxDistM * 0.35, maxDistM, dist);
        occ += max(0.0, nd - 0.14) * falloff;
    }
    return clamp(1.0 - (occ / 8.0) * 1.65, 0.30, 1.0);
}

// --- Screen-Space Glossy Reflections (SSR) for board clearcoat & component proximity ---
fn traceSSR(worldPos : vec3<f32>, reflDir : vec3<f32>, noise : f32) -> vec4<f32> {
    let res = uLight.screenParams.xy;
    let steps = 20;
    let maxLen = 0.045; // 45 mm component reflection reach
    var prevT = 0.0;
    for (var i = 1; i <= steps; i = i + 1) {
        let frac = (f32(i) + (noise - 0.5) * 0.7) / f32(steps);
        let t = maxLen * frac * frac; // quadratic spacing: ultra-dense near contact!
        let p = worldPos + reflDir * t;
        let clip = uLight.viewProj * vec4<f32>(p, 1.0);
        if (clip.w <= 0.0) { break; }
        let ndc = clip.xyz / clip.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (uv.x < 0.01 || uv.x > 0.99 || uv.y < 0.01 || uv.y > 0.99) { break; }
        let px = vec2<i32>(clamp(uv * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
        let sz = textureLoad(tDepth, px, 0);
        if (sz >= 0.99999) { prevT = t; continue; }
        if (ndc.z > sz + 0.00004) {
            let hitP = reconstructWorldPos((vec2<f32>(px) + 0.5) / res, sz);
            let err = length(hitP - p);
            let stepSize = max(0.0012, (t - prevT) * 2.5);
            if (err < stepSize) {
                let hitAlb = textureLoad(tRT0, px, 0).rgb;
                let hitN = normalize(textureLoad(tRT1, px, 0).xyz);
                let hitMetal = textureLoad(tRT3, px, 0).x;
                let hitRole = textureLoad(tRT3, px, 0).w;
                if (hitRole > 4.5) { return vec4<f32>(0.0); } // don't reflect floor onto top of board
                // Shade the reflected hit cleanly with key + overhead studio fill
                let kd = normalize(uLight.keyDir.xyz);
                let nl = max(0.0, dot(hitN, kd)) * 0.65 + 0.22;
                let hitL = hitAlb * mix(nl, nl * 1.45 + 0.25, hitMetal);
                let edgeFade = smoothstep(0.0, 0.08, min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y)));
                let distFade = 1.0 - smoothstep(maxLen * 0.55, maxLen, t);
                return vec4<f32>(hitL, edgeFade * distFade);
            }
        }
        prevT = t;
    }
    return vec4<f32>(0.0);
}

@fragment
fn fs_main(in : VsOut) -> @location(0) vec4<f32> {
    let res = uLight.screenParams.xy;
    let px = vec2<i32>(clamp(in.uv * res, vec2<f32>(0.0), res - vec2<f32>(1.0)));
    let depth = textureLoad(tDepth, px, 0);

    // Background / skybox when depth == 1.0
    if (depth >= 0.99999) {
        if (uLight.bgParams.w > 0.5) {
            return vec4<f32>(0.0, 0.0, 0.0, 0.0);
        }
        let farP = reconstructWorldPos(in.uv, 0.999);
        let rayDir = normalize(farP - uLight.cameraPos.xyz);
        if (uLight.lightParams.w > 0.5) {
            let envCol = sampleHdriDir(rayDir, 1.5) * uLight.lightParams.y;
            return vec4<f32>(envCol, 1.0);
        }
        // Subtle dark studio gradient backdrop (matches Filament dark/light modes)
        let grad = clamp(rayDir.y * 0.5 + 0.5, 0.0, 1.0);
        let bg = uLight.bgParams.rgb * mix(0.65, 1.15, grad);
        return vec4<f32>(bg, 1.0);
    }

    let rt0 = textureLoad(tRT0, px, 0);
    let rt1 = textureLoad(tRT1, px, 0);
    let rt2 = textureLoad(tRT2, px, 0);
    let rt3 = textureLoad(tRT3, px, 0);
    let rt4 = textureLoad(tRT4, px, 0);

    let base = rt0.rgb;
    let bakedAO = rt0.a;
    let N = normalize(rt1.xyz);
    let rough = max(0.06, rt1.a);
    let coatN = normalize(rt2.xyz);
    let clearCoat = rt2.a;
    let metal = rt3.x;
    let coatRough = max(0.06, rt3.y);
    let aniso = rt3.z;
    let role = i32(round(rt3.w));
    let tangentW = normalize(rt4.xyz);
    let reflectance = rt4.a;

    let worldPos = reconstructWorldPos(in.uv, depth);
    let V = normalize(uLight.cameraPos.xyz - worldPos);
    let nv = clamp(dot(N, V), 0.001, 1.0);
    let noise = ign(vec2<f32>(px), uLight.screenParams.z);

    let keyDir = normalize(uLight.keyDir.xyz);
    let shadowMap = sampleShadowMap(worldPos, N, noise);
    var contactSh = 1.0;
    if (shadowMap > 0.0 && role != 5) {
        contactSh = screenSpaceContactShadow(worldPos, keyDir, noise);
        if (uLight.screenParams.z <= 1.5) {
            contactSh = mix(1.0, contactSh, 0.55);
        }
    }
    let shadow = min(shadowMap, contactSh);
    let gtao = computeGTAO(in.uv, worldPos, N, noise);
    let totalAO = bakedAO * gtao;

    let isHdri = uLight.lightParams.w > 0.5;
    let isLightMode = uLight.lightParams.z > 0.5;
    let exposureScale = max(uLight.studio.z, 0.001);

    // =================== 1. CUTTING MAT / FLOOR SHADING (role == 5) ===================
    if (role == 5) {
        let matSheen = rt3.y;
        let floorSh = rt3.z;
        // Avoid quadruple-darkening the cutting mat around the board perimeter:
        // gbuffer.wgsl already attenuates base albedo slightly by floorSh, while the
        // shadow map + GTAO provide physical softbox contact shadowing.
        let matShadow = mix(0.24, 1.0, shadow);
        let matAO = mix(0.55, 1.0, gtao) * mix(0.70, 1.0, floorSh);
        let lighting = studioLighting(worldPos, N, V, rough, matShadow, matAO);
        let diffuse = base * (lighting.diffuse + 0.075);
        var sheen = vec3<f32>(0.0);
        if (!isLightMode) {
            let grazing = pow(1.0 - clamp(V.y, 0.0, 1.0), 5.0);
            let specF = 0.16 * reflectance * reflectance + grazing * matSheen * 0.45;
            if (isHdri) {
                sheen = sampleHdriDir(reflect(-V, N), clamp(rough * 5.0, 0.5, 6.0)) * uLight.lightParams.y;
            } else {
                let wide = smoothstep(0.28, 0.52, rough);
                sheen = mix(studioPanels(worldPos, V, N, rough), lighting.broadSpec, wide) + domeReflection(reflect(-V, N), rough);
            }
            sheen *= specF * mix(0.55, 1.0, floorSh) * mix(0.65, 1.0, gtao);
        }
        // Blend Stage 2 RT indirect bounce/reflections if active
        var color = (diffuse + sheen) * exposureScale;
        if (uLight.screenParams.w > 0.01) {
            let rtInd = textureLoad(tRtGI, px, 0).rgb;
            color = mix(color, color * 0.55 + rtInd * exposureScale, uLight.screenParams.w);
        }
        return vec4<f32>(color, 1.0);
    }

    // =================== 2. BOARD & COMPONENT STUDIO / HDRI SHADING ===================
    var roughT = rough;
    var roughB = rough;
    if (abs(aniso) > 0.01) {
        let aspect = sqrt(1.0 - 0.9 * clamp(aniso, -0.9, 0.9));
        roughT = rough / sqrt(aspect);
        roughB = rough * sqrt(aspect);
    }

    let f0 = mix(vec3<f32>(0.16 * reflectance * reflectance), base, metal);
    let fresnel = pow(1.0 - nv, 5.0);
    let F = mix(f0, max(f0, vec3<f32>(1.0 - rough * 0.74)), fresnel);

    var spec = vec3<f32>(0.0);
    var diffuseIrrad = vec3<f32>(0.0);
    let isComponent = role >= 2;

    if (isHdri) {
        let reflDir = reflect(-V, N);
        let mipLod = clamp(rough * 6.0, 0.0, 7.0);
        let envSpec = sampleHdriDir(reflDir, mipLod) * uLight.lightParams.y;
        let envDiff = sampleHdriDir(N, 6.0) * uLight.lightParams.y;
        spec = envSpec * F * (1.0 - 0.30 * rough * rough);
        diffuseIrrad = envDiff * 0.45 + vec3<f32>(1.0, 0.95, 0.90) * (max(0.0, dot(N, keyDir)) * shadow * uLight.lightParams.x * 0.25);
    } else {
        let light = studioPanelsAniso(worldPos, V, N, tangentW, roughT, roughB);
        let energy = ggxEnergy(rough * rough, nv);
        let comp = mix(vec3<f32>(energy), vec3<f32>(1.0), f0);
        let lighting = studioLighting(worldPos, N, V, rough, shadow, totalAO);
        let wide = smoothstep(0.25, 0.48, rough) * (1.0 - abs(aniso));
        let reflDir = reflect(-V, N);
        var envSpec = mix(light, lighting.broadSpec, wide) + domeReflection(reflDir, rough);
        // Glossy metallic component SSR (e.g. vertical USB-C shells, electrolytic cans, inductor end-caps
        // reflecting the PCB soldermask, pins, and neighboring components instead of empty dark space!)
        if (isComponent && metal > 0.35 && rough < 0.48 && uLight.screenParams.w < 0.5) {
            let ssrM = traceSSR(worldPos + N * 0.00015, reflDir, noise);
            let ssrStrength = ssrM.a * (1.0 - smoothstep(0.22, 0.48, rough));
            envSpec = mix(envSpec, ssrM.rgb * 1.15, ssrStrength * 0.85);
        }
        spec = envSpec * F * comp;
        diffuseIrrad = lighting.diffuse;
    }

    // Clearcoat lobe + screen-space glossy reflections on PCB soldermask & smooth surfaces
    var coatEnergy = 0.0;
    if (clearCoat > 0.01) {
        let cnv = clamp(dot(coatN, V), 0.0, 1.0);
        let coat = clearCoat * (0.04 + 0.96 * pow(1.0 - cnv, 5.0));
        var coatLight : vec3<f32>;
        if (isHdri) {
            coatLight = sampleHdriDir(reflect(-V, coatN), clamp(coatRough * 5.0, 0.0, 6.0)) * uLight.lightParams.y;
        } else {
            coatLight = studioPanels(worldPos, V, coatN, coatRough) + domeReflection(reflect(-V, coatN), coatRough);
        }
        // Screen-space glossy reflections (board clearcoat reflecting components & leads)
        if (!isComponent && uLight.screenParams.w < 0.5) {
            let ssr = traceSSR(worldPos + coatN * 0.00012, reflect(-V, coatN), noise);
            let ssrFade = ssr.a * (1.0 - smoothstep(0.18, 0.38, coatRough));
            coatLight = mix(coatLight, ssr.rgb, ssrFade * 0.85);
            spec = mix(spec, F * ssr.rgb, ssrFade * 0.45);
        }
        spec = mix(spec, coatLight, coat);
        coatEnergy = coat;
    }

    // Diffuse transmission under coat and approximate plastic wrap
    let diffuseScale = 1.0 - coatEnergy;
    let diffCol = base * (1.0 - metal) * diffuseScale * 0.95 * mix(0.45, 1.0, totalAO);
    var fill = vec3<f32>(1.04, 1.02, 1.00) * (0.055 + 0.020 * max(N.y, 0.0));
    if (isComponent) {
        let side = 1.0 - abs(N.y);
        let baseLuma = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
        let darkWall = side * (1.0 - metal) * (1.0 - smoothstep(0.018, 0.075, baseLuma));
        spec *= 1.0 - darkWall * 0.18;
        fill *= 1.0 - darkWall * 0.32;
        let pale = (1.0 - metal) * smoothstep(0.24, 0.50, baseLuma);
        let wrap = clamp(dot(N, keyDir) * 0.5 + 0.5, 0.0, 1.0);
        let thinRim = pow(1.0 - nv, 2.2) * side;
        fill += pale * (vec3<f32>(0.11, 0.095, 0.075) * wrap * mix(0.35, 1.0, totalAO)
                      + vec3<f32>(0.08, 0.068, 0.052) * thinRim * totalAO);

    } else {
        fill *= 0.85 * diffuseScale;
    }

    var totalRadiance = diffCol * (diffuseIrrad + fill) + spec * mix(0.60, 1.0, totalAO);

    // Routed FR4 walls & plated drill barrels warm multi-bounce scatter below top PCB plane
    let h = worldPos.y - uLight.cameraPos.w;
    let below = smoothstep(0.00004, 0.00038, -h);
    if (role == 2 && below > 0.001) {
        let access = 1.0 / (1.0 + max(0.0, -h) / 0.001);
        let fr4Bounce = base * vec3<f32>(0.065, 0.048, 0.028) * (1.0 - metal);
        let barrelBounce = base * vec3<f32>(0.065, 0.054, 0.036) * metal;
        totalRadiance = mix(totalRadiance, (totalRadiance * 0.65 + fr4Bounce + barrelBounce) * access, below);
    }

    // Stage 2 RT GI + RT Glossy Reflection blend (no-op when rtBlend == 0)
    if (uLight.screenParams.w > 0.01) {
        let rtInd = textureLoad(tRtGI, px, 0).rgb;
        totalRadiance = mix(totalRadiance, totalRadiance * 0.62 + rtInd, uLight.screenParams.w);
    }

    return vec4<f32>(max(totalRadiance * exposureScale, vec3<f32>(0.0)), 1.0);
}
