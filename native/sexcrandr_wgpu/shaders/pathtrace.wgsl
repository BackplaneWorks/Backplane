// Stage 2 uses jittered raster primary hits and a world-space SAH BVH for
// secondary and shadow rays. Rectangular lights and GGX sampling share MIS.
// The same lens and subpixel samples drive beauty and both OIDN guides.

struct StudioPanel {
    center : vec4<f32>, // xyz world position, w cotangent of half spread
    right : vec4<f32>,  // xyz unit basis, w half width
    up : vec4<f32>,     // xyz unit basis, w half height
    normal : vec4<f32>, // xyz emitting direction, w area
    radiance : vec4<f32>,
};

struct PathTraceUniforms {
    invViewProj : mat4x4<f32>,
    cameraPos   : vec4<f32>, // xyz = eye, w = boardTopY
    studio      : vec4<f32>, // x = boardDiagM, y = envRotRad, z = exposureScale (1.0), w = maxBounces
    lightParams : vec4<f32>, // x = keyIntensity, y = envIntensity, z = isLightMode, w = isHdri
    screenInfo  : vec4<f32>, // x = width, y = height, z = sampleIdx, w = numNodes
    bgParams    : vec4<f32>, // rgb = bgColor, w = gradient (-1), desk (0), transparent (1)
    matTint     : vec4<f32>, // rgb = maskTint, w = hasCustomTint
    floorInfo   : vec4<f32>, // rgb = deskColor, w = showMat
    panels : array<StudioPanel, 4>,
    clipMin     : vec4<f32>,
    clipMax     : vec4<f32>,
};

struct BvhNode {
    bmin        : vec3<f32>,
    leftOrFirst : u32,
    bmax        : vec3<f32>,
    count       : u32,
};

struct BvhTri {
    v0     : vec3<f32>,
    u0     : f32,
    e1     : vec3<f32>,
    v0_uv  : f32,
    e2     : vec3<f32>,
    u1     : f32,
    n0     : vec3<f32>,
    v1_uv  : f32,
    n1     : vec3<f32>,
    u2     : f32,
    n2     : vec3<f32>,
    v2_uv  : f32,
    matIdx : u32,
    role   : u32,
    pad0   : f32,
    pad1   : f32,
};

struct BvhMat {
    baseColor          : vec4<f32>,
    metallic           : f32,
    roughness          : f32,
    clearcoat          : f32,
    clearcoatRoughness : f32,
    anisotropy         : f32,
    role               : u32,
    pad0               : f32,
    pad1               : f32,
};

@group(0) @binding(0)  var<uniform> uPt : PathTraceUniforms;
@group(0) @binding(1)  var sLinear      : sampler;
@group(0) @binding(2)  var<storage, read> bvhNodes : array<BvhNode>;
@group(0) @binding(3)  var<storage, read> bvhTris  : array<BvhTri>;
@group(0) @binding(16) var<storage, read> bvhTriTail : array<BvhTri>;

fn readTriangle(index: u32) -> BvhTri {
    let count = arrayLength(&bvhTris);
    if (index < count) { return bvhTris[index]; }
    return bvhTriTail[index - count];
}

@group(0) @binding(4)  var<storage, read> bvhMats  : array<BvhMat>;
@group(0) @binding(5)  var tRT0         : texture_2d<f32>;
@group(0) @binding(6)  var tRT1         : texture_2d<f32>;
@group(0) @binding(7)  var tRT2         : texture_2d<f32>;
@group(0) @binding(8)  var tRT3         : texture_2d<f32>;
@group(0) @binding(9)  var tRT4         : texture_2d<f32>;
@group(0) @binding(10) var tDepth       : texture_depth_2d;
@group(0) @binding(11) var tHdri        : texture_2d<f32>;
@group(0) @binding(12) var tBoardTopBC  : texture_2d<f32>;
@group(0) @binding(13) var tBoardBotBC  : texture_2d<f32>;

@group(0) @binding(14) var tBoardTopSurface : texture_2d<f32>;
@group(0) @binding(15) var tBoardBotSurface : texture_2d<f32>;

@group(1) @binding(0) var outHdr    : texture_storage_2d<rgba32float, write>;
@group(1) @binding(1) var outAlbedo : texture_storage_2d<rgba32float, write>;
@group(1) @binding(2) var outNormal : texture_storage_2d<rgba32float, write>;

const PI     : f32 = 3.14159265359;
const INV_PI : f32 = 0.31830988618;

// Cranley-Patterson rotations decorrelate pixels and sampling dimensions.
// Integer R2 increments wrap modulo 2^32 without losing the low bits.
fn mixBits(seed : u32) -> u32 {
    var x = seed;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    return x ^ (x >> 16u);
}

fn sequence2D(pixel : u32, dim : u32, index : u32) -> vec2<f32> {
    let seed = pixel + dim * 0x9e3779b9u;
    let rotation = vec2<u32>(mixBits(seed), mixBits(seed ^ 0x85ebca6bu));
    let step = vec2<u32>(0xc13fa9a9u, 0x91e10da5u);
    // Random axis reflections reduce correlation between increments on
    // successive bounces. Both coordinates remain in [0,1).
    let delta = select(step, vec2<u32>(0u) - step, (rotation & vec2<u32>(1u)) != vec2<u32>(0u));
    return vec2<f32>((rotation + index * delta) >> vec2<u32>(8u)) * (1.0 / 16777216.0);
}

fn sequence1D(pixel : u32, dim : u32, index : u32) -> f32 {
    let shift = mixBits(pixel + dim * 0x9e3779b9u);
    // An invertible upper-triangular scramble keeps power-of-two prefixes
    // stratified without always pairing the same lobe with the same lamp.
    var j = index ^ ((index >> 1u) & shift);
    j ^= (j >> 2u) & (shift >> 8u);
    j ^= (j >> 4u) & (shift >> 16u);
    return f32((reverseBits(j) ^ shift) >> 8u) * (1.0 / 16777216.0);
}

// ======================== Coordinate Helpers ========================
fn reconstructWorldPos(uv : vec2<f32>, depth : f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, depth, 1.0);
    let wp = uPt.invViewProj * ndc;
    return wp.xyz / wp.w;
}

fn rotStudioY(v : vec3<f32>, angle : f32) -> vec3<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec3<f32>(c * v.x - s * v.z, v.y, s * v.x + c * v.z);
}

fn buildONB(n : vec3<f32>) -> mat3x3<f32> {
    let refAxis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.x) < 0.9);
    let t = normalize(cross(refAxis, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

// ======================== BVH2 Ray Traversal ========================
struct HitInfo {
    hit     : bool,
    t       : f32,
    triIdx  : u32,
    u       : f32,
    v       : f32,
    isFloor : bool,
};

fn intersectAabb(orig : vec3<f32>, invDir : vec3<f32>, bmin : vec3<f32>, bmax : vec3<f32>,
                 tMin : f32, tMax : f32) -> f32 {
    let t0 = (bmin - orig) * invDir;
    let t1 = (bmax - orig) * invDir;
    let tSmall = min(t0, t1);
    let tBig = max(t0, t1);
    let tEnter = max(max(tSmall.x, tSmall.y), max(tSmall.z, tMin));
    let tExit  = min(min(tBig.x, tBig.y), min(tBig.z, tMax));
    return select(1e30, tEnter, tExit >= tEnter);
}

fn safeInvDir(d : vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        select(1e12, 1.0 / d.x, abs(d.x) > 1e-10),
        select(1e12, 1.0 / d.y, abs(d.y) > 1e-10),
        select(1e12, 1.0 / d.z, abs(d.z) > 1e-10)
    );
}

// The same cutaway box as the G-buffer: rays pass through what it removed.
fn cutAway(p : vec3<f32>) -> bool {
    let mn = uPt.clipMin.xyz;
    let mx = uPt.clipMax.xyz;
    return any((mx > mn) & ((p < mn) | (p > mx)));
}

fn traceScene(orig : vec3<f32>, dir : vec3<f32>, tMin : f32, tMax : f32, includeFloor : bool, anyHit : bool) -> HitInfo {
    var best : HitInfo;
    best.hit = false;
    best.t = tMax;
    best.triIdx = 0u;
    best.u = 0.0;
    best.v = 0.0;
    best.isFloor = false;

    // Optional analytical cutting mat / studio desk plane at y = 0
    if (includeFloor && abs(uPt.bgParams.w) < 0.5 && dir.y < -1e-6) {
        let tf = -orig.y / dir.y;
        if (tf > tMin && tf < best.t) {
            let pFloor = orig + dir * tf;
            if (abs(pFloor.x) < 1.5 && abs(pFloor.z) < 1.5) {
                best.hit = true;
                best.t = tf;
                best.isFloor = true;
            }
        }
    }

    let numNodes = u32(uPt.screenInfo.w);
    if (numNodes == 0u) { return best; }

    let cutting = any(uPt.clipMax.xyz > uPt.clipMin.xyz);
    let invDir = safeInvDir(dir);
    if (intersectAabb(orig, invDir, bvhNodes[0].bmin, bvhNodes[0].bmax, tMin, best.t) >= 1e29) {
        return best;
    }

    // Keep the near child in a register. Only push deferred siblings.
    // The SAH builder caps the maximum number of splits at 32.
    var stack : array<u32, 32>;
    var sp = 0u;
    var current = 0u;
    loop {
        let node = bvhNodes[current];
        if (node.count > 0u) {
            let first = node.leftOrFirst;
            let last = first + node.count;
            for (var i = first; i < last; i = i + 1u) {
                let tri = readTriangle(i);
                let h = cross(dir, tri.e2);
                let a = dot(tri.e1, h);
                if (abs(a) < 1e-11) { continue; }
                let f = 1.0 / a;
                let s = orig - tri.v0;
                let u = f * dot(s, h);
                if (u < 0.0 || u > 1.0) { continue; }
                let q = cross(s, tri.e1);
                let v = f * dot(dir, q);
                if (v < 0.0 || u + v > 1.0) { continue; }
                let t = f * dot(tri.e2, q);
                if (t > tMin && t < best.t && !(cutting && cutAway(orig + dir * t))) {
                    best.hit = true;
                    if (anyHit) { return best; }
                    best.t = t;
                    best.triIdx = i;
                    best.u = u;
                    best.v = v;
                    best.isFloor = false;
                }
            }
        } else {
            let leftIdx = node.leftOrFirst;
            let rightIdx = leftIdx + 1u;
            let tL = intersectAabb(orig, invDir, bvhNodes[leftIdx].bmin, bvhNodes[leftIdx].bmax, tMin, best.t);
            let tR = intersectAabb(orig, invDir, bvhNodes[rightIdx].bmin, bvhNodes[rightIdx].bmax, tMin, best.t);
            if (min(tL, tR) < 1e29) {
                current = select(rightIdx, leftIdx, tL <= tR);
                if (max(tL, tR) < 1e29) {
                    stack[sp] = select(leftIdx, rightIdx, tL <= tR);
                    sp++;
                }
                continue;
            }
        }
        if (sp == 0u) { break; }
        sp--;
        current = stack[sp];
    }
    return best;
}

// ======================== Physical Studio Softboxes + Gobos + HDRI ========================
fn panelEmission(sb : StudioPanel, uv : vec2<f32>, cosine : f32) -> vec3<f32> {
    let r = max(0.0, 1.0 - length(uv));
    let scrim = 0.35 + 0.90 * r * r;
    let tangent = sqrt(max(0.0, 1.0 - cosine * cosine)) / max(1e-5, cosine);
    return sb.radiance.rgb * (scrim * max(0.0, 1.0 - tangent * sb.center.w));
}

fn reflectionCard(d : vec3<f32>, center : vec3<f32>, size : vec2<f32>) -> f32 {
    let axis = normalize(center);
    let t = dot(axis, d);
    if (t <= 0.2) { return 0.0; }
    let right = normalize(vec3<f32>(axis.z, 0.0, -axis.x));
    let uv = vec2<f32>(dot(d, right), dot(d, cross(axis, right))) * (2.0 * length(center) / t) / size;
    return (1.0 - smoothstep(1.0, 1.14, max(abs(uv.x), abs(uv.y)))) * max(0.45, 1.0 - 0.28 * dot(uv, uv));
}

fn studioDome(dir : vec3<f32>) -> vec3<f32> {
    if (uPt.lightParams.z > 0.5) { return vec3<f32>(0.42, 0.44, 0.47) * uPt.lightParams.y; }
    // Blender lat-long world maps have their seam along -X.
    let d = rotStudioY(dir, -uPt.studio.y) * vec3<f32>(-1, 1, -1);
    let y = d.y - 0.12;
    let neg = abs(d.x) > 0.65 && abs(d.y) < 0.48;
    var env = vec3<f32>(0.82, 0.90, 1.0) * select(0.014 + 0.065 * exp(-10.0 * y * y), 0.002, neg);
    env += vec3<f32>(1.0, 0.96, 0.90) * 1.4 * reflectionCard(d, vec3<f32>(-16,16,10), vec2<f32>(18,22));
    env += vec3<f32>(0.76, 0.88, 1.0) * 2.2 * reflectionCard(d, vec3<f32>(18,12,-16), vec2<f32>(24,7));
    env += vec3<f32>(0.96, 0.97, 1.0) * 1.5 * reflectionCard(d, vec3<f32>(-4,24,-10), vec2<f32>(12,12));
    return env * (0.45 * uPt.lightParams.y / 0.6);
}

fn sampleHdriEnv(dir : vec3<f32>) -> vec3<f32> {
    let d = normalize(rotStudioY(dir, -uPt.studio.y));
    let u = fract(atan2(d.z, d.x) / (2.0 * PI) + 0.5);
    let v = clamp(acos(clamp(d.y, -1.0, 1.0)) / PI, 0.001, 0.999);
    return textureSampleLevel(tHdri, sLinear, vec2<f32>(u, v), 0.0).rgb * uPt.lightParams.y;
}

// The world is sampled by the BSDF alone. Only area lamp hits compete
// with next-event estimation, including when two emitters overlap.
fn environment(orig : vec3<f32>, dir : vec3<f32>, bsdfPdf : f32, selection : f32) -> vec3<f32> {
    if (uPt.lightParams.w > 0.5) { return sampleHdriEnv(dir); }
    var result = studioDome(dir);
    for (var i = 0; i < 4; i++) {
        let sb = uPt.panels[i];
        let cosine = -dot(dir, sb.normal.xyz);
        if (cosine <= 1e-4) { continue; }
        let t = dot(orig - sb.center.xyz, sb.normal.xyz) / cosine;
        if (t <= 0.0) { continue; }
        let q = orig + dir * t - sb.center.xyz;
        let uv = vec2<f32>(dot(q, sb.right.xyz) / sb.right.w, dot(q, sb.up.xyz) / sb.up.w);
        if (max(abs(uv.x), abs(uv.y)) <= 1.0) {
            let pdf = t * t / max(1e-8, sb.normal.w * cosine);
            result += panelEmission(sb, uv, cosine) * powerHeuristic(bsdfPdf, pdf * selection);
        }
    }
    return result;
}

// ======================== Physically-Based BSDF (Aniso GGX + Multiscatter + Clearcoat) ========================
fn ggxEnergy(alpha : f32, nv : f32) -> f32 {
    let t = nv / (nv + alpha);
    let basis = vec4<f32>(1.0, t, t * t, t * t * t);
    let loss = vec4<f32>(0.07346, -0.41386, 2.73212, -2.43561)
        + alpha * (vec4<f32>(-0.18107, 0.11451, 0.69862, -2.57781)
        + alpha * (vec4<f32>(0.18501, 5.43337, -12.37942, 21.93563)
        + alpha * vec4<f32>(-0.05309, -2.23232, 4.98890, -9.67176)));
    return clamp(1.0 - (1.0 - t) * dot(basis, loss), 0.30, 1.0);
}

fn fresnelSchlick(f0 : vec3<f32>, cosTheta : f32) -> vec3<f32> {
    let x = clamp(1.0 - cosTheta, 0.0, 1.0);
    let x2 = x * x;
    return f0 + (vec3<f32>(1.0) - f0) * (x2 * x2 * x);
}

fn D_GGX_Aniso(hx : f32, hy : f32, hz : f32, ax : f32, ay : f32) -> f32 {
    let a2 = ax * ay;
    let d = (hx * hx) / (ax * ax) + (hy * hy) / (ay * ay) + hz * hz;
    return 1.0 / max(1e-7, PI * a2 * d * d);
}

fn G1_GGX_Aniso(vx : f32, vy : f32, vz : f32, ax : f32, ay : f32) -> f32 {
    let l = sqrt(1.0 + ((vx * ax) * (vx * ax) + (vy * ay) * (vy * ay)) / max(1e-7, vz * vz));
    return 2.0 / (1.0 + l);
}

// Heitz exact GGX VNDF importance sampling in tangent space
fn sampleGGX_VNDF(vLoc : vec3<f32>, ax : f32, ay : f32, u1 : f32, u2 : f32) -> vec3<f32> {
    let vh = normalize(vec3<f32>(ax * vLoc.x, ay * vLoc.y, vLoc.z));
    let lensq = vh.x * vh.x + vh.y * vh.y;
    let t1 = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(-vh.y, vh.x, 0.0) * inverseSqrt(lensq), lensq > 1e-7);
    let t2 = cross(vh, t1);
    let r = sqrt(clamp(u1, 0.0, 0.999999));
    let phi = 2.0 * PI * u2;
    let p1 = r * cos(phi);
    var p2 = r * sin(phi);
    let s = 0.5 * (1.0 + vh.z);
    p2 = (1.0 - s) * sqrt(max(0.0, 1.0 - p1 * p1)) + s * p2;
    let nh = p1 * t1 + p2 * t2 + sqrt(max(0.0, 1.0 - p1 * p1 - p2 * p2)) * vh;
    return normalize(vec3<f32>(ax * nh.x, ay * nh.y, max(0.001, nh.z)));
}

fn sampleCosineHemisphere(u1 : f32, u2 : f32) -> vec3<f32> {
    let r = sqrt(clamp(u1, 0.0, 0.999999));
    let phi = 2.0 * PI * u2;
    return vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(0.0, 1.0 - u1)));
}

struct Surface {
    pos         : vec3<f32>,
    N           : vec3<f32>,
    T           : vec3<f32>,
    B           : vec3<f32>,
    coatN       : vec3<f32>,
    albedo      : vec3<f32>,
    metal       : f32,
    rough       : f32,
    clearCoat   : f32,
    coatRough   : f32,
    aniso       : f32,
    reflectance : f32,
    role        : i32,
};

struct BsdfEval {
    f   : vec3<f32>, // BSDF * cos(N, L)
    pdf : f32,
};

fn computeLobeWeights(s : Surface, nv : f32) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.16 * s.reflectance * s.reflectance), s.albedo, s.metal);
    let specF = dot(fresnelSchlick(f0, nv), vec3<f32>(0.3333));
    let coatF = s.clearCoat * (0.04 + 0.96 * pow(1.0 - nv, 5.0));
    let diffW = (1.0 - s.metal) * (1.0 - coatF) * max(0.08, dot(s.albedo, vec3<f32>(0.2126, 0.7152, 0.0722)));
    let specW = max(0.06, specF * (1.0 - coatF));
    let coatW = coatF * 1.4;
    let sum = max(1e-5, diffW + specW + coatW);
    return vec3<f32>(diffW / sum, specW / sum, coatW / sum);
}

fn evalBsdf(s : Surface, V : vec3<f32>, L : vec3<f32>) -> BsdfEval {
    var out : BsdfEval;
    out.f = vec3<f32>(0.0);
    out.pdf = 0.0;

    let nl = dot(s.N, L);
    let nv = dot(s.N, V);
    if (nl <= 1e-5 || nv <= 1e-5) { return out; }

    let H = normalize(V + L);
    let nh = max(1e-5, dot(s.N, H));
    let vh = max(1e-5, dot(V, H));

    var roughT = max(0.045, s.rough);
    var roughB = roughT;
    if (abs(s.aniso) > 0.01) {
        let aspect = sqrt(1.0 - 0.9 * clamp(s.aniso, -0.9, 0.9));
        roughT = clamp(roughT / sqrt(aspect), 0.035, 0.98);
        roughB = clamp(roughB * sqrt(aspect), 0.035, 0.98);
    }
    let ax = roughT * roughT;
    let ay = roughB * roughB;
    let meanA = sqrt(ax * ay);

    let vLoc = vec3<f32>(dot(V, s.T), dot(V, s.B), nv);
    let lLoc = vec3<f32>(dot(L, s.T), dot(L, s.B), nl);
    let hLoc = vec3<f32>(dot(H, s.T), dot(H, s.B), nh);

    let f0 = mix(vec3<f32>(0.16 * s.reflectance * s.reflectance), s.albedo, s.metal);
    let F = fresnelSchlick(f0, vh);
    let D = D_GGX_Aniso(hLoc.x, hLoc.y, hLoc.z, ax, ay);
    let Gv = G1_GGX_Aniso(vLoc.x, vLoc.y, vLoc.z, ax, ay);
    let Gl = G1_GGX_Aniso(lLoc.x, lLoc.y, lLoc.z, ax, ay);
    let G = (Gv * Gl) / max(1e-6, Gv + Gl - Gv * Gl); // height-correlated approximation

    // Kulla-Conty multiscattering energy compensation (matches Cycles GGX Multiscatter!)
    let E_v = ggxEnergy(meanA, nv);
    let multiComp = vec3<f32>(1.0) + f0 * (1.0 / E_v - 1.0);
    let specBrdf = (D * G * F * multiComp) / max(1e-6, 4.0 * nv * nl);

    // Clearcoat lobe (IOR 1.50)
    var coatBrdf = 0.0;
    var coatPdf = 0.0;
    var coatAtten = 1.0;
    if (s.clearCoat > 0.01) {
        let cnl = dot(s.coatN, L);
        let cnv = dot(s.coatN, V);
        if (cnl > 1e-5 && cnv > 1e-5) {
            let cnh = max(1e-5, dot(s.coatN, H));
            let ca = max(0.035, s.coatRough) * max(0.035, s.coatRough);
            let ca2 = ca * ca;
            let cd = cnh * cnh * (ca2 - 1.0) + 1.0;
            let Dc = ca2 / max(1e-14, PI * cd * cd);
            let Fc = s.clearCoat * (0.04 + 0.96 * pow(1.0 - vh, 5.0));
            let Gvc = 2.0 / (1.0 + sqrt(1.0 + ca2 * (1.0 - cnv * cnv) / max(1e-6, cnv * cnv)));
            let Glc = 2.0 / (1.0 + sqrt(1.0 + ca2 * (1.0 - cnl * cnl) / max(1e-6, cnl * cnl)));
            coatBrdf = (Dc * Gvc * Glc * Fc) / max(1e-6, 4.0 * cnv * cnl);
            coatPdf = (Dc * Gvc * vh) / max(1e-6, 4.0 * cnv * vh);
            coatAtten = 1.0 - Fc;
        }
    }

    let diffBrdf = s.albedo * ((1.0 - s.metal) * INV_PI) * (vec3<f32>(1.0) - F);
    let totalBrdf = (diffBrdf + specBrdf) * coatAtten + vec3<f32>(coatBrdf);

    let w = computeLobeWeights(s, nv);
    let diffPdf = nl * INV_PI;
    let specPdf = (D * Gv) / max(1e-6, 4.0 * nv);
    out.f = totalBrdf * nl;
    out.pdf = w.x * diffPdf + w.y * specPdf + w.z * coatPdf;
    return out;
}

fn powerHeuristic(a : f32, b : f32) -> f32 {
    let a2 = a * a;
    return a2 / max(1e-12, a2 + b * b);
}

// Evaluate Next Event Estimation on one specific softbox (with real BVH shadow ray!)
fn evalSoftboxNEE(s : Surface, V : vec3<f32>, sbIdx : i32, u1 : f32, u2 : f32,
                  misScale : f32) -> vec3<f32> {
    let sb = uPt.panels[sbIdx];
    let su = u1 * 2.0 - 1.0;
    let sv = u2 * 2.0 - 1.0;
    let lightP = sb.center.xyz + sb.right.xyz * (su * sb.right.w) + sb.up.xyz * (sv * sb.up.w);
    let toLight = lightP - s.pos;
    let dist2 = dot(toLight, toLight);
    let dist = sqrt(dist2);
    let L = toLight / max(1e-6, dist);

    let nl = dot(s.N, L);
    let cosEmit = dot(-L, sb.normal.xyz);
    if (nl <= 1e-5 || cosEmit <= 1e-4) { return vec3<f32>(0.0); }

    let Le = panelEmission(sb, vec2<f32>(su, sv), cosEmit);
    if (all(Le <= vec3<f32>(0.0))) { return vec3<f32>(0.0); }
    let shadowOrig = s.pos + s.N * 0.00002;
    if (traceScene(shadowOrig, L, 0.00001, dist - 0.0002, false, true).hit) {
        return vec3<f32>(0.0);
    }

    let area = sb.normal.w;
    let lightPdf = dist2 / max(1e-8, area * cosEmit);
    let bsdf = evalBsdf(s, V, L);
    let wMis = powerHeuristic(lightPdf * misScale, bsdf.pdf);
    return (bsdf.f * Le * wMis) / max(1e-8, lightPdf);
}

// Reconstruct secondary bounce Surface from BVH HitInfo
fn buildHitSurface(hit : HitInfo, rayOrig : vec3<f32>, rayDir : vec3<f32>) -> Surface {
    var s : Surface;
    s.pos = rayOrig + rayDir * hit.t;
    if (hit.isFloor) {
        s.N = vec3<f32>(0.0, 1.0, 0.0);
        s.T = vec3<f32>(1.0, 0.0, 0.0);
        s.B = vec3<f32>(0.0, 0.0, 1.0);
        s.coatN = s.N;
        let isLight = uPt.lightParams.z > 0.5;
        s.albedo = select(vec3<f32>(0.012, 0.013, 0.015), uPt.floorInfo.rgb, isLight);
        s.metal = 0.0;
        s.rough = select(0.56, 0.62, isLight);
        s.clearCoat = 0.0;
        s.coatRough = 0.5;
        s.aniso = 0.0;
        s.reflectance = 0.35;
        if (!isLight && uPt.floorInfo.w < 0.5) {
            let r = length(s.pos.xz) / uPt.studio.x;
            let x = clamp((r - 0.42) / 0.73, 0.0, 1.0);
            let f = 1.0 - x*x*x*(x*(6.0*x - 15.0) + 10.0);
            s.albedo = mix(vec3<f32>(0.0005, 0.0006, 0.0009), uPt.floorInfo.rgb, f);
            s.rough = mix(0.94, 0.30, f);
            s.reflectance = sqrt(0.13 * f);
        }
        s.role = 5;
        return s;
    }

    let tri = readTriangle(hit.triIdx);
    let mat = bvhMats[tri.matIdx];
    let w = 1.0 - hit.u - hit.v;
    var N = normalize(tri.n0 * w + tri.n1 * hit.u + tri.n2 * hit.v);
    if (dot(N, rayDir) > 0.0) { N = -N; }
    let onb = buildONB(N);
    s.N = N;
    s.T = onb[0];
    s.B = onb[1];
    s.coatN = N;
    s.role = i32(tri.role);

    if (tri.role == 0u || tri.role == 1u) {
        // Interpolate board UVs at the secondary hit.
        let uv = vec2<f32>(tri.u0 * w + tri.u1 * hit.u + tri.u2 * hit.v,
                           tri.v0_uv * w + tri.v1_uv * hit.u + tri.v2_uv * hit.v);
        var bc : vec3<f32>;
        var surface : vec4<f32>;
        if (tri.role == 0u) {
            bc = textureSampleLevel(tBoardTopBC, sLinear, uv, 1.0).rgb;
            surface = textureSampleLevel(tBoardTopSurface, sLinear, uv, 1.0);
        } else {
            bc = textureSampleLevel(tBoardBotBC, sLinear, uv, 1.0).rgb;
            surface = textureSampleLevel(tBoardBotSurface, sLinear, uv, 1.0);
        }
        // Use the packed face maps for every finish, including silver and
        // exposed copper. A colour threshold cannot distinguish them from ink.
        s.albedo = mix(bc, bc * uPt.matTint.rgb, (1.0 - surface.g) * uPt.matTint.w);
        s.rough = clamp(surface.r, 0.06, 0.98);
        s.metal = surface.g;
        s.clearCoat = surface.b;
        s.coatRough = clamp(surface.a, 0.06, 0.60);
        s.aniso = 0.0;
        s.reflectance = 0.3436;
    } else {
        s.albedo = mat.baseColor.rgb;
        s.metal = mat.metallic;
        s.rough = clamp(mat.roughness, 0.08, 0.96);
        s.clearCoat = mat.clearcoat;
        s.coatRough = clamp(mat.clearcoatRoughness, 0.08, 0.6);
        s.aniso = mat.anisotropy;
        s.reflectance = 0.50;
    }
    return s;
}

// ======================== Main Compute Path Tracer Entry ========================
@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid : vec3<u32>) {
    let W = u32(uPt.screenInfo.x);
    let H = u32(uPt.screenInfo.y);
    if (gid.x >= W || gid.y >= H) { return; }

    let px = vec2<i32>(i32(gid.x), i32(gid.y));
    let uv = (vec2<f32>(f32(gid.x), f32(gid.y)) + vec2<f32>(0.5)) / uPt.screenInfo.xy;
    let depth = textureLoad(tDepth, px, 0);

    // Background / skybox pixel
    if (depth >= 0.99999) {
        if (uPt.bgParams.w > 0.5) {
            textureStore(outHdr, px, vec4<f32>(0.0, 0.0, 0.0, 0.0));
            textureStore(outAlbedo, px, vec4<f32>(0.0));
            textureStore(outNormal, px, vec4<f32>(0.0, 0.0, 1.0, 0.0));
            return;
        }
        let farP = reconstructWorldPos(uv, 0.999);
        let rayDir = normalize(farP - uPt.cameraPos.xyz);
        var bg : vec3<f32>;
        if (uPt.lightParams.w > 0.5) {
            bg = sampleHdriEnv(rayDir);
        } else {
            let grad = clamp(rayDir.y * 0.5 + 0.5, 0.0, 1.0);
            bg = uPt.bgParams.rgb * mix(0.65, 1.15, grad);
        }
        textureStore(outHdr, px, vec4<f32>(bg, 1.0));
        textureStore(outAlbedo, px, vec4<f32>(clamp(bg, vec3<f32>(0), vec3<f32>(1)), 1.0));
        textureStore(outNormal, px, vec4<f32>(0.0, 0.0, 1.0, 0.0));
        return;
    }

    // Load Primary Hit from Stage 1's Full-Detail Procedural G-Buffer!
    let rt0 = textureLoad(tRT0, px, 0);
    let rt1 = textureLoad(tRT1, px, 0);
    let rt2 = textureLoad(tRT2, px, 0);
    let rt3 = textureLoad(tRT3, px, 0);
    let rt4 = textureLoad(tRT4, px, 0);

    var surf : Surface;
    surf.pos         = reconstructWorldPos(uv, depth);
    surf.N           = normalize(rt1.xyz);
    surf.albedo      = rt0.rgb;
    surf.rough       = max(0.055, rt1.a);
    surf.coatN       = normalize(rt2.xyz);
    surf.clearCoat   = rt2.a;
    surf.metal       = rt3.x;
    surf.coatRough   = max(0.055, rt3.y);
    surf.aniso       = rt3.z;
    surf.role        = i32(round(rt3.w));
    surf.reflectance = max(0.15, rt4.a);
    // Floor role uses rt3.y for matSheen (smooth vignette falloff) & rt3.z for floorSh
    if (surf.role == 5) {
        surf.clearCoat = 0.0;
        surf.coatRough = 0.5;
        surf.aniso = 0.0;
        surf.reflectance = rt4.a;
    }

    var T = rt4.xyz - surf.N * dot(rt4.xyz, surf.N);
    if (dot(T, T) > 1e-6) {
        surf.T = normalize(T);
    } else {
        let onb = buildONB(surf.N);
        surf.T = onb[0];
    }
    surf.B = cross(surf.N, surf.T);

    var V = normalize(uPt.cameraPos.xyz - surf.pos);
    if (dot(surf.N, V) < 0.0) { surf.N = -surf.N; surf.coatN = -surf.coatN; }

    // First-hit guides retain mapped normals, the actual conductor colour
    // and dielectric F0. They use exactly the same AA and lens samples as beauty.
    let f0 = 0.16 * surf.reflectance * surf.reflectance;
    let dielectric = surf.albedo * (1.0 - f0) + f0;
    let aovAlb = mix(dielectric, surf.albedo, surf.metal);
    let coat = 0.04 * surf.clearCoat;
    let aovN = normalize(mix(surf.N, surf.coatN, surf.clearCoat));
    textureStore(outAlbedo, px, vec4<f32>(clamp(aovAlb * (1.0 - coat) + coat, vec3<f32>(0), vec3<f32>(1)), 1.0));
    textureStore(outNormal, px, vec4<f32>(aovN, 0.0));

    let pixel = gid.x + gid.y * W;
    let sample = u32(uPt.screenInfo.z) - 1u;
    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    let maxBounces = i32(round(uPt.studio.w));
    let isHdri = uPt.lightParams.w > 0.5;

    for (var bounce = 0; bounce < maxBounces; bounce = bounce + 1) {
        let dim = u32(bounce) * 8u;
        // 1. Direct Lighting (NEE) via real BVH shadow rays
        if (!isHdri) {
            if (bounce == 0) {
                // Stratify the first vertex by emitter.
                var direct0 = vec3<f32>(0.0);
                for (var li = 0; li < 4; li = li + 1) {
                    let uvLight = sequence2D(pixel, u32(li), sample);
                    direct0 += evalSoftboxNEE(surf, V, li, uvLight.x, uvLight.y, 1.0);
                }
                // Subtle thin-wall warm-ivory dielectric SSS wrap on pale plastic connectors
                if (surf.role == 3) {
                    let baseLuma = dot(surf.albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
                    let pale = (1.0 - surf.metal) * smoothstep(0.24, 0.50, baseLuma);
                    if (pale > 0.01) {
                        let nv0 = clamp(dot(surf.N, V), 0.0, 1.0);
                        let thinRim = pow(1.0 - nv0, 2.2) * (1.0 - abs(surf.N.y));
                        direct0 += surf.albedo * pale * vec3<f32>(0.06, 0.05, 0.038) * (0.35 + thinRim);
                    }
                }
                radiance += throughput * direct0;
            } else {
                // On secondary bounces, pick 1 of 4 softboxes uniformly (pdf * 0.25)
                let li = i32(sequence1D(pixel, dim, sample) * 4.0);
                let uvLight = sequence2D(pixel, dim + 1u, sample);
                let dBounce = evalSoftboxNEE(surf, V, li, uvLight.x, uvLight.y, 0.25) * 4.0;
                // Gentle indirect firefly clamp (matches Cycles sample_clamp_indirect = 8.0)
                let contrib = throughput * dBounce;
                let lum = dot(contrib, vec3<f32>(0.2126, 0.7152, 0.0722));
                let scale = select(1.0, 8.0 / lum, lum > 8.0);
                radiance += contrib * scale;
            }
        }

        // 2. Importance-sample next BSDF bounce direction
        let nv = max(1e-4, dot(surf.N, V));
        let wLobes = computeLobeWeights(surf, nv);
        let rLobe = sequence1D(pixel, dim + 4u, sample);
        let xi = sequence2D(pixel, dim + 5u, sample);
        let u1 = xi.x;
        let u2 = xi.y;

        var nextDir : vec3<f32>;
        if (rLobe < wLobes.x) {
            let dLoc = sampleCosineHemisphere(u1, u2);
            nextDir = normalize(surf.T * dLoc.x + surf.B * dLoc.y + surf.N * dLoc.z);
        } else if (rLobe < wLobes.x + wLobes.y) {
            var roughT = max(0.045, surf.rough);
            var roughB = roughT;
            if (abs(surf.aniso) > 0.01) {
                let aspect = sqrt(1.0 - 0.9 * clamp(surf.aniso, -0.9, 0.9));
                roughT = clamp(roughT / sqrt(aspect), 0.035, 0.98);
                roughB = clamp(roughB * sqrt(aspect), 0.035, 0.98);
            }
            let vLoc = vec3<f32>(dot(V, surf.T), dot(V, surf.B), nv);
            let hLoc = sampleGGX_VNDF(vLoc, roughT * roughT, roughB * roughB, u1, u2);
            let H = normalize(surf.T * hLoc.x + surf.B * hLoc.y + surf.N * hLoc.z);
            nextDir = reflect(-V, H);
        } else {
            let cOnb = buildONB(surf.coatN);
            let cnv = max(1e-4, dot(surf.coatN, V));
            let vLoc = vec3<f32>(dot(V, cOnb[0]), dot(V, cOnb[1]), cnv);
            let ca = max(0.035, surf.coatRough) * max(0.035, surf.coatRough);
            let hLoc = sampleGGX_VNDF(vLoc, ca, ca, u1, u2);
            let H = normalize(cOnb[0] * hLoc.x + cOnb[1] * hLoc.y + surf.coatN * hLoc.z);
            nextDir = reflect(-V, H);
        }

        if (dot(nextDir, surf.N) <= 1e-5) { break; }

        let bsdf = evalBsdf(surf, V, nextDir);
        if (bsdf.pdf <= 1e-7) { break; }

        let stepWeight = bsdf.f / bsdf.pdf;
        // Clamp extreme VNDF grazing weight spikes
        let wLum = max(stepWeight.r, max(stepWeight.g, stepWeight.b));
        let wScale = select(1.0, 6.0 / wLum, wLum > 6.0);
        throughput *= stepWeight * wScale;

        // 3. Trace bounce ray through GPU SAH BVH2 (+ floor plane)
        let rayOrig = surf.pos + surf.N * 0.00002;
        let hit = traceScene(rayOrig, nextDir, 0.00001, 100.0, surf.role != 5, false);
        if (!hit.hit) {
            // Ray escaped to studio softboxes / dark room / 360 HDRI!
            let selection = select(0.25, 1.0, bounce == 0);
            var envContrib = throughput * environment(rayOrig, nextDir, bsdf.pdf, selection);
            if (bounce >= 1) {
                let cLum = dot(envContrib, vec3<f32>(0.2126, 0.7152, 0.0722));
                if (cLum > 8.0) { envContrib *= 8.0 / cLum; }
            }
            radiance += envContrib;
            break;
        }

        // Russian roulette after bounce 1
        if (bounce >= 1) {
            let pSurv = clamp(max(throughput.r, max(throughput.g, throughput.b)), 0.08, 0.95);
            if (sequence1D(pixel, dim + 6u, sample) > pSurv) { break; }
            throughput /= pSurv;
        }

        surf = buildHitSurface(hit, rayOrig, nextDir);
        V = -nextDir;
    }

    // Bound exceptional radiance before accumulation
    if (any(radiance != radiance)) { radiance = vec3<f32>(0.0); }
    radiance = clamp(radiance, vec3<f32>(0.0), vec3<f32>(80.0));
    textureStore(outHdr, px, vec4<f32>(radiance * max(uPt.studio.z, 0.001), 1.0));
}
