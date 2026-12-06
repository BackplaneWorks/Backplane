// The board viewer's shaders, compiled on the device the first time the
// viewer opens (so building the app needs no Metal toolchain).
//
// Each layer is drawn as coverage (R8, max blending, so overlapping copper
// never darkens), then laid over the frame in its colour and opacity.
// Tracks, outlines and dots are capsules with an analytic edge; fills go
// through the stencil (nonzero), so no polygon is triangulated beyond a
// fan. In 3D the same capsules are drawn on the board's faces: each end is
// projected, the capsule is widened in pixels by its depth, and the edge
// is measured in pixels, so layers stay sharp at any angle; the model's
// depth hides what is behind parts.
enum PlotShaders {
    static let source = #"""
#include <metal_stdlib>
using namespace metal;

struct U {
    float2 size;   // drawable, pixels
    float2 off;    // 2D: camera centre in micrometres; pixel = (p - off) * scale + size * 0.5
    float scale;   // 2D: pixels per micrometre
    float fade;    // coverage multiplier (a chunk fading in)
    float z;       // 3D: the face's height, micrometres
    float focal;   // 3D: pixels per unit at depth 1
    float4 color;  // the layer's colour and opacity
    float4x4 mvp;  // 3D: micrometres to clip space
    float4 light;  // retained uniform layout
    float4 eye, right, up, forward;
    float4 thermal; // enabled, Celsius, liquid fraction, exposure
};

struct Cap { float ax, ay, bx, by, r; };

struct CapOut {
    float4 pos [[position]];
    float2 a [[flat]];
    float2 dir [[flat]];
    float len [[flat]];
    float r [[flat]];
};

static float4 clip(float2 p, float2 size) {
    float2 c = p / size * 2.0 - 1.0;
    return float4(c.x, -c.y, 0, 1);
}

static float2 corner(uint vid, float2 A, float2 B, float R, thread float2 &dir, thread float &len) {
    float2 d = B - A;
    len = length(d);
    dir = len > 0.001 ? d / len : float2(1, 0);
    float2 n = float2(-dir.y, dir.x);
    float pad = R + 1.0;
    float2 uv = float2((vid & 1) ? 1.0 : -1.0, (vid & 2) ? 1.0 : -1.0);
    return (uv.x < 0 ? A - dir * pad : B + dir * pad) + n * (uv.y * pad);
}

vertex CapOut cap_v(uint vid [[vertex_id]], uint iid [[instance_id]],
                    const device Cap *caps [[buffer(0)]], constant U &u [[buffer(1)]]) {
    Cap c = caps[iid];
    float2 halfSize = u.size * 0.5;
    float2 A = (float2(c.ax, c.ay) - u.off) * u.scale + halfSize;
    float2 B = (float2(c.bx, c.by) - u.off) * u.scale + halfSize;
    // never thinner than a pixel (a zero-width KiCad line is a hairline)
    float R = max(c.r * u.scale, 0.5);
    float2 dir;
    float len;
    float2 p = corner(vid, A, B, R, dir, len);
    CapOut o;
    o.pos = clip(p, u.size);
    o.a = A;
    o.dir = dir;
    o.len = len;
    o.r = R;
    return o;
}

// the same capsule on a face in 3D: its ends projected, its width by depth
vertex CapOut cap3_v(uint vid [[vertex_id]], uint iid [[instance_id]],
                     const device Cap *caps [[buffer(0)]], constant U &u [[buffer(1)]]) {
    Cap c = caps[iid];
    float4 ca = u.mvp * float4(c.ax, c.ay, u.z, 1);
    float4 cb = u.mvp * float4(c.bx, c.by, u.z, 1);
    ca.w = max(ca.w, 1e-3);
    cb.w = max(cb.w, 1e-3);
    float2 A = float2(ca.x / ca.w * 0.5 + 0.5, 0.5 - ca.y / ca.w * 0.5) * u.size;
    float2 B = float2(cb.x / cb.w * 0.5 + 0.5, 0.5 - cb.y / cb.w * 0.5) * u.size;
    float R = max(c.r * u.focal / max(min(ca.w, cb.w), 1e-3), 0.5);
    float2 dir;
    float len;
    float2 p = corner(vid, A, B, R, dir, len);
    float4 e = (vid & 1) ? cb : ca;
    float2 n = p / u.size * 2.0 - 1.0;
    CapOut o;
    o.pos = float4(n.x * e.w, -n.y * e.w, e.z, e.w);
    o.a = A;
    o.dir = dir;
    o.len = len;
    o.r = R;
    return o;
}

// the edge is measured at the pixel itself (its position is in pixels);
// unit direction + length avoids float32 dot(ba, ba) overflow at 200x deep zoom.
fragment float4 cap_f(CapOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    float2 pa = i.pos.xy - i.a;
    float proj = clamp(dot(pa, i.dir), 0.0, i.len);
    float d = length(pa - i.dir * proj);
    return float4(clamp(i.r + 0.5 - d, 0.0, 1.0) * u.fade);
}

vertex float4 fill_v(uint vid [[vertex_id]], const device packed_float2 *pts [[buffer(0)]], constant U &u [[buffer(1)]]) {
    return clip((float2(pts[vid]) - u.off) * u.scale + u.size * 0.5, u.size);
}

vertex float4 fill3_v(uint vid [[vertex_id]], const device packed_float2 *pts [[buffer(0)]], constant U &u [[buffer(1)]]) {
    return u.mvp * float4(float2(pts[vid]), u.z, 1);
}

fragment float4 fill_f(constant U &u [[buffer(1)]]) {
    return float4(u.fade);
}

struct QOut { float4 pos [[position]]; };

vertex QOut quad_v(uint vid [[vertex_id]]) {
    float2 p = float2((vid << 1) & 2, vid & 2);
    QOut o;
    o.pos = float4(p * 2.0 - 1.0, 0, 1);
    return o;
}

fragment float4 quad_f(QOut i [[stage_in]], texture2d<float> cov [[texture(0)]], constant U &u [[buffer(1)]]) {
    float a = cov.read(uint2(i.pos.xy)).r * u.color.a;
    return float4(u.color.rgb * a, a);
}

// Authored linear RGB plus colour-estimated materials; no material identity
// or process physics is inferred. Matches solid-materials.js presentation.
struct MV { packed_float3 p; packed_float3 n; };
struct MOut { float4 pos [[position]]; float3 vc; float3 vn; float3 vp; float3 vm; float3 bary; };
float3 estimate(float3 c) {
  float hi=max(c.r,max(c.g,c.b)), lo=min(c.r,min(c.g,c.b));
  if(hi<0.12 && hi-lo<max(0.015,hi*0.45)) return float3(0.52,0.0,0.18);
  if(lo>0.85) return float3(0.72,0.0,0.06);
  if(c.r>0.18 && c.g>c.r*0.50 && c.g<c.r*1.02 && c.b<c.g*0.50) return float3(0.16,0.96,0.0);
  if(c.r>0.22 && c.g>c.r*0.22 && c.g<=c.r*0.50 && c.b<c.g*0.50) return float3(0.20,0.94,0.0);
  if(hi-lo<hi*0.16 && lo>0.18 && hi<0.9) return float3(0.22,0.90,0.0);
  if(c.r>c.b*1.25 && c.g>c.b*1.12 && c.r>0.06) return float3(0.76,0.0,0.0);
  if(hi-lo>max(0.015,hi*0.28)) return float3(0.32,0.0,0.45);
  return float3(0.55,0.0,0.0);
}
constant float PI = 3.14159265;
float3 fresnel(float3 f0, float h) { return f0 + (1.0 - f0) * pow(1.0 - h, 5.0); }
float3 light(float3 N, float3 V, float3 L, float3 base, float3 f0, float rough, float metal) {
  float3 H = normalize(V + L);
  float nl = max(dot(N,L), 0.0), nv = max(dot(N,V), 0.001), nh = max(dot(N,H), 0.0);
  float a = rough * rough, a2 = a * a, d = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / max(PI * d * d, 0.0001), k = (rough + 1.0) * (rough + 1.0) / 8.0;
  float G = (nl / (nl * (1.0-k) + k)) * (nv / (nv * (1.0-k) + k));
  float3 F = fresnel(f0, max(dot(V,H), 0.0));
  return (base * (1.0-metal) * (1.0-F) / PI + F * D * G / max(4.0*nl*nv, 0.001)) * nl;
}
// An analytic studio environment: broad neutral panels, darker between them, plus a subtle lower bounce diffuser.
// Rough surfaces widen the panels; metals reflect them instead of turning gray.
float3 studio(float3 R, float rough, float metal, float3 right, float3 up, float3 forward) {
  float3 q = float3(dot(R,right), dot(R,up), dot(R,-forward));
  float power = mix(180.0, 4.0, rough * rough);
  float strip = smoothstep(0.08, 0.36 + rough * 0.25, q.y) * smoothstep(0.92, 0.58 - rough * 0.18, q.y) * smoothstep(-0.75, -0.15, q.x) * smoothstep(0.85, 0.25, q.x);
  float key = pow(max(dot(q, normalize(float3(-0.42,0.68,0.60))),0.0),power);
  float fill = pow(max(dot(q, normalize(float3(0.82,0.28,0.50))),0.0),power*0.55);
  float lower = pow(max(dot(q, normalize(float3(0.0,-0.78,0.62))),0.0),mix(18.0,2.5,rough))*0.42;
  float face = pow(max(q.z, 0.0), mix(12.0, 2.0, rough)) * 0.52;
  float baffle=0.08+0.14*smoothstep(-0.55,0.10,q.y)+0.52*strip+0.45*smoothstep(0.65,0.92,q.y);
  return float3(baffle*mix(0.22,1.0,metal)) + float3(1.75,1.68,1.56)*key + float3(0.72,0.82,0.96)*fill + float3(0.55,0.58,0.62)*lower + float3(0.86,0.83,0.78)*face*mix(0.16,1.0,metal);
}
float3 srgb(float3 x) {
  return mix(12.92*x, 1.055*pow(max(x,float3(0.0)),float3(1.0/2.4))-0.055, step(float3(0.0031308),x));
}

// the 3D viewers' background: top to bottom, mixed in linear light by the
// pixel's y over the view's height (docs/VIEWER-BACKGROUND.md)
struct G { float4 top; float4 bottom; float2 size; };
static float3 unsrgb(float3 c) {
  return mix(c/12.92, pow((max(c,float3(0.0))+0.055)/1.055, float3(2.4)), step(float3(0.04045), c));
}
fragment float4 ground_f(QOut i [[stage_in]], constant G &g [[buffer(0)]]) {
  float t = clamp(i.pos.y / max(g.size.y, 1.0), 0.0, 1.0);
  return float4(clamp(srgb(mix(unsrgb(g.top.rgb), unsrgb(g.bottom.rgb), t)), 0.0, 1.0), 1.0);
}

vertex MOut mesh_v(uint vid [[vertex_id]], const device MV *vs [[buffer(0)]], const device uint *cs [[buffer(2)]], constant U &u [[buffer(1)]]) {
    MV v = vs[vid]; uint c = cs[vid]; MOut o;
    o.pos = u.mvp * float4(float3(v.p), 1);
    o.vc = float3((c >> 16) & 255, (c >> 8) & 255, c & 255) / 255.0;
    o.vn = float3(v.n) * float3(1,-1,1); o.vp = float3(v.p) * float3(1,-1,1);
    float3 m = estimate(o.vc);
    if (((c >> 24) & 255) != 0 && m.x < 0.74) m = float3(0.26, 0.0, 1.0);
    o.vm = m;
    uint corner = vid % 3;
    o.bary = float3(corner == 0 ? 1.0 : 0.0, corner == 1 ? 1.0 : 0.0, corner == 2 ? 1.0 : 0.0);
    return o;
}
static float3 shade(MOut i, constant U &u) {
    float3 vc=i.vc, vn=i.vn, vp=i.vp, vm=i.vm;
    float3 eye=u.eye.xyz, right=u.right.xyz, up=u.up.xyz, forward=u.forward.xyz, thermal=u.thermal.xyz;
    float exposure=u.thermal.w, orthographic=u.eye.w;

  float3 V = orthographic > 0.5 ? normalize(-forward) : normalize(eye-vp), N = normalize(vn);
  // The wire has double-sided CAD faces. Light whichever side is visible;
  // this does not change winding, handedness, geometry or silk orientation.
  if(dot(N,V)<0.0) N=-N;
  float rough=vm.x, metal=vm.y, nv=max(dot(N,V),0.0);
  float3 base=max(vc,float3(0.0)), f0=mix(float3(0.04),base,metal);
  float3 key=normalize(-right*0.55+up*0.75-forward*0.65);
  float3 fill=normalize(right*0.85+up*0.25-forward*0.35);
  float3 rim=normalize(-right*0.35-up*0.45+forward*0.82);
  float3 rgb=base*(1.0-metal)*(mix(0.30,0.72,step(0.70,rough))+0.12*max(dot(N,up),0.0)+0.06*max(dot(N,-up),0.0));
  rgb+=light(N,V,key,base,f0,rough,metal)*1.55;
  rgb+=light(N,V,fill,base,f0,rough,metal)*0.85;
  rgb+=light(N,V,rim,base,f0,rough,metal)*0.38;
  rgb+=studio(reflect(-V,N),rough,metal,right,up,forward)*fresnel(f0,nv)*(1.0-rough*0.35);
  rgb+=studio(reflect(-V,N),0.12,0.0,right,up,forward)*fresnel(float3(0.048),nv)*vm.z*0.95;
  // A display-only thermal overlay. No claim of per-part temperature/flow.
  float heat=clamp((thermal.y-25.0)/235.0,0.0,1.0);
  float3 tint=mix(float3(0.12,0.32,0.85),float3(1.0,0.15,0.02),heat);
  rgb=mix(rgb,mix(rgb,tint,0.44)+float3(0.1)*thermal.z*metal,thermal.x);
  rgb*=exp2(exposure);
  // Soft highlight shoulder; retain diffuse whites and dark material detail.
  rgb=rgb/(float3(1.0)+max(rgb-float3(0.8),float3(0.0))*0.28);
  rgb=clamp(srgb(rgb),0.0,1.0);
  return rgb;
}
fragment float4 mesh_f(MOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    return float4(shade(i, u), 1.0);
}
// Instanced screen-space sharp CAD crease edges (>30 deg dihedral) with proper near-plane clipping (zero streak).
struct EdgeSeg { packed_float3 a; packed_float3 b; };
struct EdgeOut { float4 pos [[position]]; float side; };
vertex EdgeOut edge3_v(uint vid [[vertex_id]], uint iid [[instance_id]],
                       const device EdgeSeg *segs [[buffer(0)]], constant U &u [[buffer(1)]]) {
    EdgeSeg s = segs[iid];
    float4 ca = u.mvp * float4(float3(s.a), 1.0);
    float4 cb = u.mvp * float4(float3(s.b), 1.0);
    EdgeOut o;
    const float wMin = 1e-3;
    if (ca.w <= wMin && cb.w <= wMin) {
        o.pos = float4(2.0, 2.0, 2.0, 1.0);
        o.side = 0.0;
        return o;
    }
    if (ca.w <= wMin) {
        float t = (wMin - ca.w) / max(cb.w - ca.w, 1e-6);
        ca = mix(ca, cb, t);
    } else if (cb.w <= wMin) {
        float t = (wMin - cb.w) / max(ca.w - cb.w, 1e-6);
        cb = mix(cb, ca, t);
    }
    float2 ndcA = ca.xy / ca.w;
    float2 ndcB = cb.xy / cb.w;
    float2 pxA = (ndcA * 0.5 + 0.5) * u.size;
    float2 pxB = (ndcB * 0.5 + 0.5) * u.size;
    float2 dir = pxB - pxA;
    float len = length(dir);
    float2 nrm = len > 1e-3 ? float2(-dir.y, dir.x) / len : float2(0.0, 1.0);
    float endBit = (vid & 1) ? 1.0 : 0.0;
    float side = (vid & 2) ? 1.0 : -1.0;
    float4 baseClip = endBit > 0.5 ? cb : ca;
    float2 basePx = endBit > 0.5 ? pxB : pxA;
    float halfWidthPx = max(u.size.x, u.size.y) > 1200.0 ? 1.55 : 1.15;
    float2 pPx = basePx + nrm * (side * halfWidthPx);
    float2 pNdc = pPx / u.size * 2.0 - 1.0;
    // Slight depth bias toward camera so sharp edges sit cleanly on coplanar faces without z-fighting.
    float biasedZ = max(0.0, baseClip.z - 0.00045 * baseClip.w);
    o.pos = float4(pNdc * baseClip.w, biasedZ, baseClip.w);
    o.side = side;
    return o;
}
fragment float4 edge3_f(EdgeOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    float a = clamp(1.0 - smoothstep(0.55, 1.0, abs(i.side)), 0.0, 1.0) * 0.92;
    float3 col = u.up.w > 0.5 ? float3(0.07, 0.10, 0.15) : float3(0.90, 0.95, 1.0);
    return float4(col * a, a);
}
// X-Ray inspection mode: translucent ghosted surface with Fresnel rim emphasis (premultiplied alpha).
fragment float4 mesh_fxray(MOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    float3 V = u.eye.w > 0.5 ? normalize(-u.forward.xyz) : normalize(u.eye.xyz - i.vp);
    float3 N = normalize(i.vn);
    if (dot(N, V) < 0.0) N = -N;
    float rim = pow(1.0 - max(dot(N, V), 0.0), 2.0);
    float3 col = shade(i, u);
    float3 rimTint = u.up.w > 0.5 ? float3(0.12, 0.36, 0.72) : float3(0.55, 0.82, 1.0);
    float3 rgb = mix(col, rimTint, rim * 0.55);
    float a = clamp(0.20 + 0.52 * rim, 0.18, 0.74);
    return float4(rgb * a, a);
}
// Wireframe inspection mode: anti-aliased barycentric edges with high contrast on dark & light backgrounds.
fragment float4 mesh_fwire(MOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    float3 d = fwidth(i.bary);
    float3 a3 = smoothstep(float3(0.0), max(d * 1.35, float3(1e-5)), i.bary);
    float edge = 1.0 - min(a3.x, min(a3.y, a3.z));
    if (edge < 0.05) discard_fragment();
    float3 wireTint = u.up.w > 0.5 ? mix(i.vc * 0.55, float3(0.10, 0.20, 0.34), 0.45) : mix(i.vc, float3(0.78, 0.90, 1.0), 0.45);
    float a = clamp(edge, 0.0, 1.0);
    return float4(wireTint * a, a);
}
// a part fading in: premultiplied by u.fade, blended over the frame
fragment float4 mesh_fa(MOut i [[stage_in]], constant U &u [[buffer(1)]]) {
    return float4(shade(i, u) * u.fade, u.fade);
}
"""#
}
