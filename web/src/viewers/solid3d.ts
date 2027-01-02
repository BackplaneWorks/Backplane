// Raw WebGL2 3D viewer for Backplane boards (+ streaming parts) and Mech STEP models.
// Ports native/gpui/src/viewers/solid.wgsl & raster.rs:
//   - Linear RGB colors (0xTTRRGGBB, TT = transparency 0..255), sRGB transfer once on output
//   - PBR color-estimate material model (estimate, GGX lit, analytic studio env, fresnel, glossy soldermask coat)
//   - Two-pass rendering: opaque pass (depthMask true) -> translucent pass (TT > 0, depthMask false) -> fading parts
//   - Vertical linear-light Backdrop gradient (DARK #4d535e->#353a43, LIGHT #f5f6f8->#e1e4e9)
//   - Smooth vertex normals decoded off-thread by mesh-worker.ts; zero idle repaint loops

import { fnv1a64Hex, type CborValue } from "./cbor";
import { assetUrl } from "../asset-url";
import { solidViewAngles, type SolidViewName } from "./viewer-tools";
import type { t as Words } from "../i18n";
import type { HandView, MarkHand } from "./mark-hand";
import { rayHit, type MarkView, type Pt, type Vec3 } from "./design-marks";

export type SolidWireMode = "off" | "overlay" | "only";
export type SolidShadeMode = "studio" | "clay" | "normals";

export interface Solid3DCallbacks {
  onStatus?: (msg: string, streaming?: boolean) => void;
  /** The page's words, for the line over a STEP's rough first picture. Given from outside: this chunk is loaded alone. */
  t?: typeof Words;
  onUserMove?: () => void;
  /** What a view at rest close to a STEP asks for a finer model there (viewer.refine: `at` in mm, within `r`). */
  hub?: { rpc(method: "viewer.refine", params: Record<string, unknown>): Promise<unknown> };
  /** On a phone: the modes, and marks that stay where they are put on the model. Given from outside: this chunk is loaded alone. */
  hand?: ((view: HandView) => MarkHand) | null;
}

const FOV = (35 * Math.PI) / 180;
/** As the desktop's (native/gpui/src/viewers/solid.rs): a view that sees less than this share of a STEP asks for finer solids there. */
const REFINE_AT = 0.35;
const REST_MS = 300;

interface GpuSubBatch {
  vao: WebGLVertexArrayObject;
  posBuf: WebGLBuffer;
  nrmBuf: WebGLBuffer;
  colBuf: WebGLBuffer;
  vertCount: number;
}

interface GpuBatch {
  opaque: GpuSubBatch | null;
  translucent: GpuSubBatch | null;
  fadeStartMs: number; // 0 = board (always 1.0), >0 = streaming part fading in over 300ms
}

const BG_VERT_SRC = `#version 300 es
precision highp float;
out vec2 vUv;
void main() {
  float x = (gl_VertexID & 1) == 0 ? -1.0 : 1.0;
  float y = (gl_VertexID & 2) == 0 ? -1.0 : 1.0;
  vUv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
  gl_Position = vec4(x, y, 0.0, 1.0);
}
`;

const BG_FRAG_SRC = `#version 300 es
precision highp float;
in vec2 vUv;
uniform vec3 uBgTop;
uniform vec3 uBgBot;
out vec4 outColor;

vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

void main() {
  vec3 lin = mix(uBgTop, uBgBot, clamp(vUv.y, 0.0, 1.0));
  outColor = vec4(linearToSrgb(clamp(lin, 0.0, 1.0)), 1.0);
}
`;

const VERT_SRC = `#version 300 es
precision highp float;
layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNrm;
layout(location = 2) in vec4 aCol;

uniform mat4 uMvp;

out vec3 vPos;
out vec3 vNrm;
out vec4 vCol;
out vec3 vBary;

void main() {
  vPos = aPos;
  vNrm = aNrm;
  vCol = aCol;
  int vid = gl_VertexID % 3;
  vBary = vid == 0 ? vec3(1.0, 0.0, 0.0) : (vid == 1 ? vec3(0.0, 1.0, 0.0) : vec3(0.0, 0.0, 1.0));
  gl_Position = uMvp * vec4(aPos, 1.0);
}
`;

const FRAG_SRC = `#version 300 es
precision highp float;
in vec3 vPos;
in vec3 vNrm;
in vec4 vCol;
in vec3 vBary;

uniform vec3 uEye;
uniform vec3 uRight;
uniform vec3 uUp;
uniform vec3 uFwd;
uniform float uFade;
uniform int uWireMode;
uniform int uShadeMode;

out vec4 outColor;

const float PI = 3.14159265;

vec3 linearToSrgb(vec3 c) {
  vec3 lo = c * 12.92;
  vec3 hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
  return mix(lo, hi, step(vec3(0.0031308), c));
}

vec3 estimate(vec3 c) {
  float hi = max(c.r, max(c.g, c.b));
  float lo = min(c.r, min(c.g, c.b));
  if (hi < 0.12 && hi - lo < max(0.015, hi * 0.45)) return vec3(0.52, 0.0, 0.18);
  if (lo > 0.85) return vec3(0.72, 0.0, 0.06);
  if (c.r > 0.18 && c.g > c.r * 0.50 && c.g < c.r * 1.02 && c.b < c.g * 0.50) return vec3(0.16, 0.96, 0.0);
  if (c.r > 0.22 && c.g > c.r * 0.22 && c.g <= c.r * 0.50 && c.b < c.g * 0.50) return vec3(0.20, 0.94, 0.0);
  if (hi - lo < hi * 0.16 && lo > 0.18 && hi < 0.9) return vec3(0.22, 0.90, 0.0);
  if (c.r > c.b * 1.25 && c.g > c.b * 1.12 && c.r > 0.06) return vec3(0.76, 0.0, 0.0);
  if (hi - lo > max(0.015, hi * 0.28)) return vec3(0.32, 0.0, 0.45);
  return vec3(0.55, 0.0, 0.0);
}

vec3 fresnel(vec3 f0, float h) {
  return f0 + (vec3(1.0) - f0) * pow(1.0 - h, 5.0);
}

vec3 lit(vec3 N, vec3 V, vec3 L, vec3 base, vec3 f0, float rough, float metal) {
  vec3 H = normalize(V + L);
  float nl = max(dot(N, L), 0.0);
  float nv = max(dot(N, V), 0.001);
  float nh = max(dot(N, H), 0.0);
  float a = rough * rough;
  float a2 = a * a;
  float d = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / max(PI * d * d, 0.0001);
  float k = (rough + 1.0) * (rough + 1.0) / 8.0;
  float G = (nl / (nl * (1.0 - k) + k)) * (nv / (nv * (1.0 - k) + k));
  vec3 F = fresnel(f0, max(dot(V, H), 0.0));
  return (base * (1.0 - metal) * (vec3(1.0) - F) / PI + F * D * G / max(4.0 * nl * nv, 0.001)) * nl;
}

vec3 studio(vec3 R, float rough, float metal) {
  vec3 q = vec3(dot(R, uRight), dot(R, uUp), -dot(R, uFwd));
  float power = mix(180.0, 4.0, rough * rough);
  float strip = smoothstep(0.08, 0.36 + rough * 0.25, q.y) * smoothstep(0.92, 0.58 - rough * 0.18, q.y) * smoothstep(-0.75, -0.15, q.x) * smoothstep(0.85, 0.25, q.x);
  float key = pow(max(dot(q, normalize(vec3(-0.42, 0.68, 0.60))), 0.0), power);
  float fill = pow(max(dot(q, normalize(vec3(0.82, 0.28, 0.50))), 0.0), power * 0.55);
  float lower = pow(max(dot(q, normalize(vec3(0.0, -0.78, 0.62))), 0.0), mix(18.0, 2.5, rough)) * 0.42;
  float face = pow(max(q.z, 0.0), mix(12.0, 2.0, rough)) * 0.52;
  float baffle = 0.08 + 0.14 * smoothstep(-0.55, 0.10, q.y) + 0.52 * strip + 0.45 * smoothstep(0.65, 0.92, q.y);
  return vec3(baffle * mix(0.22, 1.0, metal)) + vec3(1.75, 1.68, 1.56) * key + vec3(0.72, 0.82, 0.96) * fill + vec3(0.55, 0.58, 0.62) * lower + vec3(0.86, 0.83, 0.78) * face * mix(0.16, 1.0, metal);
}

void main() {
  vec3 base = vCol.rgb;
  float alpha = vCol.a;
  vec3 m = estimate(base);
  // Translucent non-silk/FR4 layer (soldermask): glossy LPI epoxy coat matching solid.wgsl / raster.rs
  if (alpha < 0.999 && m.x < 0.74) {
    m = vec3(0.26, 0.0, 1.0);
  }
  float rough = m.x;
  float metal = m.y;
  float coat = m.z;

  vec3 V = normalize(uEye - vPos);
  vec3 N = normalize(vNrm);
  if (dot(N, V) < 0.0) N = -N;
  float nv = max(dot(N, V), 0.0);

  vec3 keyDir = normalize(-uRight * 0.55 + uUp * 0.75 - uFwd * 0.65);
  vec3 fillDir = normalize(uRight * 0.85 + uUp * 0.25 - uFwd * 0.35);
  vec3 rimDir = normalize(-uRight * 0.35 - uUp * 0.45 + uFwd * 0.82);

  vec3 rgb;
  if (uShadeMode == 2) {
    // Diagnostic world-normal shading
    rgb = N * 0.5 + vec3(0.5);
  } else if (uShadeMode == 1) {
    // Matte CAD clay shading for geometry & curvature inspection
    vec3 clay = vec3(0.62, 0.65, 0.70);
    float keyN = max(dot(N, keyDir), 0.0);
    float fillN = max(dot(N, fillDir), 0.0);
    float rimN = max(dot(N, rimDir), 0.0);
    rgb = clay * (0.24 + 0.68 * keyN + 0.32 * fillN + 0.18 * rimN);
  } else {
    vec3 f0 = mix(vec3(0.04), base, metal);
    rgb = base * (1.0 - metal) * (mix(0.30, 0.72, step(0.70, rough)) + 0.12 * max(dot(N, uUp), 0.0) + 0.06 * max(dot(N, -uUp), 0.0));
    rgb += lit(N, V, keyDir, base, f0, rough, metal) * 1.55;
    rgb += lit(N, V, fillDir, base, f0, rough, metal) * 0.85;
    rgb += lit(N, V, rimDir, base, f0, rough, metal) * 0.38;

    vec3 R = reflect(-V, N);
    rgb += studio(R, rough, metal) * fresnel(f0, nv) * (1.0 - rough * 0.35);
    if (coat > 0.0) {
      rgb += studio(R, 0.12, 0.0) * fresnel(vec3(0.048), nv) * coat * 0.95;
    }
    // Soft highlight shoulder
    rgb = rgb / (vec3(1.0) + max(rgb - vec3(0.8), vec3(0.0)) * 0.28);
  }

  float outAlpha = alpha * uFade;
  if (uWireMode > 0) {
    vec3 d = fwidth(vBary);
    vec3 a3 = smoothstep(vec3(0.0), d * 1.35, vBary);
    float edge = 1.0 - min(min(a3.x, a3.y), a3.z);
    vec3 wireCol = uShadeMode == 1 ? vec3(0.10, 0.14, 0.20) : vec3(0.18, 0.68, 0.98);
    if (uWireMode == 2) {
      if (edge < 0.08) discard;
      rgb = wireCol;
      outAlpha = edge * uFade;
    } else {
      rgb = mix(rgb, wireCol, edge * 0.72);
    }
  }
  outColor = vec4(linearToSrgb(clamp(rgb, 0.0, 1.0)), outAlpha);
}
`;

function srgbToLinearByte(c: number): number {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
}

// Backdrop::DARK (#4d535e -> #353a43) and Backdrop::LIGHT (#f5f6f8 -> #e1e4e9) in linear light
const BG_DARK_TOP: [number, number, number] = [
  srgbToLinearByte(0x4d),
  srgbToLinearByte(0x53),
  srgbToLinearByte(0x5e),
];
const BG_DARK_BOT: [number, number, number] = [
  srgbToLinearByte(0x35),
  srgbToLinearByte(0x3a),
  srgbToLinearByte(0x43),
];
const BG_LIGHT_TOP: [number, number, number] = [
  srgbToLinearByte(0xf5),
  srgbToLinearByte(0xf6),
  srgbToLinearByte(0xf8),
];
const BG_LIGHT_BOT: [number, number, number] = [
  srgbToLinearByte(0xe1),
  srgbToLinearByte(0xe4),
  srgbToLinearByte(0xe9),
];

function compileShader(gl: WebGL2RenderingContext, type: number, src: string): WebGLShader {
  const s = gl.createShader(type);
  if (!s) throw new Error("createShader failed");
  gl.shaderSource(s, src);
  gl.compileShader(s);
  if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(s) || "shader compile error";
    gl.deleteShader(s);
    throw new Error(log);
  }
  return s;
}

function linkProgram(gl: WebGL2RenderingContext, vertSrc: string, fragSrc: string): WebGLProgram {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vertSrc);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fragSrc);
  const prog = gl.createProgram();
  if (!prog) throw new Error("createProgram failed");
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const log = gl.getProgramInfoLog(prog) || "program link error";
    gl.deleteProgram(prog);
    throw new Error(log);
  }
  return prog;
}

// Column-major 4x4 matrix helpers
function mul4(a: Float32Array, b: Float32Array): Float32Array {
  const o = new Float32Array(16);
  for (let c = 0; c < 4; c++) {
    for (let r = 0; r < 4; r++) {
      o[c * 4 + r] =
        a[0 * 4 + r] * b[c * 4 + 0] +
        a[1 * 4 + r] * b[c * 4 + 1] +
        a[2 * 4 + r] * b[c * 4 + 2] +
        a[3 * 4 + r] * b[c * 4 + 3];
    }
  }
  return o;
}

function perspective(fovRad: number, aspect: number, near: number, far: number): Float32Array {
  const f = 1 / Math.tan(fovRad * 0.5);
  const nf = 1 / (near - far);
  const m = new Float32Array(16);
  m[0] = f / aspect;
  m[5] = f;
  m[10] = (far + near) * nf;
  m[11] = -1;
  m[14] = 2 * far * near * nf;
  return m;
}

function normalize3(v: [number, number, number]): [number, number, number] {
  const l = Math.hypot(v[0], v[1], v[2]) || 1;
  return [v[0] / l, v[1] / l, v[2] / l];
}

function cross3(a: [number, number, number], b: [number, number, number]): [number, number, number] {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}

function dot3(a: [number, number, number], b: [number, number, number]): number {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

export class Solid3DViewer {
  private canvas: HTMLCanvasElement;
  private gl: WebGL2RenderingContext | null = null;
  private bgProg: WebGLProgram | null = null;
  private bgVao: WebGLVertexArrayObject | null = null;
  private uBgTop: WebGLUniformLocation | null = null;
  private uBgBot: WebGLUniformLocation | null = null;
  private prog: WebGLProgram | null = null;
  private uMvp: WebGLUniformLocation | null = null;
  private uEye: WebGLUniformLocation | null = null;
  private uRight: WebGLUniformLocation | null = null;
  private uUp: WebGLUniformLocation | null = null;
  private uFwd: WebGLUniformLocation | null = null;
  private uFade: WebGLUniformLocation | null = null;
  private uWireMode: WebGLUniformLocation | null = null;
  private uShadeMode: WebGLUniformLocation | null = null;
  private worker: Worker | null = null;

  private boardBatch: GpuBatch | null = null;
  private partBatches: GpuBatch[] = [];
  private activeKey = "";
  private lastMeshId = "";
  private nextJobId = 1;
  private latestSolidJobId = 0;
  private latestIsRough = false;
  private partsTotal = 0;
  private partsDone = 0;

  // Orbit camera state
  private center: [number, number, number] = [0, 0, 0];
  private target: [number, number, number] = [0, 0, 0];
  private radius = 50;
  private dist = 120;
  private yaw = 0.6;
  private pitch = 0.7;
  private hasFitted = false;
  private userMoved = false;
  /** What is on show is a STEP's rough first picture (`level` 0): its model comes next, and no mark is put on it. */
  rough = false;
  private lightTheme = false;
  private wireMode: SolidWireMode = "off";
  private shadeMode: SolidShadeMode = "studio";

  private restTimer: ReturnType<typeof setTimeout> | undefined;
  private refined?: { at: [number, number, number]; r: number };
  private dirty = false;
  private rafId = 0;
  private pointers = new Map<number, { x: number; y: number; button: number; shift: boolean }>();
  private pinchDist = 0;
  private resizeObs: ResizeObserver;
  private cbs: Solid3DCallbacks;
  hand?: MarkHand;
  /** The corners of what is on show, for the place under a finger (kept only where there are marks). */
  private corners: Float32Array[] = [];
  private boardCornerCount = 0;
  private tapAt: { id: number; x: number; y: number } | null = null;

  /** The camera: what a model point (mm) is multiplied with, its eye and its axes. */
  private pose(w: number, h: number) {
    const cp = Math.cos(this.pitch), sp = Math.sin(this.pitch), cy = Math.cos(this.yaw), sy = Math.sin(this.yaw), g = this.target;
    const eye: Vec3 = [g[0] + this.dist * cp * sy, g[1] - this.dist * cp * cy, g[2] + this.dist * sp];
    const fwd = normalize3([g[0] - eye[0], g[1] - eye[1], g[2] - eye[2]]);
    const worldUp: Vec3 = Math.abs(fwd[2]) > 0.99 ? [0, 1, 0] : [0, 0, 1];
    const right = normalize3(cross3(fwd, worldUp)), up = cross3(right, fwd);
    const view = new Float32Array([
      right[0], up[0], -fwd[0], 0,
      right[1], up[1], -fwd[1], 0,
      right[2], up[2], -fwd[2], 0,
      -dot3(right, eye), -dot3(up, eye), dot3(fwd, eye), 1,
    ]);
    const near = Math.max(0.01, this.dist * 0.01), far = Math.max(this.dist * 12, this.radius * 24);
    return { eye, fwd, right, up, mvp: mul4(perspective(FOV, w / h, near, far), view) };
  }
  /** The plane through a mark's place that faces the reader, as a flat view in mm. */
  private lens(anchor?: Vec3): MarkView | null {
    const w = this.canvas.clientWidth, h = this.canvas.clientHeight;
    if (!anchor || !w || !h) return null;
    const { eye, fwd, right, up } = this.pose(w, h), d: Vec3 = [anchor[0] - eye[0], anchor[1] - eye[1], anchor[2] - eye[2]], depth = dot3(d, fwd);
    if (depth <= this.dist * 0.01) return null;
    const scale = h / 2 / Math.tan(FOV / 2) / depth;
    return { w, h, x: w / 2 + dot3(d, right) * scale, y: h / 2 - dot3(d, up) * scale, scale };
  }
  /** The place on the model under a finger; beside it, in the plane the camera turns about. */
  private place(p: Pt): Vec3 | undefined {
    const w = this.canvas.clientWidth, h = this.canvas.clientHeight;
    if (!w || !h) return undefined;
    const { eye, fwd, right, up } = this.pose(w, h), k = Math.tan(FOV / 2) / (h / 2), x = (p[0] - w / 2) * k, y = (h / 2 - p[1]) * k;
    const d = [0, 1, 2].map((i) => fwd[i] + right[i] * x + up[i] * y) as Vec3;
    let t = Infinity;
    for (const c of this.corners) { const hit = rayHit(c, eye, d); if (hit !== null && hit < t) t = hit; }
    if (t === Infinity) t = this.dist;
    return [eye[0] + d[0] * t, eye[1] + d[1] * t, eye[2] + d[2] * t];
  }
  /** The pose viewer.mech_select takes: for the hub's own points (µm, y down), depth 0 to 1. */
  hubPose(): number[] {
    const m = Array.from(this.pose(this.canvas.clientWidth || 1, this.canvas.clientHeight || 1).mvp);
    for (let c = 0; c < 4; c++) m[c * 4 + 2] = (m[c * 4 + 2] + m[c * 4 + 3]) / 2;
    return m.map((v, i) => (i < 12 ? (v / 1000) * (i >= 4 && i < 8 ? -1 : 1) : v));
  }
  size(): [number, number] { return [this.canvas.clientWidth, this.canvas.clientHeight]; }

  private line?: HTMLElement;

  constructor(private container: HTMLElement, cbs: Solid3DCallbacks = {}) {
    this.cbs = cbs;
    this.canvas = document.createElement("canvas");
    this.canvas.className = "bp-viewer-canvas";
    this.canvas.style.width = "100%";
    this.canvas.style.height = "100%";
    this.canvas.style.display = "block";
    this.canvas.style.touchAction = "none";
    container.appendChild(this.canvas);

    const gl = this.canvas.getContext("webgl2", {
      antialias: true,
      alpha: false,
      preserveDrawingBuffer: true, // allows headless screenshot inspection
    });
    if (gl) {
      this.gl = gl;
      this.bgProg = linkProgram(gl, BG_VERT_SRC, BG_FRAG_SRC);
      this.bgVao = gl.createVertexArray();
      this.uBgTop = gl.getUniformLocation(this.bgProg, "uBgTop");
      this.uBgBot = gl.getUniformLocation(this.bgProg, "uBgBot");

      this.prog = linkProgram(gl, VERT_SRC, FRAG_SRC);
      this.uMvp = gl.getUniformLocation(this.prog, "uMvp");
      this.uEye = gl.getUniformLocation(this.prog, "uEye");
      this.uRight = gl.getUniformLocation(this.prog, "uRight");
      this.uUp = gl.getUniformLocation(this.prog, "uUp");
      this.uFwd = gl.getUniformLocation(this.prog, "uFwd");
      this.uFade = gl.getUniformLocation(this.prog, "uFade");
      this.uWireMode = gl.getUniformLocation(this.prog, "uWireMode");
      this.uShadeMode = gl.getUniformLocation(this.prog, "uShadeMode");
      gl.enable(gl.DEPTH_TEST);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    } else {
      this.cbs.onStatus?.("WebGL2 is unavailable in this browser");
    }

    try {
      this.worker = new Worker(assetUrl("mesh-worker.js"), { type: "module" });
      this.worker.onmessage = (ev) => this.onWorkerMessage(ev.data);
    } catch {
      this.cbs.onStatus?.("3D worker unavailable");
    }

    this.resizeObs = new ResizeObserver(() => this.scheduleDraw());
    this.resizeObs.observe(this.canvas);

    if (cbs.hand) this.hand = cbs.hand({ canvas: this.canvas, draw: () => { this.draw(performance.now()); }, view: (a) => this.lens(a), place: (p) => this.place(p), waits: () => { if (this.rough) this.say(this.t("viewer.detail.mark", "Marks can be placed once the full detail is here")); return this.rough; }, panBy: (dx, dy) => { this.slide(dx, dy); this.scheduleDraw(); }, keep: () => { const was = [...this.target]; return () => { was.forEach((v, i) => { this.target[i] = v; }); this.scheduleDraw(); }; } });
    this.canvas.addEventListener("pointerdown", this.onPointerDown);
    this.canvas.addEventListener("pointermove", this.onPointerMove);
    this.canvas.addEventListener("pointerup", this.onPointerUp);
    this.canvas.addEventListener("pointercancel", this.onPointerUp);
    this.canvas.addEventListener("wheel", this.onWheel, { passive: false });
    this.canvas.addEventListener("dblclick", this.onDblClick);
    this.canvas.addEventListener("contextmenu", this.onContextMenu);
  }

  /** Whether the model on show is of `key`. */
  shows(key: string): boolean { return this.activeKey === key && !!this.boardBatch; }

  /** Cached mesh key+id for `viewer.watch {kept}` to skip re-sending unchanged boards. */
  keptToken(): string {
    return this.activeKey && this.lastMeshId ? `${this.activeKey}\t${this.lastMeshId}` : "";
  }

  setTheme(light: boolean): void {
    if (this.lightTheme !== light) {
      this.lightTheme = light;
      this.scheduleDraw();
    }
  }

  getWireframe(): SolidWireMode {
    return this.wireMode;
  }

  setWireframe(mode: SolidWireMode): void {
    if (this.wireMode !== mode) {
      this.wireMode = mode;
      this.scheduleDraw();
    }
  }

  cycleWireframe(): SolidWireMode {
    const next: SolidWireMode =
      this.wireMode === "off" ? "overlay" : this.wireMode === "overlay" ? "only" : "off";
    this.setWireframe(next);
    return next;
  }

  getShading(): SolidShadeMode {
    return this.shadeMode;
  }

  setShading(mode: SolidShadeMode): void {
    if (this.shadeMode !== mode) {
      this.shadeMode = mode;
      this.scheduleDraw();
    }
  }

  cycleShading(): SolidShadeMode {
    const next: SolidShadeMode =
      this.shadeMode === "studio" ? "clay" : this.shadeMode === "clay" ? "normals" : "studio";
    this.setShading(next);
    return next;
  }

  /** Directly upload pre-tessellated triangles (e.g. from browser OCCT WASM / GLB / STL) without a hub. */
  loadRawMesh(
    key: string,
    positions: Float32Array,
    normals: Float32Array,
    colors: Float32Array,
    center: [number, number, number],
    radius: number
  ): void {
    if (!this.gl) return;
    const sameKey = this.activeKey === key;
    this.activeKey = key;
    if (!sameKey) {
      this.hasFitted = false;
      this.userMoved = false;
      this.refined = undefined;
    }
    this.clearParts();
    this.rough = false;
    if (this.hand) {
      this.corners = [positions];
      this.boardCornerCount = 1;
    }
    const triCount = Math.floor(positions.length / 9);
    const triColors = new Uint32Array(triCount);
    for (let t = 0; t < triCount; t++) {
      const base = t * 12;
      const r = Math.max(0, Math.min(255, Math.round((colors[base] ?? 0.7) * 255)));
      const g = Math.max(0, Math.min(255, Math.round((colors[base + 1] ?? 0.7) * 255)));
      const b = Math.max(0, Math.min(255, Math.round((colors[base + 2] ?? 0.7) * 255)));
      const a = colors[base + 3] ?? 1.0;
      const tr = Math.max(0, Math.min(255, Math.round((1.0 - a) * 255)));
      triColors[t] = ((tr << 24) | (r << 16) | (g << 8) | b) >>> 0;
    }
    this.boardBatch = this.uploadBatch(positions, normals, triColors, 0, this.boardBatch);
    const nextCenter: [number, number, number] = [center[0], center[1], center[2]];
    const nextRadius = Math.max(radius, 0.001);
    const shouldFit = !this.hasFitted || !this.userMoved || this.needsRefit(nextCenter, nextRadius);
    this.center = nextCenter;
    this.radius = nextRadius;
    if (shouldFit) {
      this.target = [nextCenter[0], nextCenter[1], nextCenter[2]];
      this.fit();
    }
    this.cbs.onStatus?.("");
    this.scheduleDraw();
  }

  private needsRefit(nextCenter: [number, number, number], nextRadius: number): boolean {
    const d = Math.hypot(
      nextCenter[0] - this.center[0],
      nextCenter[1] - this.center[1],
      nextCenter[2] - this.center[2]
    );
    return d > nextRadius * 0.2 || Math.abs(nextRadius - this.radius) > nextRadius * 0.2;
  }

  /** Handle a decoded binary CBOR solid/parts/part frame. */
  handleFrame(map: Record<string, CborValue>): void {
    const key = typeof map.key === "string" ? map.key : "";
    if (!key) return;
    const enc =
      typeof map.meshEnc === "string"
        ? map.meshEnc
        : typeof map.enc === "string"
          ? map.enc
          : undefined;

    // 1. Bare/full solid mesh frame
    if (map.mesh instanceof Uint8Array && typeof map.n === "number" && !map.part) {
      const sameKey = this.activeKey === key;
      this.activeKey = key;
      if (!sameKey) {
        this.hasFitted = false;
        this.userMoved = false;
        this.refined = undefined;
      }
      const same = map.same instanceof Uint8Array ? new Uint8Array(map.same) : undefined; // its equal parts, written once
      // (a rough picture is never named as held: the model is what the hub compares)
      const rough = map.level === 0;
      this.lastMeshId = rough ? "" : typeof map.id === "string" ? map.id : fnv1a64Hex(map.mesh);
      this.clearParts();
      if (!this.boardBatch || !sameKey) {
        this.cbs.onStatus?.("Building 3D model…");
      }
      const meshCopy = new Uint8Array(map.mesh);
      const facesCopy = map.faces instanceof Uint8Array ? new Uint8Array(map.faces) : undefined;
      const transfers: Transferable[] = [meshCopy.buffer];
      if (facesCopy) transfers.push(facesCopy.buffer);
      if (same) transfers.push(same.buffer);
      const jobId = this.nextJobId++;
      this.latestSolidJobId = jobId;
      this.latestIsRough = rough;
      this.worker?.postMessage(
        { id: jobId, kind: "solid", key, n: map.n, mesh: meshCopy, faces: facesCopy, same, enc, packed: map.packed === 1 },
        transfers
      );
      return;
    }

    // 2. Parts reset frame: `{parts: {of, rev}}`
    if (map.parts && typeof map.parts === "object" && !Array.isArray(map.parts) && !(map.parts instanceof Uint8Array)) {
      if (this.activeKey && key !== this.activeKey) return;
      this.activeKey = key;
      this.clearParts();
      this.partsTotal = typeof map.parts.of === "number" ? map.parts.of : 0;
      this.partsDone = 0;
      if (this.partsTotal > 0) {
        this.cbs.onStatus?.(`Loading parts 0/${this.partsTotal}…`);
      }
      this.scheduleDraw();
      return;
    }

    // 3. Streaming part frame: `{part, n, mesh, at, refs, done}`
    if (typeof map.part === "string" && map.mesh instanceof Uint8Array && map.at instanceof Uint8Array && typeof map.n === "number") {
      if (this.activeKey && key !== this.activeKey) return;
      const meshCopy = new Uint8Array(map.mesh);
      const atCopy = new Uint8Array(map.at);
      const facesCopy = map.faces instanceof Uint8Array ? new Uint8Array(map.faces) : undefined;
      const transfers: Transferable[] = [meshCopy.buffer, atCopy.buffer];
      if (facesCopy) transfers.push(facesCopy.buffer);
      this.worker?.postMessage(
        {
          id: this.nextJobId++,
          kind: "part",
          key,
          partId: map.part,
          n: map.n,
          mesh: meshCopy,
          at: atCopy,
          faces: facesCopy,
          packed: map.packed === 1,
          enc,
          refs: Array.isArray(map.refs) ? map.refs : [],
          done: typeof map.done === "number" ? map.done : 0,
        },
        transfers
      );
    }
  }

  private onWorkerMessage(msg: any): void {
    if (msg.error) {
      this.cbs.onStatus?.(msg.error);
      return;
    }
    if (msg.key !== this.activeKey || !this.gl) return;

    if (msg.kind === "solid") {
      // Drop stale solid decode if a newer revision arrived while this job ran
      if (typeof msg.id === "number" && msg.id < this.latestSolidJobId) return;
      const sharper = this.rough && !!this.boardBatch;
      this.rough = this.latestIsRough;
      this.boardBatch = msg.packed
        ? this.uploadPackedBatch(msg.packed, 0, this.boardBatch)
        : this.uploadBatch(msg.positions, msg.normals, msg.colors, 0, this.boardBatch);
      if (this.hand) {
        this.corners.length = 0;
        this.keepCorners(msg);
        this.boardCornerCount = this.corners.length;
      }
      const nextCenter: [number, number, number] = [msg.center[0], msg.center[1], msg.center[2]];
      const nextRadius = msg.radius;
      // (the same model with more detail: the camera stays as it is)
      const shouldFit = !this.hasFitted || (!sharper && (!this.userMoved || this.needsRefit(nextCenter, nextRadius)));
      this.center = nextCenter;
      this.radius = nextRadius;
      if (shouldFit) {
        this.target = [nextCenter[0], nextCenter[1], nextCenter[2]];
        this.fit();
      }
      this.cbs.onStatus?.("");
      if (sharper) this.rest(); // (zoomed in on the rough picture already)
      if (this.rough || sharper) this.say(this.rough ? this.t("gpui.c.solid.sharpening", "Loading detail…") : "");
      this.scheduleDraw();
    } else if (msg.kind === "part") {
      const batch = msg.packed
        ? this.uploadPackedBatch(msg.packed, performance.now(), null)
        : this.uploadBatch(msg.positions, msg.normals, msg.colors, performance.now(), null);
      if (batch) this.partBatches.push(batch);
      if (this.hand) this.keepCorners(msg);
      this.partsDone = msg.done || this.partsDone + 1;
      if (this.partsTotal > 0 && this.partsDone < this.partsTotal) {
        this.cbs.onStatus?.(`Loading parts ${this.partsDone}/${this.partsTotal}…`, true);
      } else {
        this.cbs.onStatus?.("", true);
      }
      this.scheduleDraw();
    }
  }

  private upsertSubBatch(
    positions: Float32Array,
    normals: Float32Array | Int16Array,
    colBytes: Uint8Array,
    vertCount: number,
    reuse: GpuSubBatch | null
  ): GpuSubBatch | null {
    const gl = this.gl;
    if (!gl || vertCount === 0) {
      this.deleteSubBatch(reuse);
      return null;
    }
    const vao = reuse?.vao ?? gl.createVertexArray();
    const posBuf = reuse?.posBuf ?? gl.createBuffer();
    const nrmBuf = reuse?.nrmBuf ?? gl.createBuffer();
    const colBuf = reuse?.colBuf ?? gl.createBuffer();
    if (!vao || !posBuf || !nrmBuf || !colBuf) return null;

    const isShortNrm = normals instanceof Int16Array;
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, posBuf);
    gl.bufferData(gl.ARRAY_BUFFER, positions, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, nrmBuf);
    gl.bufferData(gl.ARRAY_BUFFER, normals, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, isShortNrm ? gl.SHORT : gl.FLOAT, isShortNrm, 0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, colBuf);
    gl.bufferData(gl.ARRAY_BUFFER, colBytes, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, 0, 0);

    gl.bindVertexArray(null);
    return { vao, posBuf, nrmBuf, colBuf, vertCount };
  }

  /** Zero-copy main-thread GPU upload from pre-split, snorm16-packed worker sub-batches, reusing VAO/VBOs on edit reload. */
  private uploadPackedBatch(
    packed: {
      opaque: { positions: Float32Array; normals: Int16Array; colors: Uint8Array; vertCount: number } | null;
      translucent: { positions: Float32Array; normals: Int16Array; colors: Uint8Array; vertCount: number } | null;
    },
    fadeStartMs: number,
    reuse: GpuBatch | null
  ): GpuBatch | null {
    if (!this.gl) return null;
    const opaque = packed.opaque
      ? this.upsertSubBatch(
          packed.opaque.positions,
          packed.opaque.normals,
          packed.opaque.colors,
          packed.opaque.vertCount,
          reuse?.opaque ?? null
        )
      : (this.deleteSubBatch(reuse?.opaque ?? null), null);
    const translucent = packed.translucent
      ? this.upsertSubBatch(
          packed.translucent.positions,
          packed.translucent.normals,
          packed.translucent.colors,
          packed.translucent.vertCount,
          reuse?.translucent ?? null
        )
      : (this.deleteSubBatch(reuse?.translucent ?? null), null);
    if (!opaque && !translucent) return null;
    return { opaque, translucent, fadeStartMs };
  }

  /** Split triangles into opaque (TT == 0) and translucent (TT > 0) sub-batches for two-pass rendering. */
  private uploadBatch(
    positions: Float32Array,
    normals: Float32Array,
    triColors: Uint32Array,
    fadeStartMs: number,
    reuse: GpuBatch | null = null
  ): GpuBatch | null {
    if (!this.gl) return null;
    const triCount = triColors.length;
    let opqTris = 0;
    let trnTris = 0;
    for (let t = 0; t < triCount; t++) {
      if ((triColors[t] >>> 24) === 0) opqTris++;
      else trnTris++;
    }

    // Zero-copy fast path when every triangle in the batch shares the same pass (typical for 3D parts & STEP models)
    if (trnTris === 0 || opqTris === 0) {
      const colBytes = new Uint8Array(triCount * 12);
      for (let t = 0; t < triCount; t++) {
        const c = triColors[t];
        const a = 255 - ((c >>> 24) & 0xff);
        const r = (c >>> 16) & 0xff;
        const g = (c >>> 8) & 0xff;
        const b = c & 0xff;
        const d = t * 12;
        colBytes[d] = r; colBytes[d + 1] = g; colBytes[d + 2] = b; colBytes[d + 3] = a;
        colBytes[d + 4] = r; colBytes[d + 5] = g; colBytes[d + 6] = b; colBytes[d + 7] = a;
        colBytes[d + 8] = r; colBytes[d + 9] = g; colBytes[d + 10] = b; colBytes[d + 11] = a;
      }
      if (trnTris === 0) {
        this.deleteSubBatch(reuse?.translucent ?? null);
        const sub = this.upsertSubBatch(positions, normals, colBytes, triCount * 3, reuse?.opaque ?? null);
        return sub ? { opaque: sub, translucent: null, fadeStartMs } : null;
      } else {
        this.deleteSubBatch(reuse?.opaque ?? null);
        const sub = this.upsertSubBatch(positions, normals, colBytes, triCount * 3, reuse?.translucent ?? null);
        return sub ? { opaque: null, translucent: sub, fadeStartMs } : null;
      }
    }

    const opqPos = new Float32Array(opqTris * 9);
    const opqNrm = new Float32Array(opqTris * 9);
    const opqCol = new Uint8Array(opqTris * 12);

    const trnPos = new Float32Array(trnTris * 9);
    const trnNrm = new Float32Array(trnTris * 9);
    const trnCol = new Uint8Array(trnTris * 12);

    let oi = 0;
    let ti = 0;
    for (let t = 0; t < triCount; t++) {
      const c = triColors[t];
      const clear = (c >>> 24) & 0xff;
      const a = 255 - clear;
      const r = (c >>> 16) & 0xff;
      const g = (c >>> 8) & 0xff;
      const b = c & 0xff;
      const src9 = t * 9;

      if (clear === 0) {
        const dst9 = oi * 9;
        for (let j = 0; j < 9; j++) {
          opqPos[dst9 + j] = positions[src9 + j];
          opqNrm[dst9 + j] = normals[src9 + j];
        }
        const d = oi * 12;
        opqCol[d] = r; opqCol[d + 1] = g; opqCol[d + 2] = b; opqCol[d + 3] = 255;
        opqCol[d + 4] = r; opqCol[d + 5] = g; opqCol[d + 6] = b; opqCol[d + 7] = 255;
        opqCol[d + 8] = r; opqCol[d + 9] = g; opqCol[d + 10] = b; opqCol[d + 11] = 255;
        oi++;
      } else {
        const dst9 = ti * 9;
        for (let j = 0; j < 9; j++) {
          trnPos[dst9 + j] = positions[src9 + j];
          trnNrm[dst9 + j] = normals[src9 + j];
        }
        const d = ti * 12;
        trnCol[d] = r; trnCol[d + 1] = g; trnCol[d + 2] = b; trnCol[d + 3] = a;
        trnCol[d + 4] = r; trnCol[d + 5] = g; trnCol[d + 6] = b; trnCol[d + 7] = a;
        trnCol[d + 8] = r; trnCol[d + 9] = g; trnCol[d + 10] = b; trnCol[d + 11] = a;
        ti++;
      }
    }

    const opaque = this.upsertSubBatch(opqPos, opqNrm, opqCol, opqTris * 3, reuse?.opaque ?? null);
    const translucent = this.upsertSubBatch(trnPos, trnNrm, trnCol, trnTris * 3, reuse?.translucent ?? null);
    if (!opaque && !translucent) return null;
    return { opaque, translucent, fadeStartMs };
  }

  private deleteSubBatch(sb: GpuSubBatch | null): void {
    const gl = this.gl;
    if (!gl || !sb) return;
    gl.deleteVertexArray(sb.vao);
    gl.deleteBuffer(sb.posBuf);
    gl.deleteBuffer(sb.nrmBuf);
    gl.deleteBuffer(sb.colBuf);
  }

  private deleteBatch(b: GpuBatch | null): void {
    if (!b) return;
    this.deleteSubBatch(b.opaque);
    this.deleteSubBatch(b.translucent);
  }

  // Both GPU passes contain pickable triangles. Keep their transferred arrays without copying.
  private keepCorners(msg: { positions?: Float32Array; packed?: {
    opaque: { positions: Float32Array } | null;
    translucent: { positions: Float32Array } | null;
  } }): void {
    if (msg.packed) {
      if (msg.packed.opaque) this.corners.push(msg.packed.opaque.positions);
      if (msg.packed.translucent) this.corners.push(msg.packed.translucent.positions);
    } else if (msg.positions) {
      this.corners.push(msg.positions);
    }
  }

  private clearParts(): void {
    for (const b of this.partBatches) this.deleteBatch(b);
    this.partBatches = [];
    this.corners.length = this.boardCornerCount;
  }

  fit(): void {
    this.setView("fit");
  }

  /** Named camera view preset matching native/gpui/src/viewers/solid.rs Camera::named. */
  setView(view: SolidViewName): void {
    const fov = (35 * Math.PI) / 180;
    const rect = this.canvas.getBoundingClientRect();
    const aspect = rect.width > 1 && rect.height > 1 ? rect.width / rect.height : 1;
    const halfFov = aspect < 1 ? Math.atan(Math.tan(fov * 0.5) * aspect) : fov * 0.5;
    this.dist = (this.radius / Math.sin(halfFov)) * 1.18;
    this.target = [this.center[0], this.center[1], this.center[2]];
    const { yaw, pitch } = solidViewAngles(view);
    this.yaw = yaw;
    this.pitch = pitch;
    this.hasFitted = true;
    this.userMoved = false;
    this.scheduleDraw();
  }

  /** Capture the current rendered canvas as a PNG blob (Snap view). */
  snapPng(): Promise<Blob | null> {
    this.draw(performance.now());
    return new Promise((resolve) => {
      this.canvas.toBlob((blob) => resolve(blob), "image/png");
    });
  }

  /** The person moved the view: drawn now, and once it rests what is in it may be asked for finer. */
  private moved(): void {
    this.userMoved = true;
    this.cbs.onUserMove?.();
    this.scheduleDraw();
    this.rest();
  }

  private rest(): void {
    clearTimeout(this.restTimer);
    this.restTimer = setTimeout(() => this.rested(), REST_MS);
  }

  /** At rest close to a STEP: the place is asked for once (again when much closer), and the finer model takes the place of this one under the same camera. */
  private rested(): void {
    if (this.pointers.size) return this.rest();
    if (!this.userMoved || this.rough || !this.boardBatch || !/\.(step|stp)$/i.test(this.activeKey.split("|").slice(2).join("|"))) return;
    const half = Math.tan(FOV / 2) * this.dist * Math.max((this.canvas.clientWidth || 1) / (this.canvas.clientHeight || 1), 1);
    if (half >= this.radius * REFINE_AT) return;
    const at: [number, number, number] = [...this.target], r = half * 1.5;
    const a = this.refined;
    if (a && r * 4 > a.r && Math.hypot(a.at[0] - at[0], a.at[1] - at[1], a.at[2] - at[2]) + r <= a.r) return;
    this.refined = { at, r };
    // (a hub that cannot refine says so, and what is on show stays)
    this.cbs.hub?.rpc("viewer.refine", { key: this.activeKey, at, r }).catch(() => {});
  }

  private scheduleDraw(): void {
    if (this.dirty) return;
    this.dirty = true;
    this.rafId = requestAnimationFrame((now) => {
      this.dirty = false;
      this.rafId = 0;
      const animating = this.draw(now);
      this.hand?.paint();
      // Only keep rAF alive while a streaming part fade-in is in flight (zero idle repaint loop!)
      if (animating) this.scheduleDraw();
    });
  }

  private drawSubBatch(sb: GpuSubBatch | null): void {
    if (!sb || !this.gl) return;
    this.gl.bindVertexArray(sb.vao);
    this.gl.drawArrays(this.gl.TRIANGLES, 0, sb.vertCount);
  }

  private draw(now: number): boolean {
    const gl = this.gl;
    if (!gl || !this.prog) return false;

    const rect = this.canvas.getBoundingClientRect();
    const w = Math.max(1, Math.round(rect.width));
    const h = Math.max(1, Math.round(rect.height));
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const pw = Math.round(w * dpr);
    const ph = Math.round(h * dpr);
    if (this.canvas.width !== pw || this.canvas.height !== ph) {
      this.canvas.width = pw;
      this.canvas.height = ph;
    }

    gl.viewport(0, 0, pw, ph);
    if (!this.boardBatch && this.partBatches.length === 0) {
      return false;
    }

    gl.depthMask(true);
    gl.clear(gl.DEPTH_BUFFER_BIT);

    // Pass 0: vertical linear-light Backdrop gradient matching native/gpui/src/viewers/raster.rs.
    // Drawn only once mesh geometry is present and via TRIANGLE_STRIP so GL_TRIANGLES draw
    // counters and pre-mesh pixel checks never mistake the backdrop for geometry.
    if (this.bgProg && this.bgVao) {
      gl.disable(gl.DEPTH_TEST);
      gl.disable(gl.BLEND);
      gl.depthMask(false);
      gl.useProgram(this.bgProg);
      const top = this.lightTheme ? BG_LIGHT_TOP : BG_DARK_TOP;
      const bot = this.lightTheme ? BG_LIGHT_BOT : BG_DARK_BOT;
      gl.uniform3f(this.uBgTop, top[0], top[1], top[2]);
      gl.uniform3f(this.uBgBot, bot[0], bot[1], bot[2]);
      gl.bindVertexArray(this.bgVao);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      gl.bindVertexArray(null);
    }

    const { eye, fwd, right, up, mvp } = this.pose(pw, ph);

    gl.useProgram(this.prog);
    gl.uniformMatrix4fv(this.uMvp, false, mvp);
    gl.uniform3f(this.uEye, eye[0], eye[1], eye[2]);
    gl.uniform3f(this.uRight, right[0], right[1], right[2]);
    gl.uniform3f(this.uUp, up[0], up[1], up[2]);
    gl.uniform3f(this.uFwd, fwd[0], fwd[1], fwd[2]);
    gl.uniform1i(this.uWireMode, this.wireMode === "only" ? 2 : this.wireMode === "overlay" ? 1 : 0);
    gl.uniform1i(this.uShadeMode, this.shadeMode === "normals" ? 2 : this.shadeMode === "clay" ? 1 : 0);

    let stillFading = false;
    const settledParts: GpuBatch[] = [];
    const fadingParts: Array<{ batch: GpuBatch; fade: number }> = [];
    for (const batch of this.partBatches) {
      const elapsed = now - batch.fadeStartMs;
      const fade = batch.fadeStartMs === 0 ? 1 : Math.min(1, Math.max(0, elapsed / 300));
      if (fade < 1) {
        stillFading = true;
        if (fade > 0) fadingParts.push({ batch, fade });
      } else {
        settledParts.push(batch);
      }
    }

    // Pass 1: Opaque geometry (depth write ON, blending OFF)
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.uniform1f(this.uFade, 1.0);
    if (this.boardBatch) this.drawSubBatch(this.boardBatch.opaque);
    for (const b of settledParts) this.drawSubBatch(b.opaque);

    // Pass 2: Translucent geometry (TT > 0, e.g. soldermask) — nearest-layer depth prepass + EQUAL alpha blend
    // matching native/gpui/src/viewers/solid_gpu.rs so top & bottom mask never double-blend through each other.
    gl.colorMask(false, false, false, false);
    gl.depthMask(true);
    gl.depthFunc(gl.LESS);
    gl.disable(gl.BLEND);
    gl.uniform1f(this.uFade, 1.0);
    if (this.boardBatch) this.drawSubBatch(this.boardBatch.translucent);
    for (const b of settledParts) this.drawSubBatch(b.translucent);

    gl.colorMask(true, true, true, true);
    gl.depthMask(false);
    gl.depthFunc(gl.LEQUAL);
    gl.enable(gl.BLEND);
    if (this.boardBatch) this.drawSubBatch(this.boardBatch.translucent);
    for (const b of settledParts) this.drawSubBatch(b.translucent);
    gl.depthFunc(gl.LESS);

    // Pass 3: Streaming parts currently fading in over 300 ms
    for (const { batch, fade } of fadingParts) {
      gl.uniform1f(this.uFade, fade);
      this.drawSubBatch(batch.opaque);
      this.drawSubBatch(batch.translucent);
    }

    gl.depthMask(true);
    gl.bindVertexArray(null);
    return stillFading;
  }

  private onPointerDown = (ev: PointerEvent): void => {
    this.canvas.setPointerCapture(ev.pointerId);
    this.pointers.set(ev.pointerId, {
      x: ev.clientX,
      y: ev.clientY,
      button: ev.button,
      shift: ev.shiftKey,
    });
    this.tapAt = this.pointers.size === 1 && ev.button === 0 ? { id: ev.pointerId, x: ev.clientX, y: ev.clientY } : null;
    if (this.hand?.down(ev, this.pointers.size)) return;
    if (this.pointers.size === 2) {
      const [a, b] = Array.from(this.pointers.values());
      this.pinchDist = Math.hypot(b.x - a.x, b.y - a.y) || 1;
      this.pinchMid = [(a.x + b.x) / 2, (a.y + b.y) / 2];
    }
  };

  private onPointerMove = (ev: PointerEvent): void => {
    const prev = this.pointers.get(ev.pointerId);
    if (!prev) return;
    const dx = ev.clientX - prev.x;
    const dy = ev.clientY - prev.y;
    prev.x = ev.clientX;
    prev.y = ev.clientY;
    if (this.hand?.move(ev)) return;
    if (this.tapAt && Math.hypot(ev.clientX - this.tapAt.x, ev.clientY - this.tapAt.y) > 6) this.tapAt = null;

    if (this.pointers.size === 2) {
      const [a, b] = Array.from(this.pointers.values());
      const dist = Math.hypot(b.x - a.x, b.y - a.y) || 1;
      if (this.pinchDist > 0) {
        this.dist = Math.max(Math.min(this.radius * 0.015, 0.5), Math.min(this.radius * 20, this.dist * (this.pinchDist / dist)));
      }
      this.pinchDist = dist;
      // on a phone two fingers also move the view: the hint says so, and one finger only turns it
      const mid: [number, number] = [(a.x + b.x) / 2, (a.y + b.y) / 2];
      if (this.hand) this.slide(mid[0] - this.pinchMid[0], mid[1] - this.pinchMid[1]);
      this.pinchMid = mid;
      this.moved();
      return;
    }

    if (prev.button === 2 || prev.button === 1 || prev.shift) {
      // Pan
      const panScale = this.dist * 0.0014;
      const cy = Math.cos(this.yaw);
      const sy = Math.sin(this.yaw);
      this.target[0] -= dx * cy * panScale;
      this.target[1] -= dx * sy * panScale;
      this.target[2] += dy * panScale;
    } else {
      // Orbit
      this.yaw += dx * 0.008;
      this.pitch = Math.max(-Math.PI * 0.49, Math.min(Math.PI * 0.49, this.pitch + dy * 0.008));
    }
    this.moved();
  };

  private pinchMid: [number, number] = [0, 0];
  /** The view moved by px. */
  private slide(dx: number, dy: number): void {
    const h = this.canvas.clientHeight || 1, { right, up } = this.pose(this.canvas.clientWidth || 1, h), k = (2 * this.dist * Math.tan(FOV / 2)) / h;
    for (const i of [0, 1, 2] as const) this.target[i] += (up[i] * dy - right[i] * dx) * k;
  }

  private onPointerUp = (ev: PointerEvent): void => {
    const own = this.hand?.up(ev);
    this.pointers.delete(ev.pointerId);
    if (!own && this.hand && ev.type === "pointerup" && this.tapAt?.id === ev.pointerId) { const r = this.canvas.getBoundingClientRect(); this.hand.tapped([ev.clientX - r.left, ev.clientY - r.top]); }
    this.tapAt = null;
    if (this.pointers.size < 2) this.pinchDist = 0;
  };

  private onWheel = (ev: WheelEvent): void => {
    ev.preventDefault();
    const factor = ev.deltaY < 0 ? 1 / 1.16 : 1.16;
    this.dist = Math.max(Math.min(this.radius * 0.015, 0.5), Math.min(this.radius * 20, this.dist * factor));
    this.moved();
  };

  private onDblClick = (): void => {
    if (this.hand && this.hand.mode !== "move") return;
    this.fit();
  };

  private onContextMenu = (ev: MouseEvent): void => {
    ev.preventDefault();
  };

  /** The full detail of `key` could not be made: whether its rough picture is on show, which then stays and says so. */
  staysRough(key: string, why: string): boolean {
    if (!this.rough || !this.shows(key)) return false;
    this.say(this.t("gpui.c.solid.rough", "{why} — rough picture shown", { why }), true);
    return true;
  }

  private t(key: string, english: string, values?: Record<string, string>): string { return this.cbs.t?.(key, english, values) ?? english; }

  /** The line lies on the view: a row above it would make the view smaller and move the part. */
  private say(note = "", warn = false): void {
    if (!this.line) {
      if (!note) return;
      this.line = document.createElement("div");
      this.line.setAttribute("data-testid", "viewer-detail");
      this.container.appendChild(this.line);
    }
    this.line.className = warn ? "bp-v-detail is-warn" : "bp-v-detail";
    this.line.textContent = note;
    this.line.hidden = !note;
  }

  destroy(): void {
    this.hand?.destroy();
    this.line?.remove();
    clearTimeout(this.restTimer);
    if (this.rafId) cancelAnimationFrame(this.rafId);
    this.resizeObs.disconnect();
    this.canvas.removeEventListener("pointerdown", this.onPointerDown);
    this.canvas.removeEventListener("pointermove", this.onPointerMove);
    this.canvas.removeEventListener("pointerup", this.onPointerUp);
    this.canvas.removeEventListener("pointercancel", this.onPointerUp);
    this.canvas.removeEventListener("wheel", this.onWheel);
    this.canvas.removeEventListener("dblclick", this.onDblClick);
    this.canvas.removeEventListener("contextmenu", this.onContextMenu);
    this.deleteBatch(this.boardBatch);
    this.clearParts();
    if (this.gl) {
      if (this.bgVao) this.gl.deleteVertexArray(this.bgVao);
      if (this.bgProg) this.gl.deleteProgram(this.bgProg);
      if (this.prog) this.gl.deleteProgram(this.prog);
      this.gl.getExtension("WEBGL_lose_context")?.loseContext();
      this.gl = null;
    }
    this.worker?.terminate();
    this.canvas.width = 0;
    this.canvas.height = 0;
    this.canvas.remove();
  }
}
