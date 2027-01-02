// Stage 1 Deferred G-Buffer Writer (Board, Components, Solder, Routed Edges, Cutting Mat)
// Cleanly ports board.mat, component.mat, and slate.mat with zero emissive smuggling.

struct FrameUniforms {
    viewProj      : mat4x4<f32>,
    invViewProj   : mat4x4<f32>,
    model         : mat4x4<f32>,
    cameraPos     : vec4<f32>, // xyz = eye, w = topPlaneY
    clipMin       : vec4<f32>,
    clipMax       : vec4<f32>,
    boardParams   : vec4<f32>, // x=maskOpacity, y=showSilkscreen, z=showCopperOnly, w=bakedAO
    boardParams2  : vec4<f32>, // x=normalStrength, y=clearCoatScale, z=roughnessScale, w=chromePreview
    maskTint      : vec4<f32>, // rgb = maskTint, w = tintActive
    maskBare      : vec4<f32>, // rgb = maskBare, w = isLightMode
    floorParams   : vec4<f32>, // x=invSpan, y=innerR, z=outerR, w=deskRoughness
    matParams     : vec4<f32>, // x=gridHalfX, y=gridHalfZ, z=stepM, w=matMode (0=off,1=on,2=hdriTrim)
    matLogoRect   : vec4<f32>, // x=x0, y=z0, z=invW, w=invH
    deskColor     : vec4<f32>, // rgb = baseColor, w = boardDiag
};

struct MaterialUniforms {
    baseColor   : vec4<f32>, // rgb + alpha
    factors     : vec4<f32>, // x=metallic, y=roughness, z=clearcoat, w=clearcoatRoughness
    brush       : vec4<f32>, // x=anisotropy, y=dirX, z=dirY, w=brushFilter
    maps        : vec4<f32>, // x=hasBaseTex, y=hasMrTex, z=normalScale(0=none), w=role (0=top,1=bot,2=edge,3=comp,4=solder,5=slate)
};

@group(0) @binding(0) var<uniform> uFrame : FrameUniforms;
@group(0) @binding(1) var sLinear : sampler;
@group(0) @binding(2) var tFloorShadow : texture_2d<f32>;
@group(0) @binding(3) var tMatLogo : texture_2d<f32>;

@group(1) @binding(0) var<uniform> uMat : MaterialUniforms;
@group(1) @binding(1) var tBaseColor : texture_2d<f32>;
@group(1) @binding(2) var tSurface   : texture_2d<f32>;
@group(1) @binding(3) var tNormal    : texture_2d<f32>;
@group(1) @binding(4) var tLayers    : texture_2d<f32>;

struct VsIn {
    @location(0) pos     : vec3<f32>,
    @location(1) normal  : vec3<f32>,
    @location(2) tangent : vec4<f32>,
    @location(3) uv      : vec2<f32>,
};

struct VsOut {
    @builtin(position) clipPos : vec4<f32>,
    @location(0) worldPos      : vec3<f32>,
    @location(1) worldNormal   : vec3<f32>,
    @location(2) worldTangent  : vec4<f32>,
    @location(3) uv            : vec2<f32>,
};

struct GBufferOut {
    @location(0) rt0 : vec4<f32>, // albedo.rgb, ao
    @location(1) rt1 : vec4<f32>, // worldNormal.xyz, roughness
    @location(2) rt2 : vec4<f32>, // coatNormal.xyz, clearcoat
    @location(3) rt3 : vec4<f32>, // metallic, coatRoughness, anisotropy, roleId
    @location(4) rt4 : vec4<f32>, // worldTangent.xyz, reflectance
};

@vertex
fn vs_main(v : VsIn) -> VsOut {
    let isSlate = uMat.maps.w > 4.5;
    let wp = select((uFrame.model * vec4<f32>(v.pos, 1.0)).xyz, v.pos, isSlate);
    let m3 = mat3x3<f32>(uFrame.model[0].xyz, uFrame.model[1].xyz, uFrame.model[2].xyz);
    let wn = select(normalize(m3 * v.normal), v.normal, isSlate);
    let wt = select(normalize(m3 * v.tangent.xyz), v.tangent.xyz, isSlate);

    var out : VsOut;
    out.clipPos = uFrame.viewProj * vec4<f32>(wp, 1.0);
    out.worldPos = wp;
    out.worldNormal = wn;
    out.worldTangent = vec4<f32>(wt, v.tangent.w);
    out.uv = v.uv;
    return out;
}

// --- Procedural helpers (ported verbatim from board.mat, component.mat, slate.mat) ---

fn hash21(cell : vec2<f32>) -> f32 {
    var h = fract(cell.xyx * vec3<f32>(0.1031, 0.1030, 0.0973));
    h += vec3<f32>(dot(h, h.yzx + vec3<f32>(33.33)));
    return fract((h.x + h.y) * h.z);
}

fn valueNoise2(p : vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn lacquerSlope(q : vec2<f32>, footprint : f32) -> vec2<f32> {
    let fade = 1.0 - smoothstep(0.24, 0.65, footprint);
    if (fade <= 0.0) { return vec2<f32>(0.0); }
    let cell = floor(q);
    let f = fract(q);
    let w = f * f * (3.0 - 2.0 * f);
    let a = hash21(cell);
    let b = hash21(cell + vec2<f32>(1.0, 0.0));
    let c = hash21(cell + vec2<f32>(0.0, 1.0));
    let d = hash21(cell + vec2<f32>(1.0, 1.0));
    return fade * 6.0 * f * (1.0 - f) * vec2<f32>(mix(b - a, d - c, w.y), mix(c - a, d - b, w.x));
}

fn fr4MicroSurface(pMeters : vec2<f32>, copperMask : f32) -> vec3<f32> {
    let mm = pMeters * 1000.0;
    let freq = 6.2831853 * vec2<f32>(44.0, 32.0) / 25.4;
    let phase = mm * freq;
    let weaveFp = max(length(dpdx(phase)), length(dpdy(phase))) / 6.2831853;
    let weaveFade = 1.0 - smoothstep(0.28, 0.80, weaveFp);
    let a = sin(phase * 0.5);
    let b = cos(phase * 0.5);
    let weights = vec2<f32>(0.54, 0.46);
    let weaveH = dot(weights, cos(phase)) + 0.32 * a.x * a.y;
    let weaveSlope = (-weights * sin(phase) + 0.16 * b * a.yx) * freq * weaveFade;
    let weaveAmt = mix(1.0, 0.40, copperMask);

    let g1 = mm * 9.0;
    let fp1 = max(length(dpdx(g1)), length(dpdy(g1)));
    let g2 = mm * 19.5 + vec2<f32>(13.7, 29.1);
    let fp2 = max(length(dpdx(g2)), length(dpdy(g2)));
    let g3 = mm * 38.0 + vec2<f32>(41.3, 17.9);
    let fp3 = max(length(dpdx(g3)), length(dpdy(g3)));
    let grit = lacquerSlope(g1, fp1) * 0.55
             + lacquerSlope(g2, fp2) * 0.85
             + lacquerSlope(g3, fp3) * 0.70;
    let totalSlope = weaveSlope * (0.0019 * weaveAmt) + grit * 0.032;
    return vec3<f32>(totalSlope, weaveH * weaveFade * weaveAmt);
}

fn sdRoundBox(p : vec2<f32>, b : vec2<f32>, r : f32) -> f32 {
    let q = abs(p) - b + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn matGridLine1D(coord : f32, spacing : f32, widthM : f32) -> f32 {
    let fw = max(fwidth(coord), 1e-6);
    let u = coord / spacing;
    let du = fw / spacing;
    let dist = abs(fract(u + 0.5) - 0.5) * spacing;
    let halfW = max(widthM * 0.5, fw * 0.55);
    let line = 1.0 - smoothstep(halfW - fw * 0.5, halfW + fw * 0.5, dist);
    let density = clamp(widthM / max(widthM, fw * 1.15), 0.0, 1.0);
    let nyquist = 1.0 - smoothstep(0.32, 0.72, du);
    return line * density * nyquist;
}

fn matSingleLine(coord : f32, targetPos : f32, widthM : f32) -> f32 {
    let fw = max(fwidth(coord), 1e-6);
    let dist = abs(coord - targetPos);
    let halfW = max(widthM * 0.5, fw * 0.55);
    let line = 1.0 - smoothstep(halfW - fw * 0.5, halfW + fw * 0.5, dist);
    let density = clamp(widthM / max(widthM, fw * 1.15), 0.0, 1.0);
    return line * density;
}

fn matBladeCuts(pMeters : vec2<f32>, pixSize : f32) -> vec2<f32> {
    let fade = 1.0 - smoothstep(0.00010, 0.00038, pixSize);
    if (fade <= 0.001) { return vec2<f32>(0.0); }
    let cm = pMeters * 100.0;
    var cut = 0.0;
    for (var layer = 0; layer < 2; layer = layer + 1) {
        let cellScale = select(0.27, 0.42, layer == 0);
        let q = cm * cellScale + vec2<f32>(f32(layer) * 17.3, f32(layer) * 9.1);
        let cid = floor(q);
        let f = fract(q) - 0.5;
        let rnd = hash21(cid + vec2<f32>(f32(layer) * 41.7, 13.1));
        if (rnd > 0.74) {
            let aRnd = hash21(cid * 1.7 + vec2<f32>(5.3, f32(layer) * 29.0));
            let ang = select(select(aRnd * 3.14159, 1.5708, aRnd < 0.55), 0.0, aRnd < 0.30);
            let dir = vec2<f32>(cos(ang), sin(ang));
            let nrm = vec2<f32>(-dir.y, dir.x);
            let off = (hash21(cid + vec2<f32>(11.1, 3.7)) - 0.5) * 0.45;
            let dPerp = abs(dot(f, nrm) - off);
            let dAlong = abs(dot(f, dir));
            let segLen = 0.22 + 0.24 * hash21(cid + vec2<f32>(2.9, 19.4));
            let width = max(0.0045, pixSize * 100.0 * cellScale * 1.15);
            let line = (1.0 - smoothstep(width * 0.45, width * 1.45, dPerp))
                     * (1.0 - smoothstep(segLen * 0.75, segLen, dAlong));
            cut = max(cut, line * (0.55 + 0.45 * (rnd - 0.74) / 0.26));
        }
    }
    return vec2<f32>(cut * fade, cut * fade * 0.085);
}

@fragment
fn fs_main(in : VsOut, @builtin(front_facing) frontFacing : bool) -> GBufferOut {
    let p = in.worldPos;
    let mn = uFrame.clipMin.xyz;
    let mx = uFrame.clipMax.xyz;
    let role = i32(round(uMat.maps.w));
    // The cutaway opens the assembly, not the desk it sits on.
    if (role != 5 && ((mx.x > mn.x && (p.x < mn.x || p.x > mx.x)) ||
                      (mx.y > mn.y && (p.y < mn.y || p.y > mx.y)) ||
                      (mx.z > mn.z && (p.z < mn.z || p.z > mx.z)))) {
        discard;
    }

    var N = normalize(in.worldNormal);
    if (!frontFacing) { N = -N; }
    var T = normalize(in.worldTangent.xyz - N * dot(in.worldTangent.xyz, N));
    if (dot(T, T) < 1e-6) {
        let refAxis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(N.x) < 0.9);
        T = normalize(cross(N, refAxis));
    }
    let B = cross(N, T) * in.worldTangent.w;
    let tbn = mat3x3<f32>(T, B, N);

    var out : GBufferOut;
    let uv = in.uv;

    // =================== 1. CUTTING MAT / STUDIO DESK (role == 5) ===================
    if (role == 5) {
        let invSpan = uFrame.floorParams.x;
        let innerR = max(uFrame.floorParams.y, 0.0001);
        let outerR = max(uFrame.floorParams.z, innerR + 0.0001);
        let r = length(p.xz);
        let t = clamp((r - innerR) / (outerR - innerR), 0.0, 1.0);
        let falloff = 1.0 - t * t * t * (t * (6.0 * t - 15.0) + 10.0);
        let isLight = uFrame.maskBare.w;

        var sh = 1.0;
        let shDims = textureDimensions(tFloorShadow, 0);
        if (invSpan > 0.0 && shDims.x > 1u) {
            let sUv = vec2<f32>(0.5 + p.x * invSpan, 0.5 + p.z * invSpan);
            let inBounds = step(0.005, sUv.x) * step(sUv.x, 0.995) * step(0.005, sUv.y) * step(sUv.y, 0.995);
            let sampled = textureSample(tFloorShadow, sLinear, clamp(sUv, vec2<f32>(0.005), vec2<f32>(0.995))).r;
            sh = mix(1.0, sampled, inBounds);
        }

        let outerColor = mix(vec3<f32>(0.00015, 0.00018, 0.00024), uFrame.deskColor.rgb * 0.45, isLight);
        var deskCol = mix(outerColor, uFrame.deskColor.rgb, falloff) * mix(0.14, 1.0, sh);
        let deskRough = mix(0.95, clamp(uFrame.floorParams.w, 0.24, 0.92), falloff);
        let deskRefl = mix(0.0, mix(0.08, 0.18, isLight), falloff) * mix(0.18, 1.0, sh);

        var col = deskCol;
        var rough = deskRough;
        var refl = deskRefl;
        var ao = mix(0.12, 1.0, sh);
        var matSheen = 0.85 * falloff;

        let matOn = uFrame.matParams.w;
        if (matOn < 0.5 && isLight < 0.5) {
            // Honed slate. Use the actual board diagonal, independent of mat margins.
            let x = clamp((r / uFrame.deskColor.w - 0.42) / 0.73, 0.0, 1.0);
            matSheen = 1.0 - x * x * x * (x * (6.0 * x - 15.0) + 10.0);
            col = mix(vec3<f32>(0.0005, 0.0006, 0.0009), vec3<f32>(0.0038, 0.0044, 0.0056), matSheen);
            rough = mix(0.94, 0.30, matSheen);
            refl = sqrt(0.13 * matSheen);
        }
        if (matOn > 0.5) {
            let gridHalf = uFrame.matParams.xy;
            let stepM = max(uFrame.matParams.z, 0.002);
            let borderM = stepM * 0.92;
            let matHalf = gridHalf + vec2<f32>(borderM);
            let cornerR = stepM * 0.65;

            let sdf = sdRoundBox(p.xz, matHalf, cornerR);
            if (matOn > 1.5 && sdf > stepM * 0.025) { discard; }
            let fp = fwidth(p.xz);
            let fwEdge = max(length(fp), 1e-5);
            let matMask = 1.0 - smoothstep(-fwEdge * 0.65, fwEdge * 0.65, sdf);

            let matDrop = 1.0 - 0.68 * exp(-max(sdf, 0.0) / (stepM * 0.36)) * (1.0 - matMask);
            deskCol *= matDrop;
            col = deskCol;
            ao *= mix(1.0, matDrop, 1.0 - matMask);

            let pixSize = max(fp.x, fp.y);
            let grainFade1 = 1.0 - smoothstep(0.00018, 0.00055, pixSize);
            let grainFade2 = 1.0 - smoothstep(0.00008, 0.00025, pixSize);
            let g1 = valueNoise2(p.xz * 2600.0) - 0.5;
            let g2 = valueNoise2(p.xz * 6800.0 + vec2<f32>(19.3)) - 0.5;
            let pvcGrain = g1 * 0.65 * grainFade1 + g2 * 0.35 * grainFade2;

            let inGrid2 = 1.0 - smoothstep(gridHalf - fp * 0.5, gridHalf + fp * 0.5, abs(p.xz));
            let inGrid = inGrid2.x * inGrid2.y;

            let majorGrid = max(matGridLine1D(p.x, stepM, stepM * 0.020), matGridLine1D(p.z, stepM, stepM * 0.020)) * inGrid;
            let accentGrid = max(matGridLine1D(p.x, stepM * 5.0, stepM * 0.030), matGridLine1D(p.z, stepM * 5.0, stepM * 0.030)) * inGrid;
            let subX = matGridLine1D(p.x + stepM * 0.5, stepM, stepM * 0.013);
            let subZ = matGridLine1D(p.z + stepM * 0.5, stepM, stepM * 0.013);
            let dashZ = smoothstep(0.38, 0.52, abs(fract(p.z / (stepM * 0.20)) - 0.5) * 2.0);
            let dashX = smoothstep(0.38, 0.52, abs(fract(p.x / (stepM * 0.20)) - 0.5) * 2.0);
            let subGrid = max(subX * dashZ, subZ * dashX) * inGrid;

            let frameX = matSingleLine(abs(p.x), gridHalf.x, stepM * 0.036) * inGrid2.y;
            let frameZ = matSingleLine(abs(p.z), gridHalf.y, stepM * 0.036) * inGrid2.x;
            let frameLine = max(frameX, frameZ);

            let outX = abs(p.x) - gridHalf.x;
            let outZ = abs(p.z) - gridHalf.y;
            let tick1X = matGridLine1D(p.x, stepM * 0.1, stepM * 0.011);
            let tick5X = matGridLine1D(p.x, stepM * 0.5, stepM * 0.015);
            let tick10X = matGridLine1D(p.x, stepM, stepM * 0.020);
            let tbZ1 = step(0.0, outZ) * (1.0 - smoothstep(stepM * 0.14 - fp.y, stepM * 0.14 + fp.y, outZ));
            let tbZ5 = step(0.0, outZ) * (1.0 - smoothstep(stepM * 0.22 - fp.y, stepM * 0.22 + fp.y, outZ));
            let tbZ10 = step(0.0, outZ) * (1.0 - smoothstep(stepM * 0.30 - fp.y, stepM * 0.30 + fp.y, outZ));
            let rulerTB = max(max(tick1X * tbZ1 * 0.45, tick5X * tbZ5 * 0.72), tick10X * tbZ10 * 0.92) * inGrid2.x;

            let tick1Z = matGridLine1D(p.z, stepM * 0.1, stepM * 0.011);
            let tick5Z = matGridLine1D(p.z, stepM * 0.5, stepM * 0.015);
            let tick10Z = matGridLine1D(p.z, stepM, stepM * 0.020);
            let tbX1 = step(0.0, outX) * (1.0 - smoothstep(stepM * 0.14 - fp.x, stepM * 0.14 + fp.x, outX));
            let tbX5 = step(0.0, outX) * (1.0 - smoothstep(stepM * 0.22 - fp.x, stepM * 0.22 + fp.x, outX));
            let tbX10 = step(0.0, outX) * (1.0 - smoothstep(stepM * 0.30 - fp.x, stepM * 0.30 + fp.x, outX));
            let rulerLR = max(max(tick1Z * tbX1 * 0.45, tick5Z * tbX5 * 0.72), tick10Z * tbX10 * 0.92) * inGrid2.y;

            var gridInk = max(max(majorGrid * 0.50, accentGrid * 0.72), subGrid * 0.18);
            gridInk = max(gridInk, max(frameLine * 0.78, max(rulerTB, rulerLR) * 0.62));

            let blade = matBladeCuts(p.xz, pixSize);
            gridInk *= (1.0 - 0.16 * blade.x);

            var logoAlpha = 0.0;
            var logoKnockout = 0.0;
            let logoDims = textureDimensions(tMatLogo, 0);
            let lUv = vec2<f32>((p.x - uFrame.matLogoRect.x) * uFrame.matLogoRect.z,
                                (p.z - uFrame.matLogoRect.y) * uFrame.matLogoRect.w);
            let logoSample = textureSample(tMatLogo, sLinear, clamp(lUv, vec2<f32>(0.0), vec2<f32>(1.0))).a;
            if (uFrame.matLogoRect.z > 0.0 && uFrame.matLogoRect.w > 0.0 && logoDims.x > 1u) {
                let kBox = abs(lUv - vec2<f32>(0.5)) - vec2<f32>(0.49, 0.46);
                let kSdf = length(max(kBox, vec2<f32>(0.0))) + min(max(kBox.x, kBox.y), 0.0) - 0.04;
                logoKnockout = 1.0 - smoothstep(-0.015, 0.015, kSdf);
                if (lUv.x >= 0.0 && lUv.x <= 1.0 && lUv.y >= 0.0 && lUv.y <= 1.0) {
                    logoAlpha = logoSample;
                }
            }
            gridInk *= (1.0 - logoKnockout);
            let matInk = clamp(max(gridInk, logoAlpha * 0.78), 0.0, 1.0);

            let rimBevel = smoothstep(-stepM * 0.14, 0.0, sdf);
            let pvcAlbedo = vec3<f32>(0.0105, 0.0112, 0.0130) * (1.0 + 0.09 * pvcGrain - 0.015 * blade.x) * (1.0 - 0.35 * rimBevel);
            let inkAlbedo = vec3<f32>(0.28, 0.30, 0.33);

            let matVignette = mix(mix(0.28, 1.0, falloff), 1.0, isLight);
            let matCol = mix(pvcAlbedo, inkAlbedo, matInk) * matVignette * mix(0.45, 1.0, sh);
            let matRough = clamp(mix(0.56 + 0.055 * pvcGrain - blade.y, 0.66, matInk), 0.36, 0.88);
            let matRefl = mix(0.14 + 0.04 * blade.x, 0.09, matInk) * mix(0.45, 1.0, sh);

            col = mix(deskCol, matCol, matMask);
            rough = mix(deskRough, matRough, matMask);
            refl = mix(deskRefl, matRefl, matMask);
            matSheen = mix(0.85, mix(0.56, 0.28, matInk), matMask) * falloff;
        }

        out.rt0 = vec4<f32>(col, ao);
        out.rt1 = vec4<f32>(vec3<f32>(0.0, 1.0, 0.0), rough);
        out.rt2 = vec4<f32>(vec3<f32>(0.0, 1.0, 0.0), 0.0);
        out.rt3 = vec4<f32>(0.0, matSheen, sh, 5.0);
        out.rt4 = vec4<f32>(vec3<f32>(1.0, 0.0, 0.0), refl);
        return out;
    }

    // =================== 2. PCB TOP / BOTTOM FACES (role == 0 || role == 1) ===================
    if (role == 0 || role == 1) {
        var s = textureSample(tSurface, sLinear, uv);
        var nTan = textureSample(tNormal, sLinear, uv).xyz * 2.0 - 1.0;
        var base = textureSample(tBaseColor, sLinear, uv).rgb;
        let baseLod5 = textureSampleLevel(tBaseColor, sLinear, uv, 5.0).rgb;
        let layerDims = textureDimensions(tLayers, 0);
        let layer = textureSample(tLayers, sLinear, uv);

        var tinted = mix(base * uFrame.maskTint.rgb, base, s.g);
        var visibility = 1.0;
        var silkMask = 0.0;
        var copperMask = 0.0;
        var padOpening = 0.0;

        if (layerDims.x > 1u) {
            let ink = layer.b * uFrame.boardParams.y;
            silkMask = ink;
            copperMask = layer.r;
            padOpening = step(0.5, layer.g) * s.g;
            let isolate = uFrame.boardParams.z;
            if (isolate > 0.5 && layer.r < 0.5) { discard; }
            let reveal = max(isolate, (1.0 - uFrame.boardParams.x) * (1.0 - layer.g) * (1.0 - ink));
            let metal = mix(vec3<f32>(0.17, 0.10, 0.05), vec3<f32>(0.90, 0.39, 0.14), layer.r);
            visibility = layer.a;
            let hidden = layer.b - ink;
            if (hidden > 0.0) {
                base = mix(base, baseLod5, hidden);
                s = mix(s, vec4<f32>(0.21, 0.0, 0.65, 0.09), hidden);
            }
            if (uFrame.maskTint.w > 0.5) {
                let pigment = mix(uFrame.maskBare.rgb, uFrame.maskTint.rgb, layer.r);
                tinted = mix(pigment * (0.6 + 0.4 * visibility), base, max(layer.g, ink));
            } else {
                tinted = base;
            }
            tinted = mix(tinted, metal * (0.7 + 0.3 * visibility), reveal);
            s = mix(s, vec4<f32>(mix(0.62, 0.22, layer.r), layer.r, 0.0, 0.12), reveal);
            nTan = vec3<f32>(nTan.xy * (1.0 - hidden), nTan.z);
        }

        if (silkMask > 0.001) {
            s.r = mix(s.r, 0.54, silkMask);
        }
        // Subtle 14 um micro-crystalline ENIG gold breakup on exposed pad openings
        let cCell = p.xz * 71428.0;
        let cFp = max(length(dpdx(cCell)), length(dpdy(cCell)));
        let cFade = 1.0 - smoothstep(0.35, 0.95, cFp);
        if (padOpening > 0.5 && cFade > 0.001) {
            let crys = hash21(floor(cCell)) - 0.5;
            s.r = clamp(s.r + crys * 0.14 * cFade, 0.06, 0.95);
        }

        // Suppress sub-2-LSB normal map quantization while keeping trace bevels, via dimples & raised silk
        // The baked board normal is authored in a bottom-origin UV frame.
        // GLB texture coordinates run down the image, so reverse the V slope.
        nTan.y = -nTan.y;
        let rawSlope = length(nTan.xy);
        nTan = vec3<f32>(nTan.xy * smoothstep(0.016, 0.036, rawSlope) * uFrame.boardParams2.x, nTan.z);

        let resin = (1.0 - s.g) * (1.0 - silkMask) * uFrame.boardParams.x;
        let micro = fr4MicroSurface(p.xz, copperMask);

        let ccN = normalize(tbn * normalize(vec3<f32>(nTan.xy - micro.xy * (0.65 * resin), nTan.z)));
        let surfN = normalize(tbn * normalize(vec3<f32>(nTan.xy - micro.xy * resin, nTan.z)));

        tinted *= 1.0 + micro.z * (0.022 * resin);
        var rough = clamp((s.r - micro.z * 0.016 * resin) * uFrame.boardParams2.z, 0.06, 0.98);
        var metallic = s.g;
        var clearCoat = clamp(s.b * uFrame.boardParams2.y, 0.0, 1.0);
        let clearCoatRough = clamp(s.a, 0.06, 0.60);
        let ao = mix(1.0, visibility, uFrame.boardParams.w);

        if (uFrame.boardParams2.w > 0.5) {
            tinted = vec3<f32>(0.90, 0.91, 0.93);
            metallic = 0.98;
            rough = 0.06;
            clearCoat = 0.0;
        }

        out.rt0 = vec4<f32>(tinted, ao);
        out.rt1 = vec4<f32>(surfN, rough);
        out.rt2 = vec4<f32>(ccN, clearCoat);
        out.rt3 = vec4<f32>(metallic, clearCoatRough, 0.0, f32(role));
        out.rt4 = vec4<f32>(T, 0.3436); // IOR 1.45, specular level 0.28
        return out;
    }

    // =================== 3. COMPONENTS, SOLDER, ROUTED BOARD EDGE (role == 2, 3, 4) ===================
    var base = uMat.baseColor.rgb;
    var metallic = uMat.factors.x;
    var rough = uMat.factors.y;
    var clearCoat = uMat.factors.z;
    let clearCoatRough = uMat.factors.w;

    let baseTex = textureSample(tBaseColor, sLinear, uv);
    if (uMat.maps.x > 0.5) {
        if (uMat.baseColor.a * baseTex.a < 0.08) { discard; }
        base *= baseTex.rgb;
    }
    let mrTex = textureSample(tSurface, sLinear, uv);
    let meanR = textureSampleLevel(tSurface, sLinear, uv, 10.0).g;
    if (uMat.maps.y > 0.5) {
        metallic *= mrTex.b;
        var r = mrTex.g;
        if (metallic > 0.6 && uMat.brush.w > 0.0) {
            r = mix(meanR, r, uMat.brush.w);
        }
        rough *= r;
    }

    let nTex = textureSample(tNormal, sLinear, uv).xyz * 2.0 - 1.0;
    let nDims = vec2<f32>(textureDimensions(tNormal, 0));
    let uvFoot = max(length(dpdx(uv * nDims)), length(dpdy(uv * nDims)));
    var surfN = N;
    if (uMat.maps.z > 0.0) {
        let brushFilter = 1.0 / (1.0 + 0.55 * uvFoot);
        let anisoSoft = select(1.0, 0.65, uMat.brush.w > 0.0);
        let tn = normalize(vec3<f32>(nTex.xy * (uMat.maps.z * brushFilter * anisoSoft), nTex.z));
        surfN = normalize(tbn * tn);
    }

    // 30 um mineral-filled epoxy mold grain on matte dark IC packages
    let pixM = max(length(dpdx(p)), length(dpdy(p)));
    let compLuma = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
    let moldFade = 1.0 - smoothstep(0.000018, 0.000065, pixM);
    if (metallic < 0.1 && compLuma < 0.08 && uFrame.boardParams2.w < 0.5 && moldFade > 0.001) {
        let cell = floor(p * 33333.0);
        var h3 = fract(cell * vec3<f32>(0.1031, 0.1030, 0.0973));
        h3 += vec3<f32>(dot(h3, h3.yzx + vec3<f32>(33.33)));
        let g = fract((h3.x + h3.y) * h3.z) - 0.5;
        rough = clamp(rough + g * 0.14 * moldFade, 0.15, 0.96);
    }

    // Routed FR4 laminated strata + CNC tool grooves below the top PCB plane
    let h = p.y - uFrame.cameraPos.w;
    let below = smoothstep(0.00004, 0.00038, -h);
    if (below > 0.001 && role == 2) {
        let strataFade = 1.0 - smoothstep(0.00005, 0.00018, pixM);
        let grooveFade = 1.0 - smoothstep(0.000025, 0.00009, pixM);
        let ply = sin(p.y * (6.2831853 / 0.00018) + sin(p.x * 1600.0 + p.z * 1600.0) * 0.5) * strataFade;
        let cnc = sin((p.x + p.z) * (6.2831853 / 0.000067)) * grooveFade;
        let wallPattern = 1.0 + (ply * 0.16 + cnc * 0.08) * (1.0 - metallic);
        base *= mix(1.0, wallPattern, below);
    }

    var aniso = uMat.brush.x;
    if (uMat.brush.w > 0.0) {
        aniso = max(0.42, aniso);
    }
    var worldBrushT = normalize(tbn * vec3<f32>(uMat.brush.yz, 0.0));
    worldBrushT = normalize(worldBrushT - surfN * dot(worldBrushT, surfN));
    if (dot(worldBrushT, worldBrushT) < 1e-6) { worldBrushT = T; }

    if (uFrame.boardParams2.w > 0.5) {
        base = vec3<f32>(0.90, 0.91, 0.93);
        metallic = 0.98;
        rough = 0.06;
        clearCoat = 0.0;
        aniso = 0.0;
    }

    out.rt0 = vec4<f32>(base, 1.0);
    out.rt1 = vec4<f32>(surfN, clamp(rough, 0.06, 0.98));
    out.rt2 = vec4<f32>(surfN, clamp(clearCoat, 0.0, 1.0));
    out.rt3 = vec4<f32>(clamp(metallic, 0.0, 1.0), clamp(clearCoatRough, 0.06, 0.60), aniso, f32(role));
    out.rt4 = vec4<f32>(worldBrushT, 0.5);
    return out;
}
