package dev.backplane.mobile

import android.annotation.SuppressLint
import android.content.Context
import android.opengl.GLES30.*
import android.opengl.GLSurfaceView
import android.opengl.Matrix
import android.view.Choreographer
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10
import kotlin.math.abs
import kotlin.math.acos
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt
import kotlin.math.sin
import kotlin.math.tan

// The board viewer: a plot on the GPU (OpenGL ES 3). A plot is uploaded
// once; panning, zooming and orbiting only move a transform, so every
// frame costs the same however big the board. Each layer is drawn as
// coverage (max blending: overlapping copper never darkens), then laid
// over the frame in its colour and opacity; capsules have an analytic edge
// measured in pixels, fills go through the stencil (nonzero). In 3D the
// model is drawn with depth and the board's layers lie on its faces, hidden
// behind parts. Frames are drawn on demand: while a finger moves, a fade
// runs or a fling coasts, and never otherwise.

private const val VIEW = """
uniform vec2 size;
uniform vec2 camCenter;
uniform float scale;
uniform int three;
uniform mat4 mvp;
uniform float z;
uniform float focal;
"""

private const val CAP_V = """#version 300 es
layout(location = 0) in vec4 ab;
layout(location = 1) in float rr;
$VIEW
flat out vec2 A;
flat out vec2 D;
flat out float L;
flat out float R;
void main() {
  vec2 a; vec2 b; float r; vec4 ca = vec4(0.0, 0.0, 0.0, 1.0); vec4 cb = ca;
  if (three == 1) {
    ca = mvp * vec4(ab.xy, z, 1.0);
    cb = mvp * vec4(ab.zw, z, 1.0);
    ca.w = max(ca.w, 1e-3); cb.w = max(cb.w, 1e-3);
    a = vec2(ca.x / ca.w * 0.5 + 0.5, 0.5 - ca.y / ca.w * 0.5) * size;
    b = vec2(cb.x / cb.w * 0.5 + 0.5, 0.5 - cb.y / cb.w * 0.5) * size;
    r = max(rr * focal / min(ca.w, cb.w), 0.5);
  } else {
    // Camera-center-relative subtraction before scaling eliminates float32 jitter at extreme deep zoom.
    vec2 halfSize = size * 0.5;
    a = (ab.xy - camCenter) * scale + halfSize;
    b = (ab.zw - camCenter) * scale + halfSize;
    // never thinner than a pixel (a zero-width KiCad line is a hairline)
    r = max(rr * scale, 0.5);
  }
  vec2 d = b - a;
  float l = length(d);
  vec2 dir = l > 0.001 ? d / l : vec2(1.0, 0.0);
  vec2 n = vec2(-dir.y, dir.x);
  float pad = r + 1.0;
  bool bend = (gl_VertexID & 1) == 1;
  vec2 q = (bend ? b + dir * pad : a - dir * pad) + n * (((gl_VertexID & 2) == 2 ? 1.0 : -1.0) * pad);
  A = a; D = dir; L = l; R = r;
  vec2 c = q / size * 2.0 - 1.0;
  if (three == 1) {
    vec4 e = bend ? cb : ca;
    gl_Position = vec4(c.x * e.w, -c.y * e.w, e.z, e.w);
  } else {
    gl_Position = vec4(c.x, -c.y, 0.0, 1.0);
  }
}"""

// the edge is measured at the pixel itself; normalized direction avoids dot(ba, ba) overflow on long deep-zoom traces
private const val CAP_F = """#version 300 es
precision highp float;
flat in vec2 A;
flat in vec2 D;
flat in float L;
flat in float R;
uniform vec2 size;
uniform float fade;
out vec4 o;
void main() {
  vec2 p = vec2(gl_FragCoord.x, size.y - gl_FragCoord.y);
  vec2 pa = p - A;
  float h = clamp(dot(pa, D), 0.0, L);
  float d = length(pa - D * h);
  o = vec4(clamp(R + 0.5 - d, 0.0, 1.0) * fade);
}"""

private const val FILL_V = """#version 300 es
layout(location = 0) in vec2 pt;
$VIEW
void main() {
  if (three == 1) {
    gl_Position = mvp * vec4(pt, z, 1.0);
  } else {
    vec2 c = ((pt - camCenter) * scale + size * 0.5) / size * 2.0 - 1.0;
    gl_Position = vec4(c.x, -c.y, 0.0, 1.0);
  }
}"""

private const val FILL_F = """#version 300 es
precision mediump float;
uniform float fade;
out vec4 o;
void main() { o = vec4(fade); }"""

// Same linear-colour studio estimates as the web; not measured materials.
private const val MESH_V = """#version 300 es
precision highp float;
layout(location = 0) in vec3 pos;
layout(location = 1) in vec3 nrm;
layout(location = 2) in vec3 col;
uniform mat4 mvp;
out vec3 vc; out vec3 vn; out vec3 vp; out vec3 vm;
vec3 estimate(vec3 c) {
  float hi=max(c.r,max(c.g,c.b)), lo=min(c.r,min(c.g,c.b));
  if(hi<0.12 && hi-lo<max(0.015,hi*0.45)) return vec3(0.52,0.0,0.18);
  if(lo>0.85) return vec3(0.72,0.0,0.06);
  if(c.r>0.18 && c.g>c.r*0.50 && c.g<c.r*1.02 && c.b<c.g*0.50) return vec3(0.16,0.96,0.0);
  if(c.r>0.22 && c.g>c.r*0.22 && c.g<=c.r*0.50 && c.b<c.g*0.50) return vec3(0.20,0.94,0.0);
  if(hi-lo<hi*0.16 && lo>0.18 && hi<0.9) return vec3(0.22,0.90,0.0);
  if(c.r>c.b*1.25 && c.g>c.b*1.12 && c.r>0.06) return vec3(0.76,0.0,0.0);
  if(hi-lo>max(0.015,hi*0.28)) return vec3(0.26,0.0,1.0);
  return vec3(0.55,0.0,0.0);
}
void main() { gl_Position=mvp*vec4(pos,1.0); vc=col; vn=nrm*vec3(1.0,-1.0,1.0); vp=pos*vec3(1.0,-1.0,1.0); vm=estimate(col); }"""

private const val MESH_F = """#version 300 es

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
in vec3 vc; in vec3 vn; in vec3 vp; in vec3 vm;
out vec4 o;
uniform vec3 eye; uniform vec3 right; uniform vec3 up; uniform vec3 forward;
uniform float exposure; uniform float orthographic; uniform vec3 thermal; uniform float alpha; uniform float xray;
const float PI = 3.14159265;
vec3 fresnel(vec3 f0, float h) { return f0 + (1.0 - f0) * pow(1.0 - h, 5.0); }
vec3 light(vec3 N, vec3 V, vec3 L, vec3 base, vec3 f0, float rough, float metal) {
  vec3 H = normalize(V + L);
  float nl = max(dot(N,L), 0.0), nv = max(dot(N,V), 0.001), nh = max(dot(N,H), 0.0);
  float a = rough * rough, a2 = a * a, d = nh * nh * (a2 - 1.0) + 1.0;
  float D = a2 / max(PI * d * d, 0.0001), k = (rough + 1.0) * (rough + 1.0) / 8.0;
  float G = (nl / (nl * (1.0-k) + k)) * (nv / (nv * (1.0-k) + k));
  vec3 F = fresnel(f0, max(dot(V,H), 0.0));
  return (base * (1.0-metal) * (1.0-F) / PI + F * D * G / max(4.0*nl*nv, 0.001)) * nl;
}
// An analytic studio environment: broad neutral panels, darker between them, plus a subtle lower bounce diffuser.
// Rough surfaces widen the panels; metals reflect them instead of turning gray.
vec3 studio(vec3 R, float rough, float metal) {
  vec3 q = vec3(dot(R,right), dot(R,up), dot(R,-forward));
  float power = mix(180.0, 4.0, rough * rough);
  float strip = smoothstep(0.08, 0.36 + rough * 0.25, q.y) * smoothstep(0.92, 0.58 - rough * 0.18, q.y) * smoothstep(-0.75, -0.15, q.x) * smoothstep(0.85, 0.25, q.x);
  float key = pow(max(dot(q, normalize(vec3(-0.42,0.68,0.60))),0.0),power);
  float fill = pow(max(dot(q, normalize(vec3(0.82,0.28,0.50))),0.0),power*0.55);
  float lower = pow(max(dot(q, normalize(vec3(0.0,-0.78,0.62))),0.0),mix(18.0,2.5,rough))*0.42;
  float face = pow(max(q.z, 0.0), mix(12.0, 2.0, rough)) * 0.52;
  float baffle=0.08+0.14*smoothstep(-0.55,0.10,q.y)+0.52*strip+0.45*smoothstep(0.65,0.92,q.y);
  return vec3(baffle*mix(0.22,1.0,metal)) + vec3(1.75,1.68,1.56)*key + vec3(0.72,0.82,0.96)*fill + vec3(0.55,0.58,0.62)*lower + vec3(0.86,0.83,0.78)*face*mix(0.16,1.0,metal);
}
vec3 srgb(vec3 x) {
  return mix(12.92*x, 1.055*pow(max(x,vec3(0.0)),vec3(1.0/2.4))-0.055, step(vec3(0.0031308),x));
}
void main() {
  vec3 V = orthographic > 0.5 ? normalize(-forward) : normalize(eye-vp), N = normalize(vn);
  // The wire has double-sided CAD faces. Light whichever side is visible;
  // this does not change winding, handedness, geometry or silk orientation.
  if(dot(N,V)<0.0) N=-N;
  float rough=vm.x, metal=vm.y, nv=max(dot(N,V),0.0);
  vec3 base=max(vc,vec3(0.0)), f0=mix(vec3(0.04),base,metal);
  vec3 key=normalize(-right*0.55+up*0.75-forward*0.65);
  vec3 fill=normalize(right*0.85+up*0.25-forward*0.35);
  vec3 rim=normalize(-right*0.35-up*0.45+forward*0.82);
  vec3 rgb=base*(1.0-metal)*(mix(0.30,0.72,step(0.70,rough))+0.12*max(dot(N,up),0.0)+0.06*max(dot(N,-up),0.0));
  rgb+=light(N,V,key,base,f0,rough,metal)*1.55;
  rgb+=light(N,V,fill,base,f0,rough,metal)*0.85;
  rgb+=light(N,V,rim,base,f0,rough,metal)*0.38;
  rgb+=studio(reflect(-V,N),rough,metal)*fresnel(f0,nv)*(1.0-rough*0.35);
  rgb+=studio(reflect(-V,N),0.12,0.0)*fresnel(vec3(0.048),nv)*vm.z*0.95;
  // A display-only thermal overlay. No claim of per-part temperature/flow.
  float heat=clamp((thermal.y-25.0)/235.0,0.0,1.0);
  vec3 tint=mix(vec3(0.12,0.32,0.85),vec3(1.0,0.15,0.02),heat);
  rgb=mix(rgb,mix(rgb,tint,0.44)+vec3(0.1)*thermal.z*metal,thermal.x);
  rgb*=exp2(exposure);
  // Soft highlight shoulder; retain diffuse whites and dark material detail.
  rgb=rgb/(vec3(1.0)+max(rgb-vec3(0.8),vec3(0.0))*0.28);
  float outA = alpha;
  if (xray > 0.5) {
    float rim = pow(1.0 - nv, 2.2);
    outA = alpha * clamp(0.24 + 0.54 * rim, 0.24, 0.82);
  }
  o=vec4(clamp(srgb(rgb),0.0,1.0),outA);
}"""

private const val EDGE_V = """#version 300 es
precision highp float;
layout(location = 0) in vec3 pa;
layout(location = 1) in vec3 pb;
uniform mat4 mvp;
uniform vec2 size;
uniform float halfWidth;
void main() {
  vec4 ca = mvp * vec4(pa, 1.0);
  vec4 cb = mvp * vec4(pb, 1.0);
  if (ca.w <= 1e-3 && cb.w <= 1e-3) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  if (ca.w < 1e-3) {
    float t = (1e-3 - ca.w) / (cb.w - ca.w);
    ca = mix(ca, cb, t);
  } else if (cb.w < 1e-3) {
    float t = (1e-3 - cb.w) / (ca.w - cb.w);
    cb = mix(cb, ca, t);
  }
  vec2 na = ca.xy / ca.w;
  vec2 nb = cb.xy / cb.w;
  vec2 sa = (na * 0.5 + 0.5) * size;
  vec2 sb = (nb * 0.5 + 0.5) * size;
  vec2 d = sb - sa;
  float l = length(d);
  vec2 dir = l > 0.001 ? d / l : vec2(1.0, 0.0);
  vec2 n = vec2(-dir.y, dir.x);
  bool end = (gl_VertexID & 1) == 1;
  float side = (gl_VertexID & 2) == 2 ? 1.0 : -1.0;
  vec4 base = end ? cb : ca;
  vec2 off = (n * side * halfWidth) / max(size, vec2(1.0)) * 2.0;
  gl_Position = vec4(base.xy + off * base.w, base.z, base.w);
}"""

private const val EDGE_F = """#version 300 es
precision mediump float;
uniform vec4 color;
out vec4 o;
void main() { o = color; }"""

private const val QUAD_V = """#version 300 es
void main() {
  vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}"""

private const val QUAD_F = """#version 300 es
precision mediump float;
uniform sampler2D cov;
uniform vec4 color;
out vec4 o;
void main() {
  float a = texelFetch(cov, ivec2(gl_FragCoord.xy), 0).r * color.a;
  o = vec4(color.rgb * a, a);
}"""

// the 3D viewers' background (docs/VIEWER-BACKGROUND.md): top to bottom, the two sRGB ends mixed in linear light
private const val GRAD_F = """#version 300 es
precision highp float;
uniform vec3 top; uniform vec3 bottom; uniform float height;
out vec4 o;
vec3 lin(vec3 c) { return mix(c/12.92, pow((c+0.055)/1.055, vec3(2.4)), step(vec3(0.04045), c)); }
vec3 srgb(vec3 x) { return mix(12.92*x, 1.055*pow(max(x,vec3(0.0)),vec3(1.0/2.4))-0.055, step(vec3(0.0031308),x)); }
void main() {
  float t = clamp(1.0 - gl_FragCoord.y / max(height, 1.0), 0.0, 1.0);
  o = vec4(clamp(srgb(mix(lin(top), lin(bottom), t)), 0.0, 1.0), 1.0);
}"""

private const val COPY_F = """#version 300 es
precision mediump float;
uniform sampler2D scene;
out vec4 o;
void main() { o = texelFetch(scene, ivec2(gl_FragCoord.xy), 0); }"""

private class Layer(val layer: Int, val color: FloatArray, val caps: IntRange, val freshCaps: IntRange, val tris: IntRange, val freshTris: IntRange)

private class Program(v: String, f: String) {
    val id: Int = glCreateProgram()
    private val at = HashMap<String, Int>()
    init {
        for ((kind, src) in listOf(GL_VERTEX_SHADER to v, GL_FRAGMENT_SHADER to f)) {
            val s = glCreateShader(kind)
            glShaderSource(s, src)
            glCompileShader(s)
            val ok = IntArray(1)
            glGetShaderiv(s, GL_COMPILE_STATUS, ok, 0)
            if (ok[0] == 0) throw IllegalStateException("plot shader: " + glGetShaderInfoLog(s))
            glAttachShader(id, s)
        }
        glLinkProgram(id)
        val linked = IntArray(1); glGetProgramiv(id, GL_LINK_STATUS, linked, 0)
        check(linked[0] != 0) { "plot program: " + glGetProgramInfoLog(id) }
    }
    fun at(name: String) = at.getOrPut(name) { glGetUniformLocation(id, name) }
}

private fun norm(v: FloatArray) {
    val l = max(hypot(hypot(v[0], v[1]), v[2]), 1e-12f)
    for (i in 0..2) v[i] /= l
}

private fun cross(a: FloatArray, b: FloatArray) =
    floatArrayOf(a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])

// v turned by an angle about a unit axis (Rodrigues)
private fun turned(v: FloatArray, k: FloatArray, a: Float): FloatArray {
    val c = cos(a); val s = sin(a); val kv = cross(k, v); val d = (k[0] * v[0] + k[1] * v[1] + k[2] * v[2]) * (1 - c)
    return FloatArray(3) { v[it] * c + kv[it] * s + k[it] * d }
}

enum class ViewPreset {
    ISO, TOP, BOTTOM, FRONT, BACK, RIGHT, LEFT;

    fun opposite(): ViewPreset = when (this) {
        TOP -> BOTTOM
        BOTTOM -> TOP
        FRONT -> BACK
        BACK -> FRONT
        RIGHT -> LEFT
        LEFT -> RIGHT
        ISO -> ISO
    }

    fun isAxisPair(): Boolean = this != ISO
}

enum class ShadingMode { SHADED, EDGES, XRAY, WIRE }

// Pure column-major OpenGL 4x4 matrix math (identical to android.opengl.Matrix, JVM unit-testable).
private fun matMul4(a: FloatArray, b: FloatArray): FloatArray {
    val out = FloatArray(16)
    for (col in 0..3) {
        for (row in 0..3) {
            out[col * 4 + row] =
                a[0 * 4 + row] * b[col * 4 + 0] +
                a[1 * 4 + row] * b[col * 4 + 1] +
                a[2 * 4 + row] * b[col * 4 + 2] +
                a[3 * 4 + row] * b[col * 4 + 3]
        }
    }
    return out
}

private fun matPerspective(fovDeg: Float, aspect: Float, near: Float, far: Float): FloatArray {
    val f = 1f / tan(fovDeg * Math.PI.toFloat() / 360f)
    val nf = 1f / (near - far)
    val m = FloatArray(16)
    m[0] = f / max(aspect, 1e-4f)
    m[5] = f
    m[10] = (far + near) * nf
    m[11] = -1f
    m[14] = 2f * far * near * nf
    return m
}

private fun matOrtho(left: Float, right: Float, bottom: Float, top: Float, near: Float, far: Float): FloatArray {
    val m = FloatArray(16)
    val rw = 1f / max(right - left, 1e-6f)
    val rh = 1f / max(top - bottom, 1e-6f)
    val rd = 1f / max(far - near, 1e-6f)
    m[0] = 2f * rw
    m[5] = 2f * rh
    m[10] = -2f * rd
    m[12] = -(right + left) * rw
    m[13] = -(top + bottom) * rh
    m[14] = -(far + near) * rd
    m[15] = 1f
    return m
}

private fun matLookAt(e: FloatArray, t: FloatArray, up: FloatArray): FloatArray {
    val f = floatArrayOf(t[0] - e[0], t[1] - e[1], t[2] - e[2]); norm(f)
    val s = cross(f, up); norm(s)
    val u = cross(s, f)
    val m = FloatArray(16)
    m[0] = s[0]; m[4] = s[1]; m[8] = s[2]
    m[1] = u[0]; m[5] = u[1]; m[9] = u[2]
    m[2] = -f[0]; m[6] = -f[1]; m[10] = -f[2]
    m[12] = -(s[0] * e[0] + s[1] * e[1] + s[2] * e[2])
    m[13] = -(u[0] * e[0] + u[1] * e[1] + u[2] * e[2])
    m[14] = (f[0] * e[0] + f[1] * e[1] + f[2] * e[2])
    m[15] = 1f
    return m
}

// Orthonormal basis [r, u, -f] <-> unit quaternion (x, y, z, w) for shortest-arc SLERP.
private fun basisToQuat(r: FloatArray, u: FloatArray, f: FloatArray): FloatArray {
    val m00 = r[0]; val m01 = u[0]; val m02 = -f[0]
    val m10 = r[1]; val m11 = u[1]; val m12 = -f[1]
    val m20 = r[2]; val m21 = u[2]; val m22 = -f[2]
    val tr = m00 + m11 + m22
    val q = FloatArray(4)
    if (tr > 0f) {
        val s = sqrt(tr + 1f) * 2f
        q[3] = 0.25f * s; q[0] = (m21 - m12) / s; q[1] = (m02 - m20) / s; q[2] = (m10 - m01) / s
    } else if (m00 > m11 && m00 > m22) {
        val s = sqrt(max(1f + m00 - m11 - m22, 1e-12f)) * 2f
        q[3] = (m21 - m12) / s; q[0] = 0.25f * s; q[1] = (m01 + m10) / s; q[2] = (m02 + m20) / s
    } else if (m11 > m22) {
        val s = sqrt(max(1f + m11 - m00 - m22, 1e-12f)) * 2f
        q[3] = (m02 - m20) / s; q[0] = (m01 + m10) / s; q[1] = 0.25f * s; q[2] = (m12 + m21) / s
    } else {
        val s = sqrt(max(1f + m22 - m00 - m11, 1e-12f)) * 2f
        q[3] = (m10 - m01) / s; q[0] = (m02 + m20) / s; q[1] = (m12 + m21) / s; q[2] = 0.25f * s
    }
    val l = max(sqrt(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]), 1e-12f)
    for (i in 0..3) q[i] /= l
    return q
}

private fun quatToBasis(q: FloatArray): Triple<FloatArray, FloatArray, FloatArray> {
    val x = q[0]; val y = q[1]; val z = q[2]; val w = q[3]
    val r = floatArrayOf(1f - 2f * (y * y + z * z), 2f * (x * y + z * w), 2f * (x * z - y * w))
    val u = floatArrayOf(2f * (x * y - z * w), 1f - 2f * (x * x + z * z), 2f * (y * z + x * w))
    val f = floatArrayOf(-(2f * (x * z + y * w)), -(2f * (y * z - x * w)), -(1f - 2f * (x * x + y * y)))
    return Triple(r, u, f)
}

private fun slerpQuat(a: FloatArray, b: FloatArray, t: Float): FloatArray {
    var dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
    val b2 = if (dot < 0f) { dot = -dot; floatArrayOf(-b[0], -b[1], -b[2], -b[3]) } else b
    val out = FloatArray(4)
    if (dot > 0.9995f) {
        for (i in 0..3) out[i] = a[i] + (b2[i] - a[i]) * t
    } else {
        val theta0 = acos(dot.coerceIn(-1f, 1f))
        val sin0 = sin(theta0)
        val s0 = sin((1f - t) * theta0) / sin0
        val s1 = sin(t * theta0) / sin0
        for (i in 0..3) out[i] = a[i] * s0 + b2[i] * s1
    }
    val l = max(sqrt(out[0] * out[0] + out[1] * out[1] + out[2] * out[2] + out[3] * out[3]), 1e-12f)
    for (i in 0..3) out[i] /= l
    return out
}

// a 3D camera turning freely about a pivot (a board's rectangle's centre), like
// SolidWorks, in a right-handed world where the board's y is flipped
// (KiCad's y points down the screen), micrometres. r, u, f: the view's
// right, up and forward; sx, sy: the pan in the view plane; dist: from the
// eye to the pivot's depth. Gestures copy it, change the copy and swap it in.
class Orbit(
    val pivot: FloatArray = floatArrayOf(0f, 0f, 0f),
    var r: FloatArray = floatArrayOf(1f, 0f, 0f),
    var u: FloatArray = floatArrayOf(0f, 0f, 1f),
    var f: FloatArray = floatArrayOf(0f, 1f, 0f),
    var sx: Float = 0f,
    var sy: Float = 0f,
    var dist: Float = 100_000f,
    var fov: Float = 35f,
    var home: Float = 0f,
    var orthographic: Boolean = false,
) {
    fun copy() = Orbit(pivot.copyOf(), r.copyOf(), u.copyOf(), f.copyOf(), sx, sy, dist, fov, home, orthographic)
    fun target() = FloatArray(3) { pivot[it] + r[it] * sx + u[it] * sy }
    fun eye(): FloatArray { val t = target(); return FloatArray(3) { t[it] - f[it] * dist } }

    // world units per pixel at the pivot's depth (identical for perspective and orthographic)
    fun unit(h: Int) = dist * 2f * tan(fov * Math.PI.toFloat() / 360f) / max(h, 1)

    // looking at the pivot from yaw and pitch (radians), world z up; pole-safe at ±pi/2
    fun aim(yaw: Float, pitch: Float): Orbit {
        f = floatArrayOf(-sin(yaw) * cos(pitch), cos(yaw) * cos(pitch), -sin(pitch))
        u = if (abs(f[2]) > 0.999f) {
            val s = if (f[2] < 0f) 1f else -1f
            floatArrayOf(-sin(yaw) * s, cos(yaw) * s, 0f)
        } else {
            floatArrayOf(0f, 0f, 1f)
        }
        return square()
    }

    // Explicit pole-safe orthonormal CAD presets; resets pan to pivot, optionally resets dist to home
    fun preset(p: ViewPreset, resetDist: Boolean = false): Orbit {
        when (p) {
            ViewPreset.ISO -> aim(0.5f, 0.75f)
            ViewPreset.TOP -> { f = floatArrayOf(0f, 0f, -1f); u = floatArrayOf(0f, 1f, 0f); r = floatArrayOf(1f, 0f, 0f) }
            ViewPreset.BOTTOM -> { f = floatArrayOf(0f, 0f, 1f); u = floatArrayOf(0f, 1f, 0f); r = floatArrayOf(-1f, 0f, 0f) }
            ViewPreset.FRONT -> { f = floatArrayOf(0f, 1f, 0f); u = floatArrayOf(0f, 0f, 1f); r = floatArrayOf(1f, 0f, 0f) }
            ViewPreset.BACK -> { f = floatArrayOf(0f, -1f, 0f); u = floatArrayOf(0f, 0f, 1f); r = floatArrayOf(-1f, 0f, 0f) }
            ViewPreset.RIGHT -> { f = floatArrayOf(-1f, 0f, 0f); u = floatArrayOf(0f, 0f, 1f); r = floatArrayOf(0f, 1f, 0f) }
            ViewPreset.LEFT -> { f = floatArrayOf(1f, 0f, 0f); u = floatArrayOf(0f, 0f, 1f); r = floatArrayOf(0f, -1f, 0f) }
        }
        sx = 0f
        sy = 0f
        if (resetDist && home > 0f) dist = home
        return square()
    }

    // orthonormal again (no drift): f, then r = f x u, u = r x f
    private fun square(): Orbit {
        norm(f)
        r = cross(f, u); norm(r)
        u = cross(r, f); norm(u)
        return this
    }

    // the view turned by a about a unit axis (the model turns by -a)
    private fun turn(k: FloatArray, a: Float): Orbit {
        r = turned(r, k, a); u = turned(u, k, a); f = turned(f, k, a)
        return square()
    }

    // a finger moved (mx, my) on screen, radians per unit: the model under it follows
    fun spin(mx: Float, my: Float, k: Float): Orbit {
        val l = hypot(mx, my)
        if (l < 1e-6f) return this
        return turn(FloatArray(3) { (u[it] * mx + r[it] * my) / l }, -l * k)
    }

    // the model turned clockwise on screen by a
    fun roll(a: Float) = turn(f.copyOf(), -a)

    // the point under the fingers at the pivot's depth moves with them (s: world per pixel)
    fun pan(mx: Float, my: Float, s: Float): Orbit { sx -= mx * s; sy += my * s; return this }

    // dist over k, keeping the point at (x, y) world units from the view's
    // centre where it is; within 1/60 and 20 times the fitted distance (home),
    // so any model's size zooms alike
    fun zoom(k: Float, x: Float, y: Float): Orbit {
        val lo = if (home > 0f) home / 60f else 2_000f
        val hi = if (home > 0f) home * 20f else 5_000_000f
        val d = min(max(dist / k, lo), hi)
        val q = d / dist
        sx += x * (1 - q); sy += y * (1 - q); dist = d
        return this
    }

    // board micrometres to clip space
    fun mvp(aspect: Float): FloatArray {
        val p = if (orthographic) {
            val halfH = dist * tan(fov * Math.PI.toFloat() / 360f)
            val halfW = halfH * max(aspect, 1e-4f)
            val span = max(max(home, dist) * 4f, 100_000f)
            matOrtho(-halfW, halfW, -halfH, halfH, dist - span, dist + span)
        } else {
            matPerspective(fov, aspect, max(dist * 0.01f, 1f), dist * 20f + 1_000_000f)
        }
        val v = matLookAt(eye(), target(), u)
        val pv = matMul4(p, v)
        val m = FloatArray(16).apply { this[0] = 1f; this[5] = -1f; this[10] = 1f; this[15] = 1f }
        return matMul4(pv, m)
    }

    companion object {
        fun slerp(from: Orbit, to: Orbit, rawT: Float): Orbit {
            val t = rawT.coerceIn(0f, 1f)
            val e = 1f - (1f - t) * (1f - t) * (1f - t) // cubic ease-out
            val q0 = basisToQuat(from.r, from.u, from.f)
            val q1 = basisToQuat(to.r, to.u, to.f)
            val (r, u, f) = quatToBasis(slerpQuat(q0, q1, e))
            val piv = FloatArray(3) { from.pivot[it] + (to.pivot[it] - from.pivot[it]) * e }
            val d0 = max(from.dist, 1f)
            val d1 = max(to.dist, 1f)
            val d = exp(ln(d0) + (ln(d1) - ln(d0)) * e)
            return Orbit(
                pivot = piv,
                r = r,
                u = u,
                f = f,
                sx = from.sx + (to.sx - from.sx) * e,
                sy = from.sy + (to.sy - from.sy) * e,
                dist = d,
                fov = from.fov + (to.fov - from.fov) * e,
                home = if (to.home > 0f) to.home else from.home,
                orthographic = to.orthographic,
            ).square()
        }
    }
}

/** Smooth SLERP camera transition over [durationMs] ms. Pure so unit tests verify convergence. */
class OrbitAnim(val from: Orbit, val to: Orbit, val startNs: Long, val durationNs: Long = 260_000_000L) {
    fun sample(nowNs: Long): Pair<Orbit, Boolean> {
        val raw = if (durationNs <= 0L) 1f else ((nowNs - startNs).toFloat() / durationNs.toFloat()).coerceIn(0f, 1f)
        return Orbit.slerp(from, to, raw) to (raw >= 1f)
    }
}

/** Pure multi-touch 3D camera gesture state machine:
 *  - 1-finger drag: orbit with velocity tracking for smooth damped inertia.
 *  - 2-finger drag + pinch: simultaneous pan + zoom-to-pinch-center (no 2-finger twist).
 *  - 2->1 lift-off: re-anchors remaining finger immediately (zero centroid jump) and
 *    transitions back to 1-finger orbit once the remaining finger moves deliberately past slop.
 *  - Double-tap: triggers Fit/Reset; single-tap triggers PCB 3D pick. */
class TouchCameraController(
    private val density: Float,
    private val orbitSensitivity: Float = 0.008f,
) {
    data class Pointer(val id: Int, val x: Float, val y: Float)
    enum class Action { DOWN, POINTER_DOWN, MOVE, POINTER_UP, UP, CANCEL }
    enum class Mode { IDLE, ORBIT_1F, TWO_FINGER, REANCHOR_2TO1 }

    data class Output(
        val orbitChanged: Boolean = false,
        val startInertiaX: Float = 0f,
        val startInertiaY: Float = 0f,
        val cancelInertiaAndAnim: Boolean = false,
        val doubleTap: Boolean = false,
        val singleTap: Pair<Float, Float>? = null,
    )

    var mode: Mode = Mode.IDLE
        private set
    private var activeId = -1
    private var lastX = 0f
    private var lastY = 0f
    private var downX = 0f
    private var downY = 0f
    private var downNs = 0L
    private var movedBeyondTap = false
    private var lastMoveNs = 0L
    private var velX = 0f
    private var velY = 0f

    // 2-finger state
    private var p0Id = -1
    private var p1Id = -1
    private var lastMidX = 0f
    private var lastMidY = 0f
    private var lastSpan = 0f

    // 2->1 re-anchor state
    private var reanchorX = 0f
    private var reanchorY = 0f

    // Double-tap tracking
    private var lastTapUpNs = 0L
    private var lastTapX = 0f
    private var lastTapY = 0f

    private val tapSlopPx get() = 16f * density
    private val doubleTapSlopPx get() = 36f * density
    private val reanchorSlopPx get() = 6f * density

    fun reset() {
        mode = Mode.IDLE
        activeId = -1
        p0Id = -1
        p1Id = -1
        velX = 0f
        velY = 0f
    }

    fun onEvent(
        action: Action,
        pointers: List<Pointer>,
        actionPointerId: Int,
        nowNs: Long,
        orbit: Orbit,
        viewWidth: Int,
        viewHeight: Int,
    ): Output {
        when (action) {
            Action.DOWN -> {
                val p = pointers.firstOrNull() ?: return Output()
                mode = Mode.ORBIT_1F
                activeId = p.id
                lastX = p.x; lastY = p.y
                downX = p.x; downY = p.y
                downNs = nowNs
                lastMoveNs = nowNs
                movedBeyondTap = false
                velX = 0f; velY = 0f
                return Output(cancelInertiaAndAnim = true)
            }
            Action.POINTER_DOWN -> {
                if (pointers.size >= 2) {
                    val a = pointers[0]; val b = pointers[1]
                    mode = Mode.TWO_FINGER
                    p0Id = a.id; p1Id = b.id
                    lastMidX = (a.x + b.x) * 0.5f
                    lastMidY = (a.y + b.y) * 0.5f
                    lastSpan = hypot(b.x - a.x, b.y - a.y)
                    movedBeyondTap = true
                    velX = 0f; velY = 0f
                    return Output(cancelInertiaAndAnim = true)
                }
                return Output()
            }
            Action.MOVE -> {
                when (mode) {
                    Mode.ORBIT_1F -> {
                        val p = pointers.firstOrNull { it.id == activeId } ?: pointers.firstOrNull() ?: return Output()
                        if (p.id != activeId) {
                            activeId = p.id; lastX = p.x; lastY = p.y; velX = 0f; velY = 0f
                            return Output()
                        }
                        val dx = p.x - lastX
                        val dy = p.y - lastY
                        lastX = p.x; lastY = p.y
                        if (hypot(p.x - downX, p.y - downY) > tapSlopPx) movedBeyondTap = true
                        if (hypot(dx, dy) < 1e-4f) return Output()
                        orbit.spin(dx / density, dy / density, orbitSensitivity)
                        val dtSec = ((nowNs - lastMoveNs) / 1e9f).coerceIn(0.004f, 0.08f)
                        lastMoveNs = nowNs
                        val ivx = dx / dtSec
                        val ivy = dy / dtSec
                        velX = velX * 0.45f + ivx * 0.55f
                        velY = velY * 0.45f + ivy * 0.55f
                        return Output(orbitChanged = true)
                    }
                    Mode.TWO_FINGER -> {
                        val a = pointers.firstOrNull { it.id == p0Id }
                        val b = pointers.firstOrNull { it.id == p1Id }
                        if (a == null || b == null) {
                            if (pointers.size >= 2) {
                                val n0 = pointers[0]; val n1 = pointers[1]
                                p0Id = n0.id; p1Id = n1.id
                                lastMidX = (n0.x + n1.x) * 0.5f; lastMidY = (n0.y + n1.y) * 0.5f
                                lastSpan = hypot(n1.x - n0.x, n1.y - n0.y)
                            }
                            return Output()
                        }
                        val midX = (a.x + b.x) * 0.5f
                        val midY = (a.y + b.y) * 0.5f
                        val span = hypot(b.x - a.x, b.y - a.y)
                        val mdx = midX - lastMidX
                        val mdy = midY - lastMidY
                        var changed = false
                        // Simultaneous pan
                        if (hypot(mdx, mdy) > 1e-4f) {
                            orbit.pan(mdx, mdy, orbit.unit(viewHeight))
                            changed = true
                        }
                        // Simultaneous zoom-to-pinch-center
                        if (lastSpan > 12f * density && span > 12f * density) {
                            val ratio = (span / lastSpan).coerceIn(0.5f, 2.0f)
                            if (abs(ratio - 1f) > 1e-4f) {
                                val s = orbit.unit(viewHeight)
                                orbit.zoom(ratio, (midX - viewWidth * 0.5f) * s, (viewHeight * 0.5f - midY) * s)
                                changed = true
                            }
                        }
                        lastMidX = midX; lastMidY = midY; lastSpan = span
                        velX = 0f; velY = 0f
                        return Output(orbitChanged = changed)
                    }
                    Mode.REANCHOR_2TO1 -> {
                        val p = pointers.firstOrNull { it.id == activeId } ?: pointers.firstOrNull() ?: return Output()
                        if (p.id != activeId) {
                            activeId = p.id; reanchorX = p.x; reanchorY = p.y; lastX = p.x; lastY = p.y
                            return Output()
                        }
                        // Wait for deliberate movement past reanchorSlopPx before resuming 1-finger orbit
                        if (hypot(p.x - reanchorX, p.y - reanchorY) >= reanchorSlopPx) {
                            mode = Mode.ORBIT_1F
                            lastX = p.x; lastY = p.y
                            lastMoveNs = nowNs
                            velX = 0f; velY = 0f
                        }
                        return Output()
                    }
                    Mode.IDLE -> return Output()
                }
            }
            Action.POINTER_UP -> {
                val remaining = pointers.filter { it.id != actionPointerId }
                velX = 0f; velY = 0f
                if (remaining.size >= 2) {
                    val a = remaining[0]; val b = remaining[1]
                    mode = Mode.TWO_FINGER
                    p0Id = a.id; p1Id = b.id
                    lastMidX = (a.x + b.x) * 0.5f
                    lastMidY = (a.y + b.y) * 0.5f
                    lastSpan = hypot(b.x - a.x, b.y - a.y)
                } else if (remaining.size == 1) {
                    // 2->1 lift-off: re-anchor remaining finger with ZERO jump!
                    val rem = remaining[0]
                    mode = Mode.REANCHOR_2TO1
                    activeId = rem.id
                    reanchorX = rem.x; reanchorY = rem.y
                    lastX = rem.x; lastY = rem.y
                    movedBeyondTap = true
                } else {
                    mode = Mode.IDLE
                    activeId = -1
                }
                return Output()
            }
            Action.UP -> {
                val prevMode = mode
                val wasTap = prevMode == Mode.ORBIT_1F && !movedBeyondTap && (nowNs - downNs) < 280_000_000L
                val recentMove = (nowNs - lastMoveNs) < 85_000_000L
                val outVx = if (prevMode == Mode.ORBIT_1F && movedBeyondTap && recentMove) velX else 0f
                val outVy = if (prevMode == Mode.ORBIT_1F && movedBeyondTap && recentMove) velY else 0f
                reset()
                if (wasTap) {
                    val isDouble = lastTapUpNs != 0L &&
                        (nowNs - lastTapUpNs) < 320_000_000L &&
                        hypot(downX - lastTapX, downY - lastTapY) < doubleTapSlopPx
                    if (isDouble) {
                        lastTapUpNs = 0L
                        return Output(doubleTap = true)
                    } else {
                        lastTapUpNs = nowNs; lastTapX = downX; lastTapY = downY
                        return Output(singleTap = downX to downY)
                    }
                }
                return Output(startInertiaX = outVx, startInertiaY = outVy)
            }
            Action.CANCEL -> {
                reset()
                return Output(cancelInertiaAndAnim = true)
            }
        }
    }
}

class PlotRenderer : GLSurfaceView.Renderer {
    @Volatile var scale = 0.01f
    @Volatile var offX = 0f
    @Volatile var offY = 0f
    @Volatile var fade = 1f
    @Volatile var moving2D = false
    @Volatile var bg = floatArrayOf(0f, 0f, 0f)
    // in 3D, the background's top and bottom (sRGB 0..1, ViewerBg.floats); null: the flat bg
    @Volatile var grad: FloatArray? = null
    // each layer's colour on the viewer's light ground (empty: the chunks' own)
    @Volatile var look = IntArray(0)
    // the layers the user turned off, a bit each
    @Volatile var off = 0
    fun shown(layer: Int) = layer !in 0..31 || (off shr layer) and 1 == 0
    // the layer focus: layers drawn at a quarter, a bit
    // each, and the active one, drawn after the rest (255 none)
    @Volatile var dim = 0
    @Volatile var lift = 255
    private fun dimmed(layer: Int) = layer in 0..31 && (dim shr layer) and 1 == 1
    @Volatile var three = false
    @Volatile var orbit = Orbit()
    @Volatile var shadingMode = ShadingMode.SHADED
    @Volatile var hiddenBodies: Set<Int> = emptySet()
    @Volatile var thermal = floatArrayOf(0f, 25f, 0f)
    @Volatile var exposure = 0f
    @Volatile var thick = 1600f
    @Volatile var top = IntArray(0)
    @Volatile var bottom = IntArray(0)
    private lateinit var cap: Program
    private lateinit var fill: Program
    private lateinit var fillCover: Program
    private lateinit var quad: Program
    private lateinit var copy: Program
    private lateinit var meshP: Program
    private lateinit var gradP: Program
    private lateinit var edgeP: Program
    // capsules, fill vertices, the model, the slab, the highlight's capsules and fills, feature edges
    private val bufs = IntArray(7)
    private val vao = IntArray(1)
    // the scene, coverage, the 3D multisampled target, and the 2D coverage multisampled target
    private val fbo = IntArray(4)
    private val tex = IntArray(2)
    // depth and stencil; 3D multisampled colour/depth; 2D coverage multisampled R8/stencil
    private val rb = IntArray(5)
    private var samples = 0
    private var ms = 0
    private var msCov = 0
    private var msSize = 0L
    // the camera this frame is drawn with
    private var cam = Orbit()
    private var frameMoving2D = false
    private var w = 0
    private var h = 0
    private var layers: List<Layer> = emptyList()
    private var meshCount = 0
    private var edgeCount = 0
    private var meshBodies: List<MeshBody> = emptyList()
    private var slabCount = 0
    private var hiCaps = 0
    private var hiTris = 0
    private var hiLayer = -1

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        if (glAllocated) {
            groups.clear()
            layers = emptyList()
            meshCount = 0
            edgeCount = 0
            meshBodies = emptyList()
            slabCount = 0
            hiCaps = 0
            hiTris = 0
            hiLayer = -1
        }
        cap = Program(CAP_V, CAP_F)
        fill = Program(FILL_V, FILL_F)
        fillCover = Program(QUAD_V, FILL_F)
        quad = Program(QUAD_V, QUAD_F)
        copy = Program(QUAD_V, COPY_F)
        meshP = Program(MESH_V, MESH_F)
        gradP = Program(QUAD_V, GRAD_F)
        edgeP = Program(EDGE_V, EDGE_F)
        glGenBuffers(7, bufs, 0)
        glGenVertexArrays(1, vao, 0)
        glGenFramebuffers(4, fbo, 0)
        glGenTextures(2, tex, 0)
        glGenRenderbuffers(5, rb, 0)
        glAllocated = true
        val n = IntArray(1)
        glGetIntegerv(GL_MAX_SAMPLES, n, 0)
        samples = if (n[0] >= 2) min(n[0], 4) else 0
        w = 0
        h = 0
        msSize = 0L
        onCreated()
    }
    /** Called on the GL thread once the buffers exist (PlotSurface runs the uploads asked before that). */
    var onCreated: () -> Unit = {}

    // the scene (colour) and coverage targets share one depth and stencil
    override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
        w = width
        h = height
        for ((i, fmt) in listOf(GL_RGBA8 to GL_RGBA, GL_R8 to GL_RED).withIndex()) {
            glBindTexture(GL_TEXTURE_2D, tex[i])
            glTexImage2D(GL_TEXTURE_2D, 0, fmt.first, w, h, 0, fmt.second, GL_UNSIGNED_BYTE, null)
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST)
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST)
        }
        glBindRenderbuffer(GL_RENDERBUFFER, rb[0])
        glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, w, h)
        for (i in 0..1) {
            glBindFramebuffer(GL_FRAMEBUFFER, fbo[i])
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, tex[i], 0)
            glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, rb[0])
        }
        // 4x MSAA 2D coverage FBO: gives rotated SMD pads, pours, and schematic fills smooth anti-aliased edges
        msCov = samples
        if (msCov >= 2) {
            glBindRenderbuffer(GL_RENDERBUFFER, rb[3])
            glRenderbufferStorageMultisample(GL_RENDERBUFFER, msCov, GL_R8, w, h)
            glBindRenderbuffer(GL_RENDERBUFFER, rb[4])
            glRenderbufferStorageMultisample(GL_RENDERBUFFER, msCov, GL_DEPTH24_STENCIL8, w, h)
            glBindFramebuffer(GL_FRAMEBUFFER, fbo[3])
            glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb[3])
            glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, rb[4])
            if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) msCov = 0
        }
        glBindFramebuffer(GL_FRAMEBUFFER, 0)
    }

    // the model's 4x multisampled target, made when 3D is first drawn at this size
    private fun multisample() {
        val size = (w.toLong() shl 32) or h.toLong()
        if (msSize == size) return
        msSize = size
        ms = samples
        if (ms == 0) return
        glBindRenderbuffer(GL_RENDERBUFFER, rb[1])
        glRenderbufferStorageMultisample(GL_RENDERBUFFER, ms, GL_RGBA8, w, h)
        glBindRenderbuffer(GL_RENDERBUFFER, rb[2])
        glRenderbufferStorageMultisample(GL_RENDERBUFFER, ms, GL_DEPTH24_STENCIL8, w, h)
        glBindFramebuffer(GL_FRAMEBUFFER, fbo[2])
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb[1])
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, rb[2])
        if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) ms = 0
        glBindFramebuffer(GL_FRAMEBUFFER, fbo[0])
    }

    private var glAllocated = false
    private var uploadBuf: FloatBuffer? = null
    @Volatile var onError: ((String) -> Unit)? = null

    @Volatile var loadedFam: String? = null
    @Volatile var onFrameDrawn: ((String) -> Unit)? = null

    /** Frees every GL object and the staging buffer on the GL thread before the surface detaches. */
    fun release() {
        uploadBuf = null
        loadedFam = null
        layers = emptyList()
        meshCount = 0
        edgeCount = 0
        meshBodies = emptyList()
        slabCount = 0
        hiCaps = 0
        hiTris = 0
        hiLayer = -1
        if (!glAllocated) return
        glAllocated = false
        partsReset()
        glDeleteBuffers(bufs.size, bufs, 0)
        glDeleteVertexArrays(vao.size, vao, 0)
        glDeleteFramebuffers(fbo.size, fbo, 0)
        glDeleteTextures(tex.size, tex, 0)
        glDeleteRenderbuffers(rb.size, rb, 0)
        bufs.fill(0); vao.fill(0); fbo.fill(0); tex.fill(0); rb.fill(0)
        if (::cap.isInitialized) {
            for (p in arrayOf(cap, fill, fillCover, quad, copy, meshP, gradP, edgeP)) glDeleteProgram(p.id)
        }
        w = 0; h = 0; msSize = 0L
    }

    private fun stagingBuffer(): FloatBuffer =
        uploadBuf ?: ByteBuffer.allocateDirect(UPLOAD_CHUNK_FLOATS * 4)
            .order(ByteOrder.nativeOrder()).asFloatBuffer().also { uploadBuf = it }

    private fun put(buf: Int, data: FloatArray) {
        glBindBuffer(GL_ARRAY_BUFFER, buf)
        if (data.isEmpty()) {
            glBufferData(GL_ARRAY_BUFFER, 0, null, GL_STATIC_DRAW)
            return
        }
        val sb = stagingBuffer()
        if (data.size <= UPLOAD_CHUNK_FLOATS) {
            sb.clear()
            sb.put(data)
            sb.position(0)
            glBufferData(GL_ARRAY_BUFFER, data.size * 4, sb, GL_STATIC_DRAW)
            return
        }
        uploadFloatChunks(
            totalFloats = data.size,
            chunkFloats = UPLOAD_CHUNK_FLOATS,
            alloc = { bytes -> glBufferData(GL_ARRAY_BUFFER, bytes, null, GL_STATIC_DRAW) },
            sub = { offsetBytes, start, count ->
                sb.clear()
                sb.put(data, start, count)
                sb.position(0)
                glBufferSubData(GL_ARRAY_BUFFER, offsetBytes, count * 4, sb)
            },
        )
    }

    // a plot's chunks into two buffers, layer by layer (the hub sends them
    // in paint order); runs on the GL thread
    fun load(chunks: List<PlotChunk>, fresh: Set<Int>, fam: String? = null) {
        loadedFam = fam
        val caps = PlotFloats(chunks.sumOf { it.caps.size })
        val tris = PlotFloats(chunks.sumOf { it.tris.size })
        val out = ArrayList<Layer>()
        var i = 0
        while (i < chunks.size) {
            val first = chunks[i]
            var j = i
            while (j < chunks.size && chunks[j].layer == first.layer && chunks[j].own == first.own &&
                (!first.own || (chunks[j].color == first.color && chunks[j].alpha == first.alpha))) j++
            val c0 = caps.size / 5
            val t0 = tris.size / 2
            for (k in i until j) if (k !in fresh) { caps.addAll(chunks[k].caps); tris.addAll(chunks[k].tris) }
            val c1 = caps.size / 5
            val t1 = tris.size / 2
            for (k in i until j) if (k in fresh) { caps.addAll(chunks[k].caps); tris.addAll(chunks[k].tris) }
            val rgb = if (!first.own && first.layer in look.indices) look[first.layer] else first.color
            out.add(Layer(first.layer, floatArrayOf(((rgb shr 16) and 255) / 255f, ((rgb shr 8) and 255) / 255f, (rgb and 255) / 255f, first.alpha),
                c0 until c1, c1 until caps.size / 5, t0 until t1, t1 until tris.size / 2))
            i = j
        }
        put(bufs[0], caps.array())
        put(bufs[1], tris.array())
        layers = out
    }

    // the 3D model (GL thread)
    fun mesh(m: PlotMesh?) {
        if (m == null || m.colors.isEmpty()) {
            meshCount = 0
            edgeCount = 0
            meshBodies = emptyList()
            return
        }
        try {
            val data = if (m.packed.isNotEmpty()) m.packed else packSolid(m.verts, m.colors)
            put(bufs[2], data)
            meshCount = m.colors.size
            meshBodies = m.bodies
            if (m.edges.isNotEmpty()) {
                put(bufs[6], m.edges)
                edgeCount = m.edges.size / 3
            } else {
                edgeCount = 0
            }
            onError?.invoke("")
        } catch (_: OutOfMemoryError) {
            meshCount = 0
            edgeCount = 0
            meshBodies = emptyList()
            onError?.invoke(Msg.android_mesh_bad)
        }
    }

    // The parts that came after the board: one buffer a part frame, appended on
    // arrival (the board's is never rebuilt), each fading in over FADE_MS from
    // the frame it was uploaded in. GL thread.
    private class Group(val buf: Int, val count: Int, val at: Long)
    private val groups = ArrayList<Group>()
    /** asks for another frame while a part is fading (set by the surface) */
    @Volatile var onFade: (() -> Unit)? = null
    fun partsReset() {
        if (groups.isEmpty()) return
        glDeleteBuffers(groups.size, groups.map { it.buf }.toIntArray(), 0)
        groups.clear()
    }
    fun partAdd(g: PartGroup) {
        if (g.count == 0) return
        val b = IntArray(1)
        glGenBuffers(1, b, 0)
        try {
            put(b[0], g.packed)
            groups.add(Group(b[0], g.count, android.os.SystemClock.uptimeMillis()))
        } catch (_: OutOfMemoryError) {
            glDeleteBuffers(1, b, 0)
            onError?.invoke(Msg.android_mesh_bad)
        }
    }

    // the board as a plain slab (before its model arrives; GL thread)
    fun slab(box: FloatArray, color: Int) {
        if (box.size < 4) { slabCount = 0; return }
        val x0 = box[0]; val y0 = box[1]; val x1 = box[2]; val y1 = box[3]; val z1 = thick
        val p = arrayOf(floatArrayOf(x0, y0, 0f), floatArrayOf(x1, y0, 0f), floatArrayOf(x1, y1, 0f), floatArrayOf(x0, y1, 0f),
            floatArrayOf(x0, y0, z1), floatArrayOf(x1, y0, z1), floatArrayOf(x1, y1, z1), floatArrayOf(x0, y1, z1))
        val faces = arrayOf(intArrayOf(0, 1, 2, 3), intArrayOf(4, 5, 6, 7), intArrayOf(0, 1, 5, 4), intArrayOf(1, 2, 6, 5), intArrayOf(2, 3, 7, 6), intArrayOf(3, 0, 4, 7))
        val v = Floats()
        val c = ArrayList<Int>()
        for (f in faces) {
            val a = p[f[0]]; val b = p[f[1]]; val d = p[f[2]]
            val ux = b[0] - a[0]; val uy = b[1] - a[1]; val uz = b[2] - a[2]
            val vx = d[0] - a[0]; val vy = d[1] - a[1]; val vz = d[2] - a[2]
            val nx = uy * vz - uz * vy; val ny = uz * vx - ux * vz; val nz = ux * vy - uy * vx
            val l = max(hypot(hypot(nx, ny), nz), 1e-6f)
            for (k in intArrayOf(0, 1, 2, 0, 2, 3)) { val q = p[f[k]]; v.add(q[0], q[1], q[2], nx / l, ny / l, nz / l); c.add(color) }
        }
        put(bufs[3], packSolid(v.array(), c.toIntArray()))
        slabCount = c.size
    }

    // the picked piece, drawn bright over everything (GL thread)
    /** Many pieces lit at once (a net or a part the cross-probe found): their caps and fills in one buffer, drawn as the picked piece is. */
    fun highlightAll(ps: List<Pair<PlotChunk, PlotChunk.Piece>>) {
        if (ps.isEmpty()) { hiCaps = 0; hiTris = 0; hiLayer = -1; return }
        val caps = FloatArray(ps.sumOf { it.second.caps.count() } * 5); val tris = FloatArray(ps.sumOf { it.second.tris.count() } * 6)
        var ci = 0; var ti = 0
        for ((c, p) in ps) {
            if (p.caps.count() > 0) { System.arraycopy(c.caps, p.caps.first * 5, caps, ci, p.caps.count() * 5); ci += p.caps.count() * 5 }
            if (p.tris.count() > 0) { System.arraycopy(c.tris, p.tris.first * 6, tris, ti, p.tris.count() * 6); ti += p.tris.count() * 6 }
        }
        put(bufs[4], caps); put(bufs[5], tris)
        hiCaps = ps.sumOf { it.second.caps.count() }; hiTris = ps.sumOf { it.second.tris.count() } * 3; hiLayer = ps.first().first.layer
    }
    fun highlight(c: PlotChunk?, p: PlotChunk.Piece?) {
        if (c == null || p == null) { hiCaps = 0; hiTris = 0; hiLayer = -1; return }
        put(bufs[4], c.caps.copyOfRange(p.caps.first * 5, (p.caps.last + 1) * 5))
        put(bufs[5], c.tris.copyOfRange(p.tris.first * 6, (p.tris.last + 1) * 6))
        hiCaps = p.caps.count()
        hiTris = p.tris.count() * 3
        hiLayer = c.layer
    }

    private var mvp = FloatArray(16)
    private var z = 0f

    private fun view(p: Program) {
        glUniform2f(p.at("size"), w.toFloat(), h.toFloat())
        val s = scale.toDouble().coerceAtLeast(1e-9)
        val cx = ((w * 0.5 - offX.toDouble()) / s).toFloat()
        val cy = ((h * 0.5 - offY.toDouble()) / s).toFloat()
        glUniform2f(p.at("camCenter"), cx, cy)
        glUniform1f(p.at("scale"), scale)
        glUniform1i(p.at("three"), if (three) 1 else 0)
        glUniformMatrix4fv(p.at("mvp"), 1, false, mvp, 0)
        glUniform1f(p.at("z"), z)
        val focal = if (cam.orthographic) 1f / max(cam.unit(h), 1e-6f) else 1f / tan(cam.fov * Math.PI.toFloat() / 360f) * h / 2f
        glUniform1f(p.at("focal"), focal)
    }

    // one layer's coverage (fills by stencil, then capsules), laid over the scene
    private fun layer(color: FloatArray, capBuf: Int, caps: List<Pair<IntRange, Float>>, triBuf: Int, tris: List<Pair<IntRange, Float>>) {
        val hasCaps = caps.any { !it.first.isEmpty() }
        val hasTris = tris.any { !it.first.isEmpty() }
        if (!hasCaps && !hasTris) return
        val useMsaa2D = !three && !frameMoving2D && msCov >= 2
        glBindFramebuffer(GL_FRAMEBUFFER, if (useMsaa2D) fbo[3] else fbo[1])
        glClearColor(0f, 0f, 0f, 0f)
        glClearStencil(0)
        glStencilMask(0xFF)
        glColorMask(true, true, true, true)
        glClear(GL_COLOR_BUFFER_BIT or GL_STENCIL_BUFFER_BIT)
        glEnable(GL_BLEND)
        glBlendEquation(GL_MAX)
        glBlendFunc(GL_ONE, GL_ONE)
        if (three) { glEnable(GL_DEPTH_TEST); glDepthFunc(GL_LEQUAL); glDepthMask(false) } else glDisable(GL_DEPTH_TEST)
        if (hasTris) {
            glUseProgram(fill.id)
            view(fill)
            glBindBuffer(GL_ARRAY_BUFFER, triBuf)
            glVertexAttribDivisor(0, 0)
            glDisableVertexAttribArray(1)
            glDisableVertexAttribArray(2)
            for ((r, f) in tris) {
                if (r.isEmpty()) continue
                glUseProgram(fill.id)
                glEnableVertexAttribArray(0)
                glVertexAttribPointer(0, 2, GL_FLOAT, false, 8, r.first * 8)
                glEnable(GL_STENCIL_TEST)
                glColorMask(false, false, false, false)
                glStencilFunc(GL_ALWAYS, 0, 0xFF)
                glStencilOpSeparate(GL_FRONT, GL_KEEP, GL_KEEP, GL_INCR_WRAP)
                glStencilOpSeparate(GL_BACK, GL_KEEP, GL_KEEP, GL_DECR_WRAP)
                glDrawArrays(GL_TRIANGLES, 0, r.last - r.first + 1)
                glColorMask(true, true, true, true)
                glStencilFunc(GL_NOTEQUAL, 0, 0xFF)
                glStencilOp(GL_KEEP, GL_KEEP, GL_ZERO)
                if (three) {
                    glUniform1f(fill.at("fade"), f)
                    glDrawArrays(GL_TRIANGLES, 0, r.last - r.first + 1)
                } else {
                    // The stencil already identifies exactly which samples belong to
                    // this group. Cover and clear them once, retaining its fade. Only
                    // the depth-tested 3D pass needs the original triangle positions.
                    glDisableVertexAttribArray(0)
                    glUseProgram(fillCover.id)
                    glUniform1f(fillCover.at("fade"), f)
                    glDrawArrays(GL_TRIANGLES, 0, 3)
                }
                glDisable(GL_STENCIL_TEST)
            }
            glDisableVertexAttribArray(0)
        }
        if (hasCaps) {
            glUseProgram(cap.id)
            view(cap)
            glBindBuffer(GL_ARRAY_BUFFER, capBuf)
            glEnableVertexAttribArray(0)
            glEnableVertexAttribArray(1)
            glVertexAttribDivisor(0, 1)
            glVertexAttribDivisor(1, 1)
            for ((r, f) in caps) {
                if (r.isEmpty()) continue
                glUniform1f(cap.at("fade"), f)
                glVertexAttribPointer(0, 4, GL_FLOAT, false, 20, r.first * 20)
                glVertexAttribPointer(1, 1, GL_FLOAT, false, 20, r.first * 20 + 16)
                glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, r.last - r.first + 1)
            }
            glVertexAttribDivisor(0, 0)
            glVertexAttribDivisor(1, 0)
            glDisableVertexAttribArray(0)
            glDisableVertexAttribArray(1)
        }
        glDisable(GL_DEPTH_TEST)
        if (useMsaa2D) {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, fbo[3])
            glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fbo[1])
            glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST)
        }
        // the layer over the scene
        glBindFramebuffer(GL_FRAMEBUFFER, fbo[0])
        glBlendEquation(GL_FUNC_ADD)
        glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)
        glUseProgram(quad.id)
        glActiveTexture(GL_TEXTURE0)
        glBindTexture(GL_TEXTURE_2D, tex[1])
        glUniform1i(quad.at("cov"), 0)
        glUniform4f(quad.at("color"), color[0], color[1], color[2], color[3])
        glDrawArrays(GL_TRIANGLES, 0, 3)
    }

    // the gradient over the bound target (the scene, or the multisampled one the scene is resolved from); no depth written
    private fun backdrop() {
        val g = grad ?: return
        glDisable(GL_DEPTH_TEST)
        glDisable(GL_BLEND)
        glDisable(GL_STENCIL_TEST)
        glUseProgram(gradP.id)
        glUniform3f(gradP.at("top"), g[0], g[1], g[2])
        glUniform3f(gradP.at("bottom"), g[3], g[4], g[5])
        glUniform1f(gradP.at("height"), h.toFloat())
        glDrawArrays(GL_TRIANGLES, 0, 3)
    }

    private fun draw(l: Layer) =
        layer(if (dimmed(l.layer)) l.color.copyOf().also { it[3] *= 0.25f } else l.color,
            bufs[0], listOf(l.caps to 1f, l.freshCaps to fade), bufs[1], listOf(l.tris to 1f, l.freshTris to fade))

    private fun hi() {
        if (hiCaps + hiTris == 0) return
        // white on a dark page; on a light page white only fades the lit piece away, so there it is the accent blue
        val light = 0.299f * bg[0] + 0.587f * bg[1] + 0.114f * bg[2] > 0.5f
        layer(if (light) floatArrayOf(0.114f, 0.435f, 0.839f, 1f) else floatArrayOf(1f, 1f, 1f, 0.8f), bufs[4], listOf(0 until hiCaps to 1f), bufs[5], listOf(0 until hiTris to 1f))
    }

    private fun model(buf: Int, count: Int, alpha: Float = 1f, xray: Boolean = false, bodies: List<MeshBody> = emptyList(), hidden: Set<Int> = emptySet()) {
        glUseProgram(meshP.id)
        glUniformMatrix4fv(meshP.at("mvp"), 1, false, mvp, 0)
        for ((name, v) in listOf("eye" to cam.eye(), "right" to cam.r, "up" to cam.u, "forward" to cam.f, "thermal" to thermal))
            glUniform3f(meshP.at(name), v[0], v[1], v[2])
        glUniform1f(meshP.at("exposure"), exposure)
        glUniform1f(meshP.at("orthographic"), if (cam.orthographic) 1f else 0f)
        glUniform1f(meshP.at("alpha"), alpha)
        glUniform1f(meshP.at("xray"), if (xray) 1f else 0f)
        glBindBuffer(GL_ARRAY_BUFFER, buf)
        for (k in 0..2) { glEnableVertexAttribArray(k); glVertexAttribDivisor(k, 0) }
        glVertexAttribPointer(0, 3, GL_FLOAT, false, 36, 0)
        glVertexAttribPointer(1, 3, GL_FLOAT, false, 36, 12)
        glVertexAttribPointer(2, 3, GL_FLOAT, false, 36, 24)
        if (bodies.isEmpty() || hidden.isEmpty()) {
            glDrawArrays(GL_TRIANGLES, 0, count)
        } else {
            for (b in bodies) {
                if (b.id !in hidden && b.vertCount > 0) glDrawArrays(GL_TRIANGLES, b.vertStart, b.vertCount)
            }
        }
        for (k in 0..2) glDisableVertexAttribArray(k)
    }

    private fun drawEdges(alpha: Float, hidden: Set<Int>) {
        if (edgeCount < 2) return
        val g = grad
        val lum = if (g != null) 0.299f * ((g[0] + g[3]) * 0.5f) + 0.587f * ((g[1] + g[4]) * 0.5f) + 0.114f * ((g[2] + g[5]) * 0.5f)
        else 0.299f * bg[0] + 0.587f * bg[1] + 0.114f * bg[2]
        val lightBg = lum > 0.5f
        glUseProgram(edgeP.id)
        glUniformMatrix4fv(edgeP.at("mvp"), 1, false, mvp, 0)
        glUniform2f(edgeP.at("size"), w.toFloat(), h.toFloat())
        glUniform1f(edgeP.at("halfWidth"), 1.0f)
        if (lightBg) glUniform4f(edgeP.at("color"), 0.08f, 0.10f, 0.14f, alpha)
        else glUniform4f(edgeP.at("color"), 0.88f, 0.92f, 0.98f, alpha)
        glBindBuffer(GL_ARRAY_BUFFER, bufs[6])
        glEnableVertexAttribArray(0)
        glEnableVertexAttribArray(1)
        glVertexAttribDivisor(0, 1)
        glVertexAttribDivisor(1, 1)
        if (meshBodies.isEmpty() || hidden.isEmpty()) {
            glVertexAttribPointer(0, 3, GL_FLOAT, false, 24, 0)
            glVertexAttribPointer(1, 3, GL_FLOAT, false, 24, 12)
            glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, edgeCount / 2)
        } else {
            for (b in meshBodies) {
                if (b.id !in hidden && b.edgeCount >= 2) {
                    val byteOff = b.edgeStart * 12
                    glVertexAttribPointer(0, 3, GL_FLOAT, false, 24, byteOff)
                    glVertexAttribPointer(1, 3, GL_FLOAT, false, 24, byteOff + 12)
                    glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, b.edgeCount / 2)
                }
            }
        }
        glVertexAttribDivisor(0, 0)
        glVertexAttribDivisor(1, 0)
        glDisableVertexAttribArray(0)
        glDisableVertexAttribArray(1)
    }

    // debug builds: frame times while something moves, to logcat (tag bp3d): the gap between frames and the GPU's time for one (glFinish)
    private val gaps = ArrayList<Float>(); private val gpu = ArrayList<Float>(); private var last = 0L
    private fun timed(t0: Long) {
        if (!BuildConfig.DEBUG) return
        glFinish(); val now = System.nanoTime()
        if (last != 0L && now - last < 500_000_000L) { gaps.add((now - last) / 1e6f); gpu.add((now - t0) / 1e6f) }
        last = now
        if (gaps.size >= 60) {
            fun pct(a: List<Float>, q: Float) = a.sorted()[((a.size - 1) * q).toInt()]
            android.util.Log.i("bp3d", "frames=${gaps.size} gap p50=%.1f p95=%.1f ms draw p50=%.1f p95=%.1f ms tris=${meshCount / 3}".format(pct(gaps, .5f), pct(gaps, .95f), pct(gpu, .5f), pct(gpu, .95f)))
            gaps.clear(); gpu.clear()
        }
    }

    override fun onDrawFrame(gl: GL10?) {
        val t0 = System.nanoTime()
        draw()
        timed(t0)
        val fam = loadedFam
        if (fam != null) {
            onFrameDrawn?.invoke(fam)
        }
    }
    private fun draw() {
        frameMoving2D = moving2D
        glBindVertexArray(vao[0])
        glViewport(0, 0, w, h)
        glDisable(GL_CULL_FACE)
        glBindFramebuffer(GL_FRAMEBUFFER, fbo[0])
        glClearColor(bg[0], bg[1], bg[2], 1f)
        glClearDepthf(1f)
        glDepthMask(true)
        glClear(GL_COLOR_BUFFER_BIT or GL_DEPTH_BUFFER_BIT or GL_STENCIL_BUFFER_BIT)
        if (three) {
            cam = orbit
            mvp = cam.mvp(w.toFloat() / max(h, 1))
            // the model (or a slab) with depth, then the faces' layers over it,
            // the model multisampled (resolved into the scene)
            val (mb, mc) = if (meshCount > 0) bufs[2] to meshCount else bufs[3] to slabCount
            multisample()
            if (ms > 0) {
                glBindFramebuffer(GL_FRAMEBUFFER, fbo[2])
                glClear(GL_COLOR_BUFFER_BIT or GL_DEPTH_BUFFER_BIT or GL_STENCIL_BUFFER_BIT)
            }
            backdrop()
            glEnable(GL_DEPTH_TEST)
            glDepthFunc(GL_LESS)
            glDisable(GL_BLEND)
            val now = android.os.SystemClock.uptimeMillis()
            val mode = shadingMode
            val hidden = hiddenBodies
            val useMeshBodies = if (meshCount > 0) meshBodies else emptyList()
            when (mode) {
                ShadingMode.SHADED -> {
                    if (mc > 0) model(mb, mc, bodies = useMeshBodies, hidden = hidden)
                    for (g in groups) if (now - g.at >= PlotMesh.FADE_MS) model(g.buf, g.count)
                }
                ShadingMode.EDGES -> {
                    glEnable(GL_POLYGON_OFFSET_FILL)
                    glPolygonOffset(1.2f, 1.2f)
                    if (mc > 0) model(mb, mc, bodies = useMeshBodies, hidden = hidden)
                    for (g in groups) if (now - g.at >= PlotMesh.FADE_MS) model(g.buf, g.count)
                    glDisable(GL_POLYGON_OFFSET_FILL)
                    if (meshCount > 0) {
                        glEnable(GL_BLEND)
                        glBlendEquation(GL_FUNC_ADD)
                        glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
                        glDepthFunc(GL_LEQUAL)
                        drawEdges(0.72f, hidden)
                        glDepthFunc(GL_LESS)
                        glDisable(GL_BLEND)
                    }
                }
                ShadingMode.XRAY -> {
                    glEnable(GL_BLEND)
                    glBlendEquation(GL_FUNC_ADD)
                    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
                    glDepthMask(false)
                    if (mc > 0) model(mb, mc, alpha = 1f, xray = true, bodies = useMeshBodies, hidden = hidden)
                    for (g in groups) if (now - g.at >= PlotMesh.FADE_MS) model(g.buf, g.count, alpha = 1f, xray = true)
                    if (meshCount > 0) drawEdges(0.45f, hidden)
                    glDepthMask(true)
                    glDisable(GL_BLEND)
                }
                ShadingMode.WIRE -> {
                    glEnable(GL_BLEND)
                    glBlendEquation(GL_FUNC_ADD)
                    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
                    if (meshCount > 0 && edgeCount > 0) {
                        glDepthMask(false)
                        drawEdges(0.92f, hidden)
                        glDepthMask(true)
                    } else if (mc > 0) {
                        glDepthMask(false)
                        model(mb, mc, alpha = 0.28f, xray = true, bodies = useMeshBodies, hidden = hidden)
                        glDepthMask(true)
                    }
                    glDisable(GL_BLEND)
                }
            }
            if (ms > 0) {
                // resolve the colour; the layers test against depth drawn again
                // single-sampled (cheaper on tilers than storing and resolving
                // the multisampled depth, and exact)
                glBindFramebuffer(GL_READ_FRAMEBUFFER, fbo[2])
                glBindFramebuffer(GL_DRAW_FRAMEBUFFER, fbo[0])
                glBlitFramebuffer(0, 0, w, h, 0, 0, w, h, GL_COLOR_BUFFER_BIT, GL_NEAREST)
                glInvalidateFramebuffer(GL_READ_FRAMEBUFFER, 2, intArrayOf(GL_COLOR_ATTACHMENT0, GL_DEPTH_STENCIL_ATTACHMENT), 0)
                glBindFramebuffer(GL_FRAMEBUFFER, fbo[0])
                glColorMask(false, false, false, false)
                val writeDepth = mode != ShadingMode.WIRE && mode != ShadingMode.XRAY
                if (mc > 0 && writeDepth) model(mb, mc, bodies = useMeshBodies, hidden = hidden)
                for (g in groups) if (now - g.at >= PlotMesh.FADE_MS && writeDepth) model(g.buf, g.count)
                glColorMask(true, true, true, true)
            }
            glDisable(GL_DEPTH_TEST)
            // the board's layers lie on a plain slab until its model comes,
            // which has its own mask, silk and pads (a picked piece still shows)
            for ((face, zz) in listOf(top to thick + 40f, bottom to -40f)) {
                z = zz
                if (meshCount == 0) for (id in face) for (l in layers) if (l.layer == id && shown(l.layer)) draw(l)
                if (hiLayer in face) hi()
            }
            // the parts still fading, blended over everything: depth tested, no depth write
            if (groups.any { now - it.at < PlotMesh.FADE_MS }) {
                glEnable(GL_DEPTH_TEST)
                glDepthFunc(GL_LESS)
                glDepthMask(false)
                glDisable(GL_STENCIL_TEST)
                glEnable(GL_BLEND)
                glBlendEquation(GL_FUNC_ADD)
                glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA)
                for (g in groups) if (now - g.at < PlotMesh.FADE_MS) model(g.buf, g.count, PlotMesh.fadeAt((now - g.at).toFloat()))
                glDepthMask(true)
                glDisable(GL_BLEND)
                glDisable(GL_DEPTH_TEST)
                onFade?.invoke()
            }
        } else {
            // the active layer on top, as KiCad draws it
            for (l in layers) if (shown(l.layer) && l.layer != lift) draw(l)
            for (l in layers) if (shown(l.layer) && l.layer == lift) draw(l)
            hi()
        }
        // the scene to the screen
        glBindFramebuffer(GL_FRAMEBUFFER, 0)
        glDisable(GL_BLEND)
        glDisable(GL_DEPTH_TEST)
        glUseProgram(copy.id)
        glActiveTexture(GL_TEXTURE0)
        glBindTexture(GL_TEXTURE_2D, tex[0])
        glUniform1i(copy.at("scene"), 0)
        glDrawArrays(GL_TRIANGLES, 0, 3)
    }
}

internal const val UPLOAD_CHUNK_FLOATS = 1_048_576 // 4 MiB direct staging buffer (fits well inside ART non-moving space)

internal fun uploadFloatChunks(
    totalFloats: Int,
    chunkFloats: Int = UPLOAD_CHUNK_FLOATS,
    alloc: (Int) -> Unit,
    sub: (offsetBytes: Int, startFloat: Int, countFloats: Int) -> Unit,
) {
    alloc(totalFloats * 4)
    var off = 0
    while (off < totalFloats) {
        val count = min(chunkFloats, totalFloats - off)
        sub(off * 4, off, count)
        off += count
    }
}

/** A hierarchical sheet symbol's hit target on a 2D schematic canvas (box: [minX, minY, maxX, maxY] in micrometres). */
internal class SheetHit(val id: String, val box: FloatArray)

/** Pick the smallest sheet symbol box containing (qx, qy) in micrometres, matching iOS PlotCanvas.tap. */
internal fun pickSheetHit(hits: List<SheetHit>, qx: Float, qy: Float): String? =
    hits.filter { h ->
        h.box.size >= 4 && qx >= h.box[0] && qx <= h.box[2] && qy >= h.box[1] && qy <= h.box[3]
    }.minByOrNull { h ->
        (h.box[2] - h.box[0]) * (h.box[3] - h.box[1])
    }?.id

@SuppressLint("ViewConstructor")
/**
 * A view at rest that sees less than SHARE of a STEP asks the hub to mesh its solids there finer (`viewer.refine`, as the desktop's
 * solid.rs): x, y, z and the size around it, millimetres. A place is asked for once a model.
 */
internal class FinerAsk {
    private var key = ""
    private var asked: FloatArray? = null
    fun next(o: Orbit, mesh: PlotMesh, key: String, aspect: Float): FloatArray? {
        if (key != this.key) { this.key = key; asked = null }
        val file = key.split("|", limit = 3).last().lowercase(); val b = mesh.box
        if (mesh.rough || b.size != 6 || !(file.endsWith(".step") || file.endsWith(".stp"))) return null
        val half = tan(o.fov * Math.PI.toFloat() / 360f) * o.dist * max(aspect, 1f)
        val diag = sqrt((b[3] - b[0]) * (b[3] - b[0]) + (b[4] - b[1]) * (b[4] - b[1]) + (b[5] - b[2]) * (b[5] - b[2]))
        if (half >= diag / 2f * SHARE) return null
        val t = o.target(); val a = floatArrayOf(t[0] / 1000f, t[1] / 1000f, t[2] / 1000f, half * 1.5f / 1000f)
        if (asked?.let { a[3] * 4 > it[3] && sqrt((it[0] - a[0]) * (it[0] - a[0]) + (it[1] - a[1]) * (it[1] - a[1]) + (it[2] - a[2]) * (it[2] - a[2])) + a[3] <= it[3] } == true) return null
        asked = a
        return a
    }
    companion object { const val SHARE = 0.35f }
}

class PlotSurface(context: Context) : GLSurfaceView(context) {
    /** At rest close to a STEP: the key, and where its solids are wanted finer. */
    var onFiner: ((String, FloatArray) -> Unit)? = null
    private val finer = FinerAsk()
    private val rested = Runnable {
        val m = shownMesh
        if (m?.mesh != null && three && height > 0) finer.next(renderer.orbit, m.mesh, m.key, width.toFloat() / height)?.let { onFiner?.invoke(m.key, it) }
    }
    val renderer = PlotRenderer()
    var box = FloatArray(0)
    // the board's rectangle: the 3D view turns about its centre
    var edge = FloatArray(0)
    var margin = 0.9f
    var zmin = 0.5f
    var zmax = 0.5f
    var tap = 14f
    var fadeMs = 220f
    var chunks: List<PlotChunk> = emptyList()
    var onPick: (Pair<Int, Int>?) -> Unit = {}
    // a schematic's child sheet symbols (micrometres) and what a tap on one opens
    internal var sheetHits: List<SheetHit> = emptyList()
    var onSheet: (String) -> Unit = {}
    /** Notified on 3D camera draw (update triad state without recomposing parent). */
    var onOrbitBasisChanged: (Orbit) -> Unit = {}
    /** Notified only when active preset changes (avoids per-frame Compose recomposition). */
    var onPresetChanged: (ViewPreset?) -> Unit = {}
    var onError: ((String) -> Unit)? = null
        set(value) {
            field = value
            renderer.onError = value?.let { cb -> { msg -> post { cb(msg) } } }
        }
    var onDrawn: ((String) -> Unit)? = null
    private var lastDrawnFam: String? = null
    private var activePreset: ViewPreset? = ViewPreset.ISO
    private var lastNotifiedPreset: ViewPreset? = ViewPreset.ISO
    private var pendingPick: Runnable? = null
    private fun cancelPendingPick() {
        pendingPick?.let { removeCallbacks(it) }
        pendingPick = null
    }
    private fun setActivePreset(p: ViewPreset?) {
        activePreset = p
        if (p != lastNotifiedPreset) {
            lastNotifiedPreset = p
            onPresetChanged(p)
        }
    }
    private var orbitAnim: OrbitAnim? = null
    private var orbitVelX = 0f
    private var orbitVelY = 0f
    private val density = context.resources.displayMetrics.density
    private val touch3d = TouchCameraController(density)
    private var fitted = false
    private var shownFam = ""
    private var fadeFrom = 0L
    private var flingX = 0f
    private var flingY = 0f
    private var last = 0L
    private var ticking = false
    private var shown: PlotFrame? = null
    private var shownMesh: MeshFrame? = null
    private var picked = ""
    private var sourceEpoch = 0
    private var tapDownEpoch = 0

    private data class Pose(val scale: Float, val x: Float, val y: Float, val orbit: Orbit, val width: Int, val height: Int)
    private companion object { val poses = LinkedHashMap<String, Pose>() }
    private var stateKey = ""
    private var pendingPose: Pose? = null
    private fun savePose() {
        if (!fitted || stateKey.isEmpty()) return
        poses.remove(stateKey); poses[stateKey] = Pose(renderer.scale, renderer.offX, renderer.offY, renderer.orbit.copy(), width, height)
        while (poses.size > 64) poses.remove(poses.keys.first())
    }
    private val restore = GlRestoreState()

    fun bindSource(key: String) {
        if (key == stateKey) return
        stopMoving2D()
        savePose(); stateKey = key; pendingPose = poses[key]
        sourceEpoch++
        sheetHits = emptyList()
        fitted = false; box = FloatArray(0); edge = FloatArray(0); chunks = emptyList(); shown = null; shownMesh = null; picked = ""; lit = emptyList(); shownGen = -1; shownParts = 0; focusBox = null; lastDrawnFam = null
        cancelPendingPick()
        flingX = 0f; flingY = 0f; orbitVelX = 0f; orbitVelY = 0f; orbitAnim = null; setActivePreset(ViewPreset.ISO); touch3d.reset()
        restore.updateAndQueue(
            mutate = { restore.clearUnsafe() },
            upload = { renderer.load(emptyList(), emptySet(), null); renderer.mesh(null); renderer.partsReset(); renderer.highlight(null, null); renderer.slab(FloatArray(0), 0) },
            enqueue = { super.queueEvent(it) },
        )
    }
    private fun restorePose() {
        val pose = pendingPose ?: return
        if (width <= 0) return
        renderer.scale = pose.scale; renderer.offX = pose.x + (width - pose.width) / 2f; renderer.offY = pose.y + (height - pose.height) / 2f
        renderer.orbit = pose.orbit.copy(); fitted = true; pendingPose = null
    }
    private var released = false
    private var pausedForSurface = false

    private fun releaseGlObjects() {
        val ready = restore.onGlReleased()
        if (ready) {
            val latch = java.util.concurrent.CountDownLatch(1)
            super.queueEvent {
                try { renderer.release() } finally { latch.countDown() }
            }
            try { latch.await(1500, java.util.concurrent.TimeUnit.MILLISECONDS) } catch (_: InterruptedException) {}
        }
    }

    /** Final teardown called from Compose AndroidView.onRelease: frees GL objects and drops callbacks permanently. */
    fun releaseGl() {
        if (released) return
        released = true
        stopMoving2D()
        cancelPendingPick()
        savePose(); Choreographer.getInstance().removeFrameCallback(frame); ticking = false
        shown = null; shownMesh = null; chunks = emptyList(); lit = emptyList(); picked = ""; lastDrawnFam = null
        restore.clear()
        onPick = {}; hand = null
        sourceEpoch++
        sheetHits = emptyList(); onSheet = {}
        onFiner = null; removeCallbacks(rested)
        onOrbitBasisChanged = {}; onPresetChanged = {}; onError = null; onDrawn = null
        renderer.onFade = null; renderer.onCreated = {}; renderer.onFrameDrawn = null
        releaseGlObjects()
        if (!pausedForSurface) {
            pausedForSurface = true
            onPause()
        }
    }

    override fun surfaceCreated(holder: android.view.SurfaceHolder) {
        super.surfaceCreated(holder)
        if (pausedForSurface && !released) {
            pausedForSurface = false
            onResume()
        }
    }

    override fun surfaceDestroyed(holder: android.view.SurfaceHolder) {
        releaseGlObjects()
        super.surfaceDestroyed(holder)
        if (!pausedForSurface) {
            pausedForSurface = true
            onPause()
        }
    }

    override fun onDetachedFromWindow() {
        stopMoving2D()
        cancelPendingPick()
        savePose(); Choreographer.getInstance().removeFrameCallback(frame); ticking = false
        releaseGlObjects()
        super.onDetachedFromWindow()
    }

    // Both `early` (non-upload queueEvent calls) and scene uploads share `restore`'s single lock, eliminating lock-order inversion.
    override fun queueEvent(r: Runnable) {
        if (restore.enqueueOrDefer(r)) super.queueEvent(r)
    }

    init {
        renderer.onCreated = {
            val (withFresh, snap, xs) = restore.onGlCreated()
            snap.replay(
                load = { ch, fr, fam -> renderer.load(ch, fr, fam) },
                slab = { e, col -> renderer.slab(e, col) },
                mesh = { m -> renderer.mesh(m) },
                partsReset = { renderer.partsReset() },
                partAdd = { g -> renderer.partAdd(g) },
                highlightAll = { ps -> renderer.highlightAll(ps) },
                highlight = { c, p -> renderer.highlight(c, p) },
                withFresh = withFresh,
            )
            xs.forEach { it.run() }
            super.requestRender()
        }
        renderer.onFrameDrawn = { fam ->
            if (fam != lastDrawnFam) {
                lastDrawnFam = fam
                post { onDrawn?.invoke(fam) }
            }
        }
        setEGLContextClientVersion(3)
        setEGLConfigChooser(8, 8, 8, 8, 0, 0)
        preserveEGLContextOnPause = false
        isFocusable = true; isFocusableInTouchMode = true
        contentDescription = Msg.android_viewer_a11y
        setRenderer(renderer)
        renderMode = RENDERMODE_WHEN_DIRTY
        // frames only while a part is fading in
        renderer.onFade = { super.requestRender() }
    }

    private val three get() = renderer.three

    override fun requestRender() {
        super.requestRender()
        hand?.let { it.camera++ }
        if (three) onOrbitBasisChanged(renderer.orbit)
        if (onFiner != null) { removeCallbacks(rested); postDelayed(rested, 300) }
    }

    /** Compute the fitted home ISO Orbit for either a PCB 3D board or a standalone SolidCraft/Mech mesh. */
    private fun computeHomeOrbit(): Orbit? {
        if (width <= 0 || height <= 0) return null
        val o = renderer.orbit
        val half = tan(o.fov * Math.PI.toFloat() / 360f)
        val aspectMin = min(width.toFloat() / max(height, 1), 1f)
        val pad = if (width > height) 1.42f else 1.12f
        if (box.size >= 4) {
            val e = if (edge.size == 4) edge else box
            val cx = (e[0] + e[2]) / 2f
            val cy = (e[1] + e[3]) / 2f
            val reach = hypot(max(abs(box[0] - cx), abs(box[2] - cx)), max(abs(box[1] - cy), abs(box[3] - cy)))
            val d = max(reach / (half * aspectMin) * pad, 2_000f)
            return Orbit(floatArrayOf(cx, -cy, renderer.thick / 2f), dist = d, fov = o.fov, home = d, orthographic = o.orthographic).preset(ViewPreset.ISO)
        }
        val b = shownMesh?.mesh?.box
        if (b != null && b.size == 6) {
            val diag = sqrt((b[3] - b[0]) * (b[3] - b[0]) + (b[4] - b[1]) * (b[4] - b[1]) + (b[5] - b[2]) * (b[5] - b[2]))
            val d = max(diag / 2f / (half * aspectMin) * pad, 2_000f)
            return Orbit(floatArrayOf((b[0] + b[3]) / 2f, -(b[1] + b[4]) / 2f, (b[2] + b[5]) / 2f),
                dist = d, fov = o.fov, home = d, orthographic = o.orthographic).preset(ViewPreset.ISO)
        }
        return null
    }

    private fun startOrbitAnim(target: Orbit, preset: ViewPreset?, animated: Boolean) {
        orbitVelX = 0f; orbitVelY = 0f
        setActivePreset(preset)
        if (!animated || !android.animation.ValueAnimator.areAnimatorsEnabled()) {
            orbitAnim = null
            renderer.orbit = target
            requestRender()
            return
        }
        orbitAnim = OrbitAnim(renderer.orbit.copy(), target, System.nanoTime())
        run()
        requestRender()
    }

    fun applyPreset(preset: ViewPreset, animated: Boolean = true) {
        if (!three) return
        val base = if (fitted) renderer.orbit.copy() else (computeHomeOrbit() ?: renderer.orbit.copy())
        val target = base.copy().preset(preset, resetDist = preset == ViewPreset.ISO)
        fitted = true
        startOrbitAnim(target, preset, animated)
    }

    fun fitAnimated(animated: Boolean = true) {
        if (!three) { refit(); return }
        val target = computeHomeOrbit() ?: return
        fitted = true
        startOrbitAnim(target, ViewPreset.ISO, animated)
    }

    fun setOrthographic(ortho: Boolean) {
        if (renderer.orbit.orthographic == ortho) return
        renderer.orbit = renderer.orbit.copy().also { it.orthographic = ortho }
        orbitAnim = orbitAnim?.let { OrbitAnim(it.from.copy().also { o -> o.orthographic = ortho }, it.to.copy().also { o -> o.orthographic = ortho }, it.startNs, it.durationNs) }
        requestRender()
    }

    fun setShadingMode(mode: ShadingMode) {
        if (renderer.shadingMode == mode) return
        renderer.shadingMode = mode
        requestRender()
    }

    fun setHiddenBodies(hidden: Set<Int>) {
        if (renderer.hiddenBodies == hidden) return
        renderer.hiddenBodies = hidden
        requestRender()
    }

    // the zoom that shows the whole box, and the range around it (pixels)
    private val fit: Float
        get() = if (box.size < 4 || width == 0) renderer.scale
        else margin * min(width / max(box[2] - box[0], 1f), height / max(box[3] - box[1], 1f))

    fun refit() {
        if (box.size < 4 || width == 0) return
        val s = fit
        renderer.scale = s
        renderer.offX = width / 2f - (box[0] + box[2]) / 2 * s
        renderer.offY = height / 2f - (box[1] + box[3]) / 2 * s
        val o = renderer.orbit
        val e = if (edge.size == 4) edge else box
        val cx = (e[0] + e[2]) / 2
        val cy = (e[1] + e[3]) / 2
        // far enough to show the whole box round the pivot
        val reach = hypot(max(abs(box[0] - cx), abs(box[2] - cx)), max(abs(box[1] - cy), abs(box[3] - cy)))
        // the narrower of the two fields of view takes the whole board
        val half = tan(o.fov * Math.PI.toFloat() / 360f)
        val pad = if (width > height) 1.42f else 1.12f
        val d = max(reach / (half * min(width.toFloat() / max(height, 1), 1f)) * pad, 2_000f)
        renderer.orbit = Orbit(floatArrayOf(cx, -cy, renderer.thick / 2),
            dist = d, fov = o.fov, home = d, orthographic = o.orthographic).preset(ViewPreset.ISO)
        setActivePreset(ViewPreset.ISO)
        fitted = true
        requestRender()
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        super.onSizeChanged(w, h, ow, oh)
        val b = shownMesh?.mesh?.box
        if (!fitted) { if (box.size < 4 && b != null && b.size == 6) fitSolid(b) else refit() }
        // a board still as it was fitted stays fitted in the new room (a panel opening under it, the keyboard): what a row lights is then on show, not under the panel
        else if (atFit(ow, oh)) refit()
        else if (three && ow > 0 && oh > 0 && w > 0 && h > 0 && (w > h) != (ow > oh)) {
            // Preserve unobstructed hero framing when rotating between Portrait and Landscape
            val oldPad = if (ow > oh) 1.42f else 1.12f
            val newPad = if (w > h) 1.42f else 1.12f
            val oldMin = min(ow.toFloat() / max(oh, 1), 1f)
            val newMin = min(w.toFloat() / max(h, 1), 1f)
            val ratio = (oldMin / max(newMin, 1e-3f)) * (newPad / oldPad)
            renderer.orbit = renderer.orbit.copy().also {
                it.dist *= ratio
                if (it.home > 0f) it.home *= ratio
            }
            requestRender()
        }
        putBack()
        restorePose()
        centreFocus()
        hand?.resized()
    }
    /** Whether the flat view is still the fit of a `w` by `h` view: nobody panned or zoomed it since. */
    private fun atFit(w: Int, h: Int): Boolean {
        if (three || box.size < 4 || w <= 0 || h <= 0) return false
        val s = margin * min(w / max(box[2] - box[0], 1f), h / max(box[3] - box[1], 1f))
        return abs(renderer.scale - s) <= s * 1e-3f && abs(renderer.offX - (w / 2f - (box[0] + box[2]) / 2 * s)) < 1f && abs(renderer.offY - (h / 2f - (box[1] + box[3]) / 2 * s)) < 1f
    }

    /** Sets the clear color before the first plot frame arrives so the surface matches the theme background instead of flashing black. */
    fun defaultBg(bg: Int) {
        if (shown != null) return
        val r = ((bg shr 16) and 255) / 255f
        val g = ((bg shr 8) and 255) / 255f
        val b = (bg and 255) / 255f
        if (renderer.bg[0] == r && renderer.bg[1] == g && renderer.bg[2] == b) return
        renderer.bg = floatArrayOf(r, g, b)
        requestRender()
    }

    /** The 3D background (ViewerBg.resolve's top and bottom); a change redraws. */
    fun backdrop(g: Pair<Int, Int>) {
        val f = ViewerBg.floats(g)
        if (renderer.grad?.contentEquals(f) == true) return
        renderer.grad = f
        requestRender()
    }

    fun setThree(on: Boolean) {
        if (renderer.three == on) return
        if (on) stopMoving2D()
        renderer.three = on
        if (!fitted) refit()
    }

    fun show(f: PlotFrame, bg: Int, slab: Int, look: IntArray) {
        if (f === shown && look.contentEquals(renderer.look)) return
        shown = f
        chunks = f.chunks
        renderer.bg = floatArrayOf(((bg shr 16) and 255) / 255f, ((bg shr 8) and 255) / 255f, (bg and 255) / 255f)
        renderer.look = look
        renderer.thick = if (f.thick > 0) f.thick else 1600f
        val e = if (f.edge.size == 4 && f.edge[0] <= f.edge[2]) f.edge else f.box
        restore.updateAndQueue(
            mutate = { restore.setFrameUnsafe(f, slab) },
            upload = { renderer.load(f.chunks, f.fresh, f.fam); renderer.slab(e, slab) },
            enqueue = { super.queueEvent(it) },
        )
        // a new source (board to schematic, another sheet) fits anew; another
        // version of the same file keeps the view where the user left it
        val first = box.isEmpty() || !fitted || f.fam != shownFam
        shownFam = f.fam
        box = f.box
        edge = e
        if (first) { fitted = false; refit() }
        restorePose()
        val animate = f.fresh.isNotEmpty() && android.animation.ValueAnimator.areAnimatorsEnabled()
        fadeFrom = if (animate) f.at else 0
        renderer.fade = if (animate) 0f else 1f
        run()
        requestRender()
    }

    private var shownParts = 0
    private var shownGen = -1
    private var shownPartsKey = ""
    /** The parts held for the model on show: a new generation starts them again, within one the new groups are appended (never the board's buffer). */
    fun parts(p: PartsFrame?) {
        if (p == null) {
            if (shownGen != -1) {
                shownGen = -1; shownParts = 0
                restore.updateAndQueue(
                    mutate = { restore.setPartsUnsafe(emptyList()) },
                    upload = { renderer.partsReset() },
                    enqueue = { super.queueEvent(it) },
                )
                requestRender()
            }
            return
        }
        val reset = p.gen != shownGen || p.key != shownPartsKey || p.groups.size < shownParts
        if (reset) {
            shownGen = p.gen; shownPartsKey = p.key; shownParts = 0
        }
        if (p.groups.size == shownParts && !reset) return
        val add = p.groups.subList(shownParts, p.groups.size).toList()
        val all = p.groups.toList()
        shownParts = p.groups.size
        restore.updateAndQueue(
            mutate = { restore.setPartsUnsafe(all) },
            upload = {
                if (reset) renderer.partsReset()
                for (g in add) renderer.partAdd(g)
            },
            enqueue = { super.queueEvent(it) },
        )
        requestRender()
    }

    fun mesh(m: MeshFrame?) {
        if (m == null || m === shownMesh) return
        val sameGeometry = m.mesh === shownMesh?.mesh
        shownMesh = m
        if (sameGeometry) return
        restore.updateAndQueue(
            mutate = { restore.setMeshUnsafe(m.mesh) },
            upload = { renderer.mesh(m.mesh) },
            enqueue = { super.queueEvent(it) },
        )
        // a part alone (no board plot under it) is fitted by its own box
        val b = m.mesh?.box
        if (!fitted && box.size < 4 && b != null && b.size == 6 && width > 0) fitSolid(b)
        restorePose()
        requestRender()
    }

    // the camera round a model's 3D box (x0 y0 z0 x1 y1 z1, the mesh's own
    // axes; the pivot's y is flipped, as refit's is)
    private fun fitSolid(b: FloatArray) {
        val o = renderer.orbit
        val diag = sqrt((b[3] - b[0]) * (b[3] - b[0]) + (b[4] - b[1]) * (b[4] - b[1]) + (b[5] - b[2]) * (b[5] - b[2]))
        val half = tan(o.fov * Math.PI.toFloat() / 360f)
        val pad = if (width > height) 1.42f else 1.12f
        val d = max(diag / 2f / (half * min(width.toFloat() / max(height, 1), 1f)) * pad, 2_000f)
        renderer.orbit = Orbit(floatArrayOf((b[0] + b[3]) / 2f, -(b[1] + b[4]) / 2f, (b[2] + b[5]) / 2f),
            dist = d, fov = o.fov, home = d, orthographic = o.orthographic).preset(ViewPreset.ISO)
        setActivePreset(ViewPreset.ISO)
        fitted = true
    }

    // the cross-probe's pieces ("chunk,info" each), drawn bright; the empty list clears them (back to the picked piece, if any)
    private var lit = emptyList<String>()
    fun markAll(ps: List<String>) {
        if (ps == lit) return
        lit = ps
        if (ps.isEmpty()) { restore.setLit(emptyList()); val p = picked; picked = "\u0001"; mark(p); return }
        val found = ps.mapNotNull { k -> val x = k.split(",").mapNotNull { it.toIntOrNull() }; val c = if (x.size == 2) chunks.getOrNull(x[0]) else null; c?.pieces?.firstOrNull { it.info == x[1] }?.let { c to it } }
        picked = ""
        restore.updateAndQueue(
            mutate = { restore.setLitUnsafe(ps) },
            upload = { renderer.highlightAll(found) },
            enqueue = { super.queueEvent(it) },
        )
        requestRender()
    }
    // a BOM row's parts ("chunk,info" each): the flat view centres on them at a zoom where they read; held through a resize (the keyboard
    // going down, a panel) until a finger moves the view
    private var goneTo = -1
    private var focusBox: FloatArray? = null
    fun goTo(n: Int, ps: List<String>) {
        if (n == goneTo) return
        goneTo = n
        val bs = ps.mapNotNull { k -> val x = k.split(",").mapNotNull { it.toIntOrNull() }; val c = if (x.size == 2) chunks.getOrNull(x[0]) else null; c?.pieces?.firstOrNull { it.info == x[1] }?.box }
        focusBox = if (three || bs.isEmpty()) null else floatArrayOf(bs.minOf { it[0] }, bs.minOf { it[1] }, bs.maxOf { it[2] }, bs.maxOf { it[3] })
        centreFocus()
    }
    // the pixels at the view's foot a panel covers (the BOM over the drawing's lower part): the parts are centred in the rest
    private var covered = 0
    fun cover(px: Int) { if (px == covered) return; covered = px; centreFocus() }
    private fun centreFocus() {
        val b = focusBox ?: return
        if (three || width <= 0 || box.size < 4) return
        val h = (height - covered).coerceAtLeast(height / 4)
        val f = fit
        // the parts take about a quarter of the room in view, never less zoomed than the whole board nor past the closest zoom
        val s = min(max(0.25f * min(width / max(b[2] - b[0], 1f), h / max(b[3] - b[1], 1f)), f), max(zmax, f))
        renderer.scale = s
        renderer.offX = width / 2f - (b[0] + b[2]) / 2 * s
        renderer.offY = h / 2f - (b[1] + b[3]) / 2 * s
        fitted = true; pendingPose = null; flingX = 0f; flingY = 0f
        requestRender()
    }

    // the picked piece ("chunk,info" of the held chunks), drawn bright
    fun mark(p: String) {
        if (p == picked) return
        picked = p
        val ps = p.split(",").mapNotNull { it.toIntOrNull() }
        val c = if (ps.size == 2) chunks.getOrNull(ps[0]) else null
        val piece = c?.pieces?.firstOrNull { it.info == ps[1] }
        restore.updateAndQueue(
            mutate = { restore.setPickedUnsafe(p) },
            upload = { renderer.highlight(c, piece) },
            enqueue = { super.queueEvent(it) },
        )
        requestRender()
    }

    private fun zoom(by: Float, x: Float, y: Float) {
        if (three) {
            // toward the point under the fingers
            val o = renderer.orbit
            val s = o.unit(height)
            renderer.orbit = o.copy().zoom(by, (x - width / 2f) * s, (height / 2f - y) * s)
            return
        }
        val s0 = renderer.scale.toDouble()
        val maxZoom = max(zmax.toDouble(), max(2.0, fit.toDouble() * 200.0))
        val s = min(max(s0 * by.toDouble(), (fit * zmin).toDouble()), maxZoom)
        val k = s / s0
        renderer.offX = (x.toDouble() - (x.toDouble() - renderer.offX.toDouble()) * k).toFloat()
        renderer.offY = (y.toDouble() - (y.toDouble() - renderer.offY.toDouble()) * k).toFloat()
        renderer.scale = s.toFloat()
    }

    // ---- marks over the view (MarkLayer.kt)
    internal var hand: MarkHand? = null
    val dp: Float get() = density
    private var handed = false
    private var two = false
    private var midX = 0f
    private var midY = 0f

    /** The view as a mark about `anchor` sees it, in dp: of a plot the camera itself; of a model a plane through that place, facing the reader. */
    fun lens(anchor: List<Float>?): MarkView? {
        if (width <= 0 || height <= 0) return null
        val w = width / density; val h = height / density
        if (!three) return if (renderer.scale <= 0f) null else MarkView(w, h, renderer.offX / density, renderer.offY / density, renderer.scale / density)
        val a = anchor ?: return null
        val o = renderer.orbit; val eye = o.eye()
        val depth = (a[0] - eye[0]) * o.f[0] + (-a[1] - eye[1]) * o.f[1] + (a[2] - eye[2]) * o.f[2] // (the model's y runs the other way: Orbit.mvp)
        if (!o.orthographic && depth <= 1f) return null
        val q = FloatArray(4)
        Matrix.multiplyMV(q, 0, o.mvp(width.toFloat() / height), 0, floatArrayOf(a[0], a[1], a[2], 1f), 0)
        if (q[3] == 0f) return null
        val unit = o.unit(height) * density * if (o.orthographic) 1f else depth / o.dist
        return MarkView(w, h, (q[0] / q[3] + 1) / 2 * w, (1 - q[1] / q[3]) / 2 * h, 1 / unit)
    }
    /** The place on the model under a finger (dp); beside the model, in the plane the camera turns about. Null on a plot. */
    fun place(p: Pt): List<Float>? {
        if (!three || width <= 0 || height <= 0) return null
        val inv = FloatArray(16); val o = renderer.orbit
        if (!Matrix.invertM(inv, 0, o.mvp(width.toFloat() / height), 0)) return null
        fun at(z: Float): FloatArray {
            val q = FloatArray(4)
            Matrix.multiplyMV(q, 0, inv, 0, floatArrayOf(p.x * density / width * 2 - 1, 1 - p.y * density / height * 2, z, 1f), 0)
            return floatArrayOf(q[0] / q[3], q[1] / q[3], q[2] / q[3])
        }
        val a = at(-1f); val b = at(1f); val d = FloatArray(3) { b[it] - a[it] }
        val l = kotlin.math.sqrt(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]); for (i in 0..2) d[i] /= l
        val m = shownMesh?.mesh
        val t = m?.let { MeshRay.hit(it.verts, a, d, it.bodies.filter { b -> b.id in renderer.hiddenBodies }.map { b -> b.vertStart until b.vertStart + b.vertCount }) } ?: run {
            val side = d[0] * o.f[0] - d[1] * o.f[1] + d[2] * o.f[2]; val g = o.target().also { it[1] = -it[1] }
            if (kotlin.math.abs(side) < 1e-6f) return g.toList()
            ((g[0] - a[0]) * o.f[0] - (g[1] - a[1]) * o.f[1] + (g[2] - a[2]) * o.f[2]) / side
        }
        return List(3) { a[it] + d[it] * t }
    }
    /** A mark put down: on a model it belongs to what is under its point or its middle. */
    fun settled(m: DesignMark): DesignMark {
        if (!three) return m
        val old = lens(m.anchor) ?: return m
        val at = place(MarkTouch.about(m, old)) ?: return m
        return MarkTouch.anchored(m, old, at, lens(at) ?: return m)
    }
    /** Above the keyboard while its words are typed. */
    fun reveal(r: MarkRect) {
        if (kept.let { it == null || it.until > 0 }) kept = Kept(width, height, renderer.offX, renderer.offY, renderer.scale, renderer.orbit.copy())
        val h = height / density; val top = 64f // (under the page's own buttons)
        val by = (if (r.t < top) top - r.t else if (r.b > h * 0.62f) max(h * 0.3f - (r.t + r.b) / 2, top - r.t) else return) * density
        slide(by)
    }
    /** The words are written: the view goes back to what it was before them, and once more when the keyboard has given back the room it took. */
    fun unreveal() { kept?.let { it.until = android.os.SystemClock.uptimeMillis() + 2000; putBack() } }
    private class Kept(val w: Int, val h: Int, val x: Float, val y: Float, val scale: Float, val orbit: Orbit) { var until = 0L }
    private var kept: Kept? = null
    private fun putBack() {
        val k = kept ?: return
        if (k.until == 0L) return
        if (android.os.SystemClock.uptimeMillis() > k.until) { kept = null; return }
        renderer.offX = k.x; renderer.offY = k.y; renderer.scale = k.scale; renderer.orbit = k.orbit.copy()
        if (width == k.w && height == k.h) kept = null
        requestRender()
    }
    private fun slide(by: Float) {
        if (three) renderer.orbit = renderer.orbit.copy().let { it.pan(0f, by, it.unit(height)) } else renderer.offY += by
        requestRender()
    }
    /** The finger is the marks' until a second one comes: then both are the camera's, and the one left at the end does nothing. */
    private fun handTouch(e: MotionEvent): Boolean {
        val h = hand ?: return false; val act = e.actionMasked
        fun at(i: Int) = Pt(e.getX(i) / density, e.getY(i) / density)
        if (act == MotionEvent.ACTION_DOWN) { handed = h.down(at(0)); two = false }
        if (!handed) return false
        when (act) {
            MotionEvent.ACTION_DOWN -> {
                requestFocus(); parent?.requestDisallowInterceptTouchEvent(true)
                flingX = 0f; flingY = 0f; orbitVelX = 0f; orbitVelY = 0f; orbitAnim = null
                if (three) touch3(e, act) else scaler.onTouchEvent(e)
            }
            MotionEvent.ACTION_MOVE -> if (!two) {
                h.move((0 until e.historySize).map { Pt(e.getHistoricalX(0, it) / density, e.getHistoricalY(0, it) / density) } + at(0))
            } else if (e.pointerCount >= 2) {
                if (three) touch3(e, act) else {
                    val x = (e.getX(0) + e.getX(1)) / 2; val y = (e.getY(0) + e.getY(1)) / 2
                    moving2D(); renderer.offX += x - midX; renderer.offY += y - midY; midX = x; midY = y
                    scaler.onTouchEvent(e); requestRender()
                }
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!two) h.cancel()
                two = true; midX = (e.getX(0) + e.getX(1)) / 2; midY = (e.getY(0) + e.getY(1)) / 2
                if (three) touch3(e, act) else scaler.onTouchEvent(e)
            }
            MotionEvent.ACTION_POINTER_UP -> {
                val left = (0 until e.pointerCount).filter { it != e.actionIndex }
                if (left.size >= 2) { midX = (e.getX(left[0]) + e.getX(left[1])) / 2; midY = (e.getY(left[0]) + e.getY(left[1])) / 2 }
                if (three) touch3(e, act) else scaler.onTouchEvent(e)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (!two) { if (act == MotionEvent.ACTION_UP) h.up(at(0)) else h.cancel() }
                if (three) touch3(e, MotionEvent.ACTION_CANCEL) else scaler.onTouchEvent(e)
                parent?.requestDisallowInterceptTouchEvent(false); handed = false
            }
        }
        return true
    }

    // where on the board a point of the view lands (micrometres), and on
    // which face's layers in 3D (the face toward the viewer)
    private fun board(px: Float, py: Float): Pair<FloatArray, IntArray?>? {
        if (!three) return floatArrayOf((px - renderer.offX) / renderer.scale, (py - renderer.offY) / renderer.scale) to null
        val m = renderer.orbit.mvp(width.toFloat() / max(height, 1))
        val inv = FloatArray(16)
        if (!Matrix.invertM(inv, 0, m, 0)) return null
        val nx = px / width * 2 - 1
        val ny = 1 - py / height * 2
        fun at(z: Float): FloatArray {
            val q = FloatArray(4)
            Matrix.multiplyMV(q, 0, inv, 0, floatArrayOf(nx, ny, z, 1f), 0)
            return floatArrayOf(q[0] / q[3], q[1] / q[3], q[2] / q[3])
        }
        val a = at(-1f)
        val b = at(1f)
        val above = renderer.orbit.eye()[2] > renderer.thick / 2
        val z = if (above) renderer.thick + 40 else -40f
        if (kotlin.math.abs(b[2] - a[2]) < 1e-6f) return null
        val t = (z - a[2]) / (b[2] - a[2])
        if (t <= 0) return null
        return floatArrayOf(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t) to (if (above) renderer.top else renderer.bottom)
    }

    // A single-sample coverage pass skips the full-screen MSAA resolve for each
    // layer while moving. One trailing redraw restores the fine edges even if
    // the fingers pause without lifting. No continuous render loop.
    private val settle2D: Runnable = Runnable {
        if (ticking && hypot(flingX, flingY) > 8f) {
            moving2D()
            return@Runnable
        }
        renderer.moving2D = false
        requestRender()
    }

    private fun moving2D() {
        renderer.moving2D = true
        removeCallbacks(settle2D)
        postDelayed(settle2D, 100L)
    }

    private fun stopMoving2D() {
        removeCallbacks(settle2D)
        flingX = 0f
        flingY = 0f
        renderer.moving2D = false
    }

    // what lies under a point, for to pick from (View.pick)
    fun pick(px: Float, py: Float) {
        if (hand?.tapped(Pt(px / density, py / density)) == true) return
        val (q, face) = board(px, py) ?: run { onPick(null); return }
        // a sheet symbol opens that sheet (the smallest when they nest), only once the sheet's frame is shown
        if (!three && shown != null && shown!!.none.isEmpty()) {
            pickSheetHit(sheetHits, q[0], q[1])?.let { id ->
                onSheet(id)
                return
            }
        }
        // the finger's reach, in micrometres
        val tol = if (three) tap * density * renderer.orbit.unit(height)
        else tap * density / renderer.scale
        onPick(plotPick(chunks, q[0], q[1], tol, face, renderer::shown))
    }

    private val scaler = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScaleBegin(d: ScaleGestureDetector): Boolean {
            if (!three) {
                flingX = 0f
                flingY = 0f
            }
            return true
        }

        override fun onScale(d: ScaleGestureDetector): Boolean {
            if (!three) moving2D()
            zoom(d.scaleFactor, d.focusX, d.focusY)
            requestRender()
            return true
        }
    })

    private val gestures = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent): Boolean {
            tapDownEpoch = sourceEpoch
            flingX = 0f
            flingY = 0f
            return true
        }

        override fun onScroll(a: MotionEvent?, b: MotionEvent, dx: Float, dy: Float): Boolean {
            if (three) {
                // one finger turns the model under it, two move it with them
                val o = renderer.orbit.copy()
                renderer.orbit = if (b.pointerCount >= 2) o.pan(-dx, -dy, o.unit(height)) else o.spin(-dx / density, -dy / density, 0.008f)
            } else {
                moving2D()
                renderer.offX -= dx
                renderer.offY -= dy
            }
            requestRender()
            return true
        }

        override fun onFling(a: MotionEvent?, b: MotionEvent, vx: Float, vy: Float): Boolean {
            if (three) return false
            moving2D()
            flingX = vx
            flingY = vy
            run()
            return true
        }

        override fun onLongPress(e: MotionEvent) {
            if (three || renderer.scale <= 0f) return
            if (AppSettings.haptics) performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
        }

        override fun onSingleTapConfirmed(e: MotionEvent): Boolean {
            if (tapDownEpoch != sourceEpoch) return true
            pick(e.x, e.y)
            return true
        }

        override fun onDoubleTap(e: MotionEvent): Boolean {
            if (tapDownEpoch != sourceEpoch) return true
            if (!three && shown != null && shown!!.none.isEmpty()) {
                board(e.x, e.y)?.let { (q, _) -> pickSheetHit(sheetHits, q[0], q[1]) }?.let { id ->
                    onSheet(id)
                    return true
                }
            }
            if (three || renderer.scale > fit * 1.5f) refit() else zoom(3f, e.x, e.y)
            requestRender()
            return true
        }
    })

    override fun onKeyDown(keyCode: Int, event: android.view.KeyEvent): Boolean {
        val delta = when (keyCode) {
            android.view.KeyEvent.KEYCODE_DPAD_LEFT -> -12f to 0f
            android.view.KeyEvent.KEYCODE_DPAD_RIGHT -> 12f to 0f
            android.view.KeyEvent.KEYCODE_DPAD_UP -> 0f to -12f
            android.view.KeyEvent.KEYCODE_DPAD_DOWN -> 0f to 12f
            else -> null
        }
        if (delta != null) {
            if (three) renderer.orbit = renderer.orbit.copy().let {
                if (event.isShiftPressed) it.pan(delta.first, delta.second, it.unit(height)) else it.spin(delta.first, delta.second, .008f)
            } else { renderer.offX += delta.first; renderer.offY += delta.second }
        } else when (keyCode) {
            android.view.KeyEvent.KEYCODE_PLUS, android.view.KeyEvent.KEYCODE_EQUALS -> zoom(1.15f, width / 2f, height / 2f)
            android.view.KeyEvent.KEYCODE_MINUS -> zoom(1 / 1.15f, width / 2f, height / 2f)
            android.view.KeyEvent.KEYCODE_F, android.view.KeyEvent.KEYCODE_MOVE_HOME -> {
                if (three) fitAnimated(animated = true) else refit()
            }
            else -> return super.onKeyDown(keyCode, event)
        }
        requestRender(); return true
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (handTouch(e)) return true
        val act = e.actionMasked
        if (act == MotionEvent.ACTION_DOWN) {
            requestFocus()
            focusBox = null
            if (three) parent?.requestDisallowInterceptTouchEvent(true)
        } else if (act == MotionEvent.ACTION_UP || act == MotionEvent.ACTION_CANCEL) {
            if (three) parent?.requestDisallowInterceptTouchEvent(false)
        }
        if (three) return touch3(e, act)
        scaler.onTouchEvent(e)
        gestures.onTouchEvent(e)
        return true
    }
    private fun touch3(e: MotionEvent, act: Int): Boolean {
            val mapped = when (act) {
                MotionEvent.ACTION_DOWN -> TouchCameraController.Action.DOWN
                MotionEvent.ACTION_POINTER_DOWN -> TouchCameraController.Action.POINTER_DOWN
                MotionEvent.ACTION_MOVE -> TouchCameraController.Action.MOVE
                MotionEvent.ACTION_POINTER_UP -> TouchCameraController.Action.POINTER_UP
                MotionEvent.ACTION_UP -> TouchCameraController.Action.UP
                MotionEvent.ACTION_CANCEL -> TouchCameraController.Action.CANCEL
                else -> return true
            }
            val ptrs = ArrayList<TouchCameraController.Pointer>(e.pointerCount)
            for (i in 0 until e.pointerCount) ptrs.add(TouchCameraController.Pointer(e.getPointerId(i), e.getX(i), e.getY(i)))
            val actionPid = if (act == MotionEvent.ACTION_POINTER_UP || act == MotionEvent.ACTION_POINTER_DOWN) e.getPointerId(e.actionIndex) else -1
            val nextOrbit = renderer.orbit.copy()
            val out = touch3d.onEvent(mapped, ptrs, actionPid, System.nanoTime(), nextOrbit, width, height)
            if (BuildConfig.DEBUG && (mapped == TouchCameraController.Action.POINTER_DOWN || mapped == TouchCameraController.Action.POINTER_UP || (mapped == TouchCameraController.Action.MOVE && ptrs.size >= 2))) {
                android.util.Log.i("bp3dcam", "act=$mapped ptrs=${ptrs.size} mode=${touch3d.mode} changed=${out.orbitChanged} dist=%.1f sx=%.1f sy=%.1f f=(%.5f,%.5f,%.5f)".format(
                    nextOrbit.dist, nextOrbit.sx, nextOrbit.sy, nextOrbit.f[0], nextOrbit.f[1], nextOrbit.f[2]))
            }
            if (out.cancelInertiaAndAnim) {
                cancelPendingPick()
                orbitAnim = null
                orbitVelX = 0f
                orbitVelY = 0f
            }
            if (out.orbitChanged) {
                cancelPendingPick()
                renderer.orbit = nextOrbit
                setActivePreset(null)
                requestRender()
            }
            if (out.doubleTap) {
                cancelPendingPick()
                fitAnimated(animated = true)
            } else if (out.singleTap != null) {
                // Defer single-tap pick past the double-tap window so double-tap Fit never triggers a stray PCB pick.
                cancelPendingPick()
                val (px, py) = out.singleTap
                val r = Runnable { pendingPick = null; pick(px, py) }
                pendingPick = r
                postDelayed(r, 260L)
            } else if (hypot(out.startInertiaX, out.startInertiaY) > 40f && android.animation.ValueAnimator.areAnimatorsEnabled()) {
                orbitVelX = out.startInertiaX.coerceIn(-4000f, 4000f)
                orbitVelY = out.startInertiaY.coerceIn(-4000f, 4000f)
                run()
            }
            return true
    }

    private val frame = object : Choreographer.FrameCallback {
        override fun doFrame(now: Long) {
            val dt = if (last == 0L) 0f else ((now - last) / 1e9f).coerceIn(0f, 0.05f)
            last = now
            var busy = false
            if (fadeFrom != 0L) {
                val f = min(1f, (System.currentTimeMillis() - fadeFrom) / fadeMs)
                renderer.fade = f
                if (f >= 1f) fadeFrom = 0 else busy = true
            }
            val anim = orbitAnim
            if (anim != null) {
                val (o, done) = anim.sample(now)
                renderer.orbit = o
                if (done) orbitAnim = null else busy = true
            } else if (three && android.animation.ValueAnimator.areAnimatorsEnabled() && hypot(orbitVelX, orbitVelY) > 6f) {
                if (dt > 0f) {
                    renderer.orbit = renderer.orbit.copy().spin(orbitVelX * dt / density, orbitVelY * dt / density, 0.008f)
                    val k = exp(-6.5f * dt)
                    orbitVelX *= k
                    orbitVelY *= k
                }
                busy = true
            } else {
                orbitVelX = 0f
                orbitVelY = 0f
            }
            if (!three && android.animation.ValueAnimator.areAnimatorsEnabled() && hypot(flingX, flingY) > 8f) {
                moving2D()
                renderer.offX += flingX * dt
                renderer.offY += flingY * dt
                val k = exp(-5.5f * dt)
                flingX *= k
                flingY *= k
                busy = true
            } else {
                flingX = 0f
                flingY = 0f
            }
            requestRender()
            if (busy) Choreographer.getInstance().postFrameCallback(this) else ticking = false
        }
    }

    // frames by themselves only while a fade or a fling runs
    private fun run() {
        if (ticking) return
        ticking = true
        last = 0L
        Choreographer.getInstance().postFrameCallback(frame)
    }
}

/** Holds uploaded scene state, deferred non-upload runnables, and GL readiness under one lock. */
internal class GlRestoreState {
    private var glReady = false
    private var createdOnce = false
    private var needsRestore = false
    private val early = ArrayList<Runnable>()
    private var frame: PlotFrame? = null
    private var slabColor: Int = 0
    private var mesh: PlotMesh? = null
    private var parts: List<PartGroup> = emptyList()
    private var lit: List<String> = emptyList()
    private var picked: String = ""

    internal fun setFrameUnsafe(f: PlotFrame, slab: Int) { frame = f; slabColor = slab }
    internal fun setMeshUnsafe(m: PlotMesh?) { mesh = m }
    internal fun setPartsUnsafe(ps: List<PartGroup>) { parts = ps }
    internal fun setLitUnsafe(ps: List<String>) { lit = ps; if (ps.isNotEmpty()) picked = "" }
    internal fun setPickedUnsafe(p: String) { picked = p }
    internal fun clearUnsafe() { frame = null; slabColor = 0; mesh = null; parts = emptyList(); lit = emptyList(); picked = "" }

    @Synchronized fun setFrame(f: PlotFrame, slab: Int) = setFrameUnsafe(f, slab)
    @Synchronized fun setMesh(m: PlotMesh?) = setMeshUnsafe(m)
    @Synchronized fun setParts(ps: List<PartGroup>) = setPartsUnsafe(ps)
    @Synchronized fun setLit(ps: List<String>) = setLitUnsafe(ps)
    @Synchronized fun setPicked(p: String) = setPickedUnsafe(p)
    @Synchronized fun clear() = clearUnsafe()

    /** Returns true if GL is ready (caller runs `super.queueEvent(r)`), or defers `r` in `early` under the single lock. */
    @Synchronized fun enqueueOrDefer(r: Runnable): Boolean {
        if (glReady) return true
        early.add(r)
        return false
    }

    /** Mutates restore state and, iff GL is currently ready, enqueues the live upload atomically under the same lock as `onGlCreated`. */
    @Synchronized fun updateAndQueue(mutate: () -> Unit, upload: () -> Unit, enqueue: (Runnable) -> Unit) {
        mutate()
        if (glReady) enqueue(Runnable { upload() })
    }

    /** Marks GL ready and returns `(withFresh, snapshot, deferred)` atomically under the single lock. */
    @Synchronized fun onGlCreated(): Triple<Boolean, Snapshot, List<Runnable>> {
        val first = !createdOnce && !needsRestore
        createdOnce = true
        needsRestore = false
        glReady = true
        val xs = early.toList().also { early.clear() }
        return Triple(first, Snapshot(frame, slabColor, mesh, parts, lit, picked), xs)
    }

    /** Marks GL torn down and clears deferred runnables under the single lock; returns whether a live context existed. */
    @Synchronized fun onGlReleased(): Boolean {
        val was = glReady
        if (was || early.isNotEmpty()) needsRestore = true
        glReady = false
        early.clear()
        return was
    }

    class Snapshot(
        val frame: PlotFrame?,
        val slabColor: Int,
        val mesh: PlotMesh?,
        val parts: List<PartGroup>,
        val lit: List<String>,
        val picked: String,
    ) {
        fun replay(
            load: (List<PlotChunk>, Set<Int>, String) -> Unit,
            slab: (FloatArray, Int) -> Unit,
            mesh: (PlotMesh) -> Unit,
            partsReset: () -> Unit,
            partAdd: (PartGroup) -> Unit,
            highlightAll: (List<Pair<PlotChunk, PlotChunk.Piece>>) -> Unit,
            highlight: (PlotChunk?, PlotChunk.Piece?) -> Unit,
            withFresh: Boolean = false,
        ) {
            val f = frame
            if (f != null) {
                val e = if (f.edge.size == 4 && f.edge[0] <= f.edge[2]) f.edge else f.box
                load(f.chunks, if (withFresh) f.fresh else emptySet(), f.fam)
                slab(e, slabColor)
            }
            this.mesh?.let(mesh)
            if (parts.isNotEmpty()) {
                partsReset()
                for (g in parts) partAdd(g)
            }
            val chs = f?.chunks.orEmpty()
            if (lit.isNotEmpty()) {
                val found = lit.mapNotNull { k ->
                    val x = k.split(",").mapNotNull { it.toIntOrNull() }
                    val c = if (x.size == 2) chs.getOrNull(x[0]) else null
                    c?.pieces?.firstOrNull { it.info == x[1] }?.let { c to it }
                }
                highlightAll(found)
            } else if (picked.isNotEmpty()) {
                val ps = picked.split(",").mapNotNull { it.toIntOrNull() }
                val c = if (ps.size == 2) chs.getOrNull(ps[0]) else null
                val piece = c?.pieces?.firstOrNull { it.info == ps[1] }
                highlight(c, piece)
            }
        }
    }

    @Synchronized fun snapshot(): Snapshot = Snapshot(frame, slabColor, mesh, parts, lit, picked)
}

/** True only while waiting for the first GL draw of a 2D file (`fam`); later edits to the same `fam` keep the previous drawing visible. */
internal fun waitingForFirstDraw(three: Boolean, frame: PlotFrame?, drawnFam: String?): Boolean =
    !three && frame != null && frame.none.isEmpty() && drawnFam != frame.fam

/** True when the hub said why a 2D file is not there: the surface still holds the drawing before it (the sheet above), which is covered. */
internal fun coversLastDrawing(three: Boolean, frame: PlotFrame?): Boolean =
    !three && frame != null && frame.none.isNotEmpty() && !frame.badReference
