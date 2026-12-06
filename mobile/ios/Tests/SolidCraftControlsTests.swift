// Unit tests for SolidCraft 3D viewer camera math, multi-touch gesture state machine,
// pole-safe presets, orthographic projection, SLERP transitions, and multi-body splitting.
// Compiled with Plot.swift alone on macOS via swiftc.
import Foundation
import simd

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") {
    if ok { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

func isFiniteVec(_ v: SIMD3<Float>) -> Bool {
    v.x.isFinite && v.y.isFinite && v.z.isFinite
}

func isOrthonormal(_ o: Orbit, eps: Float = 1e-4) -> Bool {
    guard isFiniteVec(o.r), isFiniteVec(o.u), isFiniteVec(o.f) else { return false }
    let lr = abs(simd_length(o.r) - 1) < eps
    let lu = abs(simd_length(o.u) - 1) < eps
    let lf = abs(simd_length(o.f) - 1) < eps
    let ru = abs(simd_dot(o.r, o.u)) < eps
    let rf = abs(simd_dot(o.r, o.f)) < eps
    let uf = abs(simd_dot(o.u, o.f)) < eps
    // Right-handed check: dot(r, cross(u, -f)) == +1
    let det = simd_dot(o.r, simd_cross(o.u, -o.f))
    return lr && lu && lf && ru && rf && uf && abs(det - 1) < eps
}

// 1. Pole-safe camera presets & aim() at ±pi/2
for preset in CameraPreset.allCases {
    var o = Orbit()
    o.applyPreset(preset)
    check(isOrthonormal(o), "preset \(preset.rawValue) orthonormal", (o.r, o.u, o.f))
    check(o.pan == .zero, "preset \(preset.rawValue) resets pan", o.pan)
}
check(CameraPreset.top.opposite == .bottom && CameraPreset.bottom.opposite == .top, "top/bottom flip")
check(CameraPreset.front.opposite == .back && CameraPreset.back.opposite == .front, "front/back flip")
check(CameraPreset.right.opposite == .left && CameraPreset.left.opposite == .right, "right/left flip")
check(CameraPreset.iso.opposite == nil, "iso has no opposite")

for pitch in [Float.pi / 2, -Float.pi / 2, Float.pi / 2 - 1e-6, -Float.pi / 2 + 1e-6] {
    var o = Orbit()
    o.aim(yaw: 0.4, pitch: pitch)
    check(isOrthonormal(o), "aim pole-safe at pitch=\(pitch)", (o.r, o.u, o.f))
}

// Continuous orbit across both poles (no gimbal lock flip or NaN)
do {
    var o = Orbit()
    o.applyPreset(.front)
    for _ in 0..<200 {
        o.spin(SIMD2(0, 12), 0.008)
        check(isOrthonormal(o), "orbit across poles stays orthonormal")
    }
}

// 2. Smooth SLERP transitions converge cleanly and stay orthonormal
do {
    var from = Orbit()
    from.applyPreset(.iso)
    from.dist = 200_000
    from.pan = SIMD2(10_000, -5_000)

    for targetPreset in [CameraPreset.top, .bottom, .front, .back, .right, .left, .iso] {
        var to = from
        to.applyPreset(targetPreset)
        to.dist = 120_000
        let tr = OrbitTransition(from: from, to: to, startTime: 10.0, duration: 0.28)
        for frac in [0.0, 0.25, 0.5, 0.75, 0.99] {
            let (s, done) = tr.sample(at: 10.0 + frac * 0.28)
            check(!done, "transition \(targetPreset.rawValue) not done at \(frac)")
            check(isOrthonormal(s), "transition \(targetPreset.rawValue) orthonormal at \(frac)")
        }
        let (endOrbit, done) = tr.sample(at: 10.28)
        check(done, "transition \(targetPreset.rawValue) done at duration")
        check(simd_distance(endOrbit.f, to.f) < 1e-4 && simd_distance(endOrbit.u, to.u) < 1e-4, "transition \(targetPreset.rawValue) reaches target basis")
        check(abs(endOrbit.dist - to.dist) < 1e-2 && simd_length(endOrbit.pan) < 1e-2, "transition \(targetPreset.rawValue) reaches target dist/pan")
    }
}

// 3. Orthographic vs Perspective consistency (unit(), proj(), zoom(), move())
do {
    var persp = Orbit()
    persp.pivot = SIMD3(10_000, 20_000, 5_000)
    persp.dist = 150_000
    persp.home = 150_000
    persp.applyPreset(.iso)
    persp.ortho = false

    var ortho = persp
    ortho.ortho = true

    let h: Float = 800
    let aspect: Float = 390.0 / 844.0
    check(abs(persp.unit(h) - ortho.unit(h)) < 1e-5, "ortho & persp unit(h) match exactly")

    // Pivot projects to screen center (0, 0) and mid-depth z in [0, 1] in both modes
    let pivotWorld = SIMD4<Float>(persp.pivot.x, -persp.pivot.y, persp.pivot.z, 1)
    let cp = persp.mvp(aspect) * pivotWorld
    let co = ortho.mvp(aspect) * pivotWorld
    check(abs(cp.x / cp.w) < 1e-4 && abs(cp.y / cp.w) < 1e-4, "persp pivot projects to NDC center")
    check(abs(co.x / co.w) < 1e-4 && abs(co.y / co.w) < 1e-4, "ortho pivot projects to NDC center")
    check(co.z / co.w > 0.1 && co.z / co.w < 0.9, "ortho pivot z_ndc safely inside [0,1]", co.z / co.w)

    // Screen-space scale at pivot depth matches between Persp and Ortho
    let offsetPoint = persp.pivot + persp.r * 25_000
    let offsetWorld = SIMD4<Float>(offsetPoint.x, -offsetPoint.y, offsetPoint.z, 1)
    let op = persp.mvp(aspect) * offsetWorld
    let oo = ortho.mvp(aspect) * offsetWorld
    check(abs((op.x / op.w) - (oo.x / oo.w)) < 1e-4, "persp & ortho match screen-space scale at pivot", (op.x / op.w, oo.x / oo.w))

    // Zoom & pan stay finite and consistent in ortho
    ortho.zoom(2.0, SIMD2(5000, -3000))
    ortho.move(SIMD2(20, -15), ortho.unit(h))
    check(ortho.dist.isFinite && abs(ortho.dist - 75_000) < 1.0, "ortho zoom updates dist")
    check(ortho.pan.x.isFinite && ortho.pan.y.isFinite, "ortho move updates pan finitely")
}

// 4. Multi-touch gesture state machine: 2->1 lift-off zero-jump + deliberate re-anchor + inertia
do {
    var eng = OrbitGestureEngine()
    eng.begin(touches: 2)
    check(eng.pan(delta: SIMD2(10, -5), touches: 2, dt: 0.016) == .pan(SIMD2(10, -5)), "2-finger pan emits .pan")
    check(eng.pinch(scale: 1.25, touches: 2) == 1.25, "2-finger pinch returns scale")
    check(eng.pinch(scale: 1.25, touches: 1) == nil, "1-finger pinch ignored")

    // Lift one finger (2 -> 1): UIKit injects huge centroid-jump delta (+120, -90) on transition frame
    let liftAction = eng.pan(delta: SIMD2(120, -90), touches: 1, dt: 0.016)
    check(liftAction == .none, "2->1 lift-off centroid jump discarded", liftAction)

    // Small post-lift jitter (< 6pt deadzone) stays silent
    let jitter1 = eng.pan(delta: SIMD2(3, 2), touches: 1, dt: 0.016)
    check(jitter1 == .none, "post-lift jitter within deadzone ignored", jitter1)

    // Deliberate drag (> 6pt total from re-anchor) smoothly resumes 1-finger orbit with exact excess
    let deliberate = eng.pan(delta: SIMD2(10, 0), touches: 1, dt: 0.016)
    if case .orbit(let d) = deliberate {
        let mag = simd_length(d)
        let expected = simd_length(SIMD2<Float>(13, 2)) - OrbitGestureEngine.reanchorDeadzone
        check(abs(mag - expected) < 1e-3, "deliberate motion after 2->1 emits exact excess without snap", (mag, expected))
    } else {
        check(false, "deliberate motion after 2->1 should emit .orbit", deliberate)
    }

    // Pure 2-finger gesture ending produces zero orbit inertia
    eng.begin(touches: 2)
    _ = eng.pan(delta: SIMD2(20, 0), touches: 2, dt: 0.016)
    let twoFingerCoast = eng.end(velocity: SIMD2(800, 0), reduceMotion: false)
    check(twoFingerCoast == .zero, "2-finger gesture end produces zero orbit inertia", twoFingerCoast)

    // Pure 1-finger orbit flick produces clamped inertia, and respects Reduce Motion
    eng.begin(touches: 1)
    _ = eng.pan(delta: SIMD2(16, 0), touches: 1, dt: 0.016)
    _ = eng.pan(delta: SIMD2(16, 0), touches: 1, dt: 0.016)
    let coast = eng.end(velocity: SIMD2(1000, 0), reduceMotion: false)
    check(simd_length(coast) >= OrbitGestureEngine.minInertiaSpeed && simd_length(coast) <= OrbitGestureEngine.maxInertiaSpeed, "1-finger flick produces bounded inertia", coast)

    eng.begin(touches: 1)
    _ = eng.pan(delta: SIMD2(20, 0), touches: 1, dt: 0.016)
    let reducedCoast = eng.end(velocity: SIMD2(1000, 0), reduceMotion: true)
    check(reducedCoast == .zero, "Reduce Motion suppresses orbit inertia", reducedCoast)

    // Exponential damping converges below stop threshold in < 1.5s (zero idle repaint loop)
    var v = SIMD2<Float>(2400, 0)
    var steps = 0
    while simd_length(v) > OrbitGestureEngine.stopInertiaSpeed && steps < 240 {
        v *= pow(0.002, 1.0 / 60.0)
        steps += 1
    }
    check(simd_length(v) <= OrbitGestureEngine.stopInertiaSpeed && steps < 120, "orbit inertia settles cleanly", (steps, v))
}

// 5. Connected-component body splitting (including two spatially separate SAME-COLOR bodies)
do {
    func boxMesh(origin: SIMD3<Float>, size: SIMD3<Float>, color: UInt32) -> ([Float], [UInt32]) {
        let p: [SIMD3<Float>] = [
            origin + SIMD3(0, 0, 0), origin + SIMD3(size.x, 0, 0),
            origin + SIMD3(size.x, size.y, 0), origin + SIMD3(0, size.y, 0),
            origin + SIMD3(0, 0, size.z), origin + SIMD3(size.x, 0, size.z),
            origin + SIMD3(size.x, size.y, size.z), origin + SIMD3(0, size.y, size.z),
        ]
        let faces = [[0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]]
        var v: [Float] = [], c: [UInt32] = []
        for f in faces {
            let n = simd_normalize(simd_cross(p[f[1]] - p[f[0]], p[f[2]] - p[f[0]]))
            for idx in [0, 1, 2, 0, 2, 3] {
                let q = p[f[idx]]
                v += [q.x, q.y, q.z, n.x, n.y, n.z]
                c.append(color)
            }
        }
        return (v, c)
    }

    // 4 disconnected bodies: Base (slate), Tower (orange), Boss A (blue), Boss B (SAME blue!)
    let b1 = boxMesh(origin: SIMD3(0, 0, 0), size: SIMD3(40_000, 30_000, 5_000), color: 0x526070)
    let b2 = boxMesh(origin: SIMD3(0, 0, 10_000), size: SIMD3(10_000, 10_000, 25_000), color: 0xE07020)
    let b3 = boxMesh(origin: SIMD3(30_000, 20_000, 10_000), size: SIMD3(8_000, 8_000, 12_000), color: 0x3B82F6)
    let b4 = boxMesh(origin: SIMD3(30_000, 0, 10_000), size: SIMD3(8_000, 8_000, 12_000), color: 0x3B82F6)

    let allVerts = b1.0 + b2.0 + b3.0 + b4.0
    let allColors = b1.1 + b2.1 + b3.1 + b4.1
    let (pv, pc, bodies) = PlotMesh.extractBodies(verts: allVerts, colors: allColors)

    check(bodies.count == 4, "4 bodies extracted including 2 same-color bodies", bodies.count)
    let blueBodies = bodies.filter { $0.color == 0x3B82F6 }
    check(blueBodies.count == 2, "two same-color bodies have independent entries", blueBodies.count)
    check(blueBodies[0].id != blueBodies[1].id, "same-color bodies have distinct IDs")
    check(bodies.reduce(0) { $0 + $1.vertexCount } == pc.count, "body vertex ranges cover entire mesh")
    check(pv.count == allVerts.count && pc.count == allColors.count, "packed buffers preserve vertex count")

    // 6. Geometric sharp crease-edge extraction (>30 deg dihedral, zero flat-face diagonals)
    let (edges, bodiesWithEdges) = PlotMesh.extractCreaseEdges(verts: pv, bodies: bodies)
    // Each of the 4 boxes has exactly 12 sharp 90-degree edges -> 48 edges total (no 24 flat diagonals!)
    check(edges.count == 48 * 6, "4 boxes yield exact 48 sharp crease edges (zero flat diagonals)", edges.count / 6)
    check(bodiesWithEdges.count == 4 && bodiesWithEdges.allSatisfy { $0.edgeCount == 12 }, "each box body owns exactly 12 crease edges", bodiesWithEdges.map { $0.edgeCount })
}

// 7. Pause-before-lift inertia staleness cutoff & log-space SLERP zoom
do {
    var eng = OrbitGestureEngine()
    eng.begin(touches: 1, now: 1.0)
    _ = eng.pan(delta: SIMD2(24, 0), touches: 1, dt: 0.016, now: 1.016)
    _ = eng.pan(delta: SIMD2(24, 0), touches: 1, dt: 0.016, now: 1.032)
    // User pauses finger for 120ms (> 85ms cutoff) before lifting -> zero inertia
    let pausedCoast = eng.end(velocity: SIMD2(1200, 0), reduceMotion: false, now: 1.160)
    check(pausedCoast == .zero, "pause-before-lift > 85ms suppresses stale inertia", pausedCoast)

    // Lifting immediately (< 85ms) still coasts smoothly
    eng.begin(touches: 1, now: 2.0)
    _ = eng.pan(delta: SIMD2(24, 0), touches: 1, dt: 0.016, now: 2.016)
    let freshCoast = eng.end(velocity: SIMD2(1200, 0), reduceMotion: false, now: 2.030)
    check(simd_length(freshCoast) >= OrbitGestureEngine.minInertiaSpeed, "immediate flick release coasts smoothly", freshCoast)

    // Log-space zoom interpolation: at ease=0.5 (raw = 1 - cbrt(0.5) ~ 0.2063), dist = sqrt(d0 * d1)
    var from = Orbit(); from.dist = 10_000
    var to = Orbit(); to.dist = 160_000
    let tr = OrbitTransition(from: from, to: to, startTime: 0.0, duration: 1.0)
    let rawForHalfEase = 1.0 - cbrt(0.5)
    let (mid, _) = tr.sample(at: rawForHalfEase)
    check(abs(mid.dist - 40_000) < 50.0, "SLERP zoom interpolates in log-space (geometric mean 40k, not arithmetic 85k)", mid.dist)
}

print("SolidCraftControlsTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
