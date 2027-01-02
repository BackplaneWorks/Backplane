import Foundation
import Observation
import os
import simd

// Plots from the hub as GPU-ready geometry. Nothing
// is decided here: which chunks, their order, colour and opacity come from
// the hub, which piece a tap picks from , the fade and zoom range from
// the screen. A plot lists each chunk as the index of one this app holds
// (of the plot it names, `base`) or the chunk itself; applying it is Plot.apply
// (law plot_delta_exact), so `held` always mirrors what the hub thinks
// this connection holds, index for index (a tap names a chunk by it).

// CBOR, as much as plots use:
// unsigned and negative ints, byte and text strings, arrays, maps. Keys 1
// and 31 are the hub's dictionary words "t" and "key".
enum Cbor {
    static func decode(_ d: Data) -> Any? {
        d.withUnsafeBytes { raw -> Any? in
            let b = raw.bindMemory(to: UInt8.self)
            var i = 0
            func arg(_ ai: UInt8) -> Int? {
                switch ai {
                case 0..<24: return Int(ai)
                case 24: guard i < b.count else { return nil }; i += 1; return Int(b[i - 1])
                case 25: guard i + 1 < b.count else { return nil }; i += 2; return Int(b[i - 2]) << 8 | Int(b[i - 1])
                case 26:
                    guard i + 3 < b.count else { return nil }
                    i += 4
                    return Int(b[i - 4]) << 24 | Int(b[i - 3]) << 16 | Int(b[i - 2]) << 8 | Int(b[i - 1])
                default: return nil
                }
            }
            func item() -> Any? {
                guard i < b.count else { return nil }
                let h = b[i]
                i += 1
                guard let n = arg(h & 31) else { return nil }
                switch h >> 5 {
                case 0: return n
                case 1: return -1 - n
                case 2:
                    guard i + n <= b.count else { return nil }
                    i += n
                    return Data(b[(i - n)..<i])
                case 3:
                    guard i + n <= b.count else { return nil }
                    i += n
                    return String(decoding: b[(i - n)..<i], as: UTF8.self)
                case 4:
                    var a: [Any] = []
                    a.reserveCapacity(n)
                    for _ in 0..<n { guard let x = item() else { return nil }; a.append(x) }
                    return a
                case 5:
                    var o: [String: Any] = [:]
                    for _ in 0..<n {
                        guard let k = item(), let v = item() else { return nil }
                        let key = (k as? Int).map { $0 == 1 ? "t" : $0 == 31 ? "key" : String($0) } ?? (k as? String ?? "")
                        o[key] = v
                    }
                    return o
                default: return nil
                }
            }
            return item()
        }
    }
}

// Varints (7 bits a byte, low first) and zigzag, as Enc writes them.
struct Varints {
    let b: [UInt8]
    var i = 0

    init(_ d: Data) { b = [UInt8](d) }

    private(set) var valid = true
    var more: Bool { valid && i < b.count }

    @inline(__always)
    mutating func next() -> UInt32 {
        guard i < b.count else { valid = false; return 0 }
        let b0 = b[i]; i &+= 1
        if b0 < 128 { return UInt32(b0) }
        var acc = UInt32(b0 & 127)
        var shift: UInt32 = 7
        while shift <= 28 {
            guard i < b.count else { valid = false; return 0 }
            let v = b[i]; i &+= 1
            guard shift < 28 || (v & 0xF0) == 0 else { valid = false; return 0 }
            acc |= UInt32(v & 127) << shift
            if v < 128 { return acc }
            shift &+= 7
        }
        valid = false
        return 0
    }

    @inline(__always)
    mutating func signed() -> Int32 {
        let z = next()
        return Int32(bitPattern: (z >> 1) ^ (0 &- (z & 1)))
    }
}

/// Zero-copy varint reader over a raw byte buffer for hot mesh decoding.
private struct FastVarints {
    let ptr: UnsafeBufferPointer<UInt8>
    var i: Int = 0
    var valid: Bool = true
    var more: Bool { valid && i < ptr.count }

    @inline(__always)
    mutating func next() -> UInt32 {
        guard i < ptr.count else { valid = false; return 0 }
        let b0 = ptr[i]; i &+= 1
        if b0 < 128 { return UInt32(b0) }
        var acc = UInt32(b0 & 127)
        var shift: UInt32 = 7
        while shift <= 28 {
            guard i < ptr.count else { valid = false; return 0 }
            let v = ptr[i]; i &+= 1
            guard shift < 28 || (v & 0xF0) == 0 else { valid = false; return 0 }
            acc |= UInt32(v & 127) << shift
            if v < 128 { return acc }
            shift &+= 7
        }
        valid = false
        return 0
    }

    @inline(__always)
    mutating func signed() -> Int32 {
        let z = next()
        return Int32(bitPattern: (z >> 1) ^ (0 &- (z & 1)))
    }
}

// One plot frame may be executing on the GPU. A request during that frame
// asks for one redraw of the latest state, including any final quality change.
enum PlotFrameGate {
    case ready, drawing, dirty

    mutating func begin() -> Bool {
        guard self == .ready else { self = .dirty; return false }
        self = .drawing
        return true
    }

    mutating func finish() -> Bool {
        defer { self = .ready }
        return self == .dirty
    }
}

// One chunk, decoded once: capsules (ax ay bx by r, micrometres; a dot is
// a capsule of no length) and fill triangles (x y, three per triangle);
// and its pieces, for tap hit tests: each piece's info index (what the hub
// is asked), its capsules and triangles, and its box.
final class PlotChunk: @unchecked Sendable {
    struct Piece {
        let info: Int
        let caps: Range<Int>
        let tris: Range<Int>
        let box: SIMD4<Float>
    }

    let layer: Int
    let color: UInt32
    let alpha: Float
    // File-authored color or a tint (a fill with a width).
    let own: Bool
    var name = "" // the hash of what is in it, when the hub gave one
    var caps: [Float] = []
    var tris: [Float] = []
    var pieces: [Piece] = []

    init(layer: Int, color: UInt32, alpha: Float, own: Bool = false) {
        self.layer = layer
        self.color = color
        self.alpha = alpha
        self.own = own
    }

    static func decode(_ o: [String: Any]) -> PlotChunk {
        let mode = o["m"] as? Int ?? 1
        let c = PlotChunk(layer: o["l"] as? Int ?? 0, color: UInt32(o["c"] as? Int ?? 0), alpha: Float(o["a"] as? Int ?? 255) / 255,
                          own: (o["own"] as? Int) == 1 || (mode == 0 && (o["w"] as? Int ?? 0) != 0))
        let r = Float(o["w"] as? Int ?? 0) / 2
        var v = Varints(o["d"] as? Data ?? Data())
        var px: Int32 = 0, py: Int32 = 0
        func point() -> (Float, Float) {
            px = px &+ v.signed()
            py = py &+ v.signed()
            return (Float(px), Float(py))
        }
        while v.more {
            let info = Int(v.next())
            let c0 = c.caps.count / 5, t0 = c.tris.count / 6
            var pts: [Float] = []
            if mode == 2 {
                let (x, y) = point()
                pts = [x, y]
                c.caps += [x, y, x, y, r]
            } else {
                let n = Int(v.next())
                pts.reserveCapacity(n * 2)
                for _ in 0..<n where v.more { let (x, y) = point(); pts += [x, y] }
                if mode == 0 { fill(pts, into: &c.tris) } else { path(pts, r, into: &c.caps) }
            }
            var lo = SIMD2<Float>(.infinity, .infinity), hi = -lo
            for k in stride(from: 0, to: pts.count - 1, by: 2) {
                lo = simd_min(lo, SIMD2(pts[k], pts[k + 1]))
                hi = simd_max(hi, SIMD2(pts[k], pts[k + 1]))
            }
            let pad = mode == 0 ? 0 : r
            c.pieces.append(Piece(info: info, caps: c0..<(c.caps.count / 5), tris: t0..<(c.tris.count / 6),
                                  box: SIMD4(lo.x - pad, lo.y - pad, hi.x + pad, hi.y + pad)))
        }
        return c
    }

    static func path(_ p: [Float], _ r: Float, into caps: inout [Float]) {
        if p.count == 2 { caps += [p[0], p[1], p[0], p[1], r]; return }
        var k = 2
        while k + 1 < p.count {
            caps += [p[k - 2], p[k - 1], p[k], p[k + 1], r]
            k += 2
        }
    }

    // Normalize each polygon's orientation so the stencil fills a layer as a union.
    // Accumulate shifted signed area in Double so small teardrops at large board
    // coordinates (e.g. 150,000 um) never lose sign precision in Float32.
    static func fill(_ p: [Float], into tris: inout [Float]) {
        let n = p.count / 2
        guard n >= 3 else { return }
        let x0 = Double(p[0]), y0 = Double(p[1])
        var area: Double = 0
        for k in 0..<n {
            let j = (k + 1) % n
            area += (Double(p[2 * k]) - x0) * (Double(p[2 * j + 1]) - y0)
                - (Double(p[2 * j]) - x0) * (Double(p[2 * k + 1]) - y0)
        }
        // Join neighbouring edges in pairs, then pair the resulting chords.
        // Each internal chord occurs twice in opposite directions, so the
        // signed triangles retain the contour's winding even around cutouts.
        // This keeps most triangles local instead of drawing every zone edge
        // all the way back to vertex zero. There are still n - 2 triangles.
        var step = 1
        while step < n - 1 {
            for i in stride(from: 0, to: n - 1 - step, by: 2 * step) {
                let mid = i + step, end = min(i + 2 * step, n - 1)
                let (a, b) = area >= 0 ? (mid, end) : (end, mid)
                tris += [p[2 * i], p[2 * i + 1], p[2 * a], p[2 * a + 1], p[2 * b], p[2 * b + 1]]
            }
            step *= 2
        }
    }

    // how close a piece comes to (x, y), micrometres (0 inside a fill)
    func distance(_ p: Piece, _ x: Float, _ y: Float) -> Float {
        var best = Float.infinity
        var k = p.caps.lowerBound * 5
        while k < p.caps.upperBound * 5 {
            let a = SIMD2(caps[k], caps[k + 1]), b = SIMD2(caps[k + 2], caps[k + 3]), q = SIMD2(x, y)
            let ba = b - a
            let h = simd_clamp(simd_dot(q - a, ba) / max(simd_dot(ba, ba), 1e-6), 0, 1)
            best = min(best, simd_length(q - a - ba * h) - caps[k + 4])
            k += 5
        }
        // inside a polygon: its signed triangles containing the point sum to non-zero
        var wind = 0
        let qx = Double(x), qy = Double(y)
        k = p.tris.lowerBound * 6
        while k < p.tris.upperBound * 6 {
            let a = SIMD2(tris[k], tris[k + 1]), b = SIMD2(tris[k + 2], tris[k + 3]), c = SIMD2(tris[k + 4], tris[k + 5])
            // A tap on a shared chord must count just one side of it.
            // Reverse the edge and both the cross product and tie break flip.
            func side(_ u: SIMD2<Float>, _ v: SIMD2<Float>) -> Double {
                let d = (Double(u.x) - qx) * (Double(v.y) - qy) - (Double(u.y) - qy) * (Double(v.x) - qx)
                if d != 0 { return d }
                return u.y == v.y ? Double(v.x) - Double(u.x) : Double(u.y) - Double(v.y)
            }
            let s0 = side(a, b), s1 = side(b, c), s2 = side(c, a)
            if s0 > 0 && s1 > 0 && s2 > 0 { wind += 1 }
            if s0 < 0 && s1 < 0 && s2 < 0 { wind -= 1 }
            k += 6
        }
        return wind != 0 ? 0 : best
    }
}

// A connected solid body inside a 3D mesh (same-color spatially disconnected bodies split cleanly).
struct MeshBody: Equatable, Identifiable, Sendable {
    let id: Int
    let name: String
    let color: UInt32
    let vertexStart: Int
    let vertexCount: Int
    let edgeStart: Int
    let edgeCount: Int

    init(id: Int, name: String, color: UInt32, vertexStart: Int, vertexCount: Int, edgeStart: Int = 0, edgeCount: Int = 0) {
        self.id = id; self.name = name; self.color = color
        self.vertexStart = vertexStart; self.vertexCount = vertexCount
        self.edgeStart = edgeStart; self.edgeCount = edgeCount
    }
}

// A 3D model (Solid): triangles in board axes, micrometres, with a colour
// each; normals are the triangles' own.
struct PlotMesh: @unchecked Sendable {
    private static let revLock = NSLock()
    private static var revCounter: UInt64 = 0
    private static func nextRevision() -> UInt64 {
        revLock.lock()
        revCounter &+= 1
        let r = revCounter
        revLock.unlock()
        return r
    }

    /// The most triangles this phone asks for in a STEP's rough first picture.
    static let roughMost = 120_000
    let revision: UInt64
    let verts: [Float]      // x y z nx ny nz, per vertex
    let colors: [UInt32]    // per vertex, 0xRRGGBB
    let box: [Float]        // x0 y0 z0 x1 y1 z1
    let bodies: [MeshBody]
    let edges: [Float]      // ax ay az bx by bz, per sharp crease edge (>30 deg dihedral or boundary)
    /// A STEP's rough first picture (the frame's `level` 0): its model comes next. Nothing is marked, boxed or hidden on it, nor is it kept.
    let rough: Bool

    init(verts: [Float], colors: [UInt32], box: [Float], bodies: [MeshBody] = [], edges: [Float] = [], rough: Bool = false) {
        self.rough = rough
        self.revision = Self.nextRevision()
        self.verts = verts
        self.colors = colors
        self.box = box
        self.bodies = bodies
        self.edges = edges
    }

    @inline(__always)
    private static func packQuantized(_ ix: Int32, _ iy: Int32, _ iz: Int32) -> UInt64 {
        let ux = UInt64(UInt32(bitPattern: ix &+ (1 << 20)) & 0x1F_FFFF)
        let uy = UInt64(UInt32(bitPattern: iy &+ (1 << 20)) & 0x1F_FFFF)
        let uz = UInt64(UInt32(bitPattern: iz &+ (1 << 20)) & 0x1F_FFFF)
        return (ux << 42) | (uy << 21) | uz
    }

    @inline(__always)
    private static func quantizeFloat(_ x: Float, _ y: Float, _ z: Float) -> UInt64 {
        let ix = Int32(clamping: Int64((x * 0.1).rounded()))
        let iy = Int32(clamping: Int64((y * 0.1).rounded()))
        let iz = Int32(clamping: Int64((z * 0.1).rounded()))
        return packQuantized(ix, iy, iz)
    }

    @inline(__always)
    private static func mix64(_ x: UInt64) -> UInt64 {
        var z = x &+ 0x9e3779b97f4a7c15
        z = (z ^ (z >> 30)) &* 0xbf58476d1ce4e5b9
        z = (z ^ (z >> 27)) &* 0x94d049bb133111eb
        return z ^ (z >> 31)
    }

    private static func nextPow2(_ n: Int) -> Int {
        var p = 16
        while p < n { p <<= 1 }
        return p
    }

    static func decode(_ o: [String: Any], cancelled: () -> Bool = { false }) throws -> PlotMesh {
        let n = o["n"] as? Int ?? 0
        guard n > 0, n <= (64 << 20) / 84, let bytes = o["mesh"] as? Data, bytes.count >= n * 10 else {
            throw NSError(domain: "PlotMesh", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid or oversized model"])
        }
        let rough = PlotStore.isRough(o)
        guard rough || n * bytesATriangle < freeMemory() else {
            throw NSError(domain: "PlotMesh", code: 4, userInfo: [NSLocalizedDescriptionKey: "This phone has too little free memory for the full detail"])
        }
        let b = (o["box3"] as? [Int] ?? []).map { Float(Int32(truncatingIfNeeded: $0)) * 10 }
        var verts = [Float](repeating: 0, count: n * 18)
        var colors = [UInt32](repeating: 0, count: n * 3)
        var qKeys = [UInt64](repeating: 0, count: n * 3)
        try bytes.withUnsafeBytes { raw in
            let buf = raw.bindMemory(to: UInt8.self)
            var v = FastVarints(ptr: buf)
            var color: UInt32 = 0, px: Int32 = 0, py: Int32 = 0, pz: Int32 = 0
            try verts.withUnsafeMutableBufferPointer { vp in
                try colors.withUnsafeMutableBufferPointer { cp in
                    try qKeys.withUnsafeMutableBufferPointer { qp in
                        for triangle in 0..<n {
                            if triangle & 255 == 0 && cancelled() { throw CancellationError() }
                            color ^= v.next()
                            px = px &+ v.signed(); py = py &+ v.signed(); pz = pz &+ v.signed()
                            let ax = Float(px) * 10, ay = Float(py) * 10, az = Float(pz) * 10
                            let qa = packQuantized(px, py, pz)
                            px = px &+ v.signed(); py = py &+ v.signed(); pz = pz &+ v.signed()
                            let bx = Float(px) * 10, by = Float(py) * 10, bz = Float(pz) * 10
                            let qb = packQuantized(px, py, pz)
                            px = px &+ v.signed(); py = py &+ v.signed(); pz = pz &+ v.signed()
                            let cx = Float(px) * 10, cy = Float(py) * 10, cz = Float(pz) * 10
                            let qc = packQuantized(px, py, pz)
                            guard v.valid else { throw NSError(domain: "PlotMesh", code: 2, userInfo: [NSLocalizedDescriptionKey: "Incomplete model"]) }
                            let ux = bx - ax, uy = by - ay, uz = bz - az
                            let vx = cx - ax, vy = cy - ay, vz = cz - az
                            var nx = uy * vz - uz * vy
                            var ny = uz * vx - ux * vz
                            var nz = ux * vy - uy * vx
                            let lsq = nx * nx + ny * ny + nz * nz
                            if lsq > 0 {
                                let inv = 1.0 / sqrt(lsq)
                                nx *= inv; ny *= inv; nz *= inv
                            } else {
                                nx = 0; ny = 0; nz = 1
                            }
                            let at = triangle * 18
                            vp[at] = ax; vp[at + 1] = ay; vp[at + 2] = az; vp[at + 3] = nx; vp[at + 4] = ny; vp[at + 5] = nz
                            vp[at + 6] = bx; vp[at + 7] = by; vp[at + 8] = bz; vp[at + 9] = nx; vp[at + 10] = ny; vp[at + 11] = nz
                            vp[at + 12] = cx; vp[at + 13] = cy; vp[at + 14] = cz; vp[at + 15] = nx; vp[at + 16] = ny; vp[at + 17] = nz
                            let ci = triangle * 3
                            cp[ci] = color; cp[ci + 1] = color; cp[ci + 2] = color
                            qp[ci] = qa; qp[ci + 1] = qb; qp[ci + 2] = qc
                        }
                    }
                }
            }
            guard !v.more, v.valid else { throw NSError(domain: "PlotMesh", code: 3, userInfo: [NSLocalizedDescriptionKey: "Unexpected model bytes"]) }
        }
        // (a rough picture's pieces are not the model's: none are listed until it is there)
        let (packedVerts, packedColors, packedKeys, rawBodies) = rough ? (verts, colors, qKeys, []) : Self.extractBodiesFast(verts: verts, colors: colors, qKeys: qKeys, cancelled: cancelled)
        let (edges, bodiesWithEdges) = Self.extractCreaseEdgesFast(verts: packedVerts, qKeys: packedKeys, bodies: rawBodies, cancelled: cancelled)
        return PlotMesh(verts: packedVerts, colors: packedColors, box: b.count == 6 ? b : [], bodies: bodiesWithEdges, edges: edges, rough: rough)
    }
    /// What decoding a triangle takes at its most: its corners twice (read, then sorted by body), its keys and the graphics buffer.
    private static let bytesATriangle = 400
    /// What this app may still take before the system ends it (the simulator does not say: no limit there).
    private static func freeMemory() -> Int {
        #if targetEnvironment(simulator) || !os(iOS)
        return .max
        #else
        let n = os_proc_available_memory()
        return n > 0 ? n : .max
        #endif
    }

    /// Extracts geometric sharp feature edges (>30° dihedral angle between adjacent triangles, or boundary edges)
    /// grouped per body so `Edges` mode draws crisp CAD feature lines without triangulation diagonals.
    static func extractCreaseEdges(verts: [Float], bodies: [MeshBody], cancelled: () -> Bool = { false }) -> ([Float], [MeshBody]) {
        extractCreaseEdgesFast(verts: verts, qKeys: nil, bodies: bodies, cancelled: cancelled)
    }

    private static func extractCreaseEdgesFast(verts: [Float], qKeys: [UInt64]?, bodies: [MeshBody], cancelled: () -> Bool = { false }) -> ([Float], [MeshBody]) {
        let totalVerts = verts.count / 6
        let totalTris = totalVerts / 3
        guard totalVerts >= 3, totalTris <= 200_000 else { return ([], bodies) }
        let cosThresh: Float = 0.8660254 // cos(30 deg)
        let emptyKey = UInt64.max
        let effectiveBodies: [MeshBody] = bodies.isEmpty
            ? [MeshBody(id: 0, name: "Body 1", color: 0x808080, vertexStart: 0, vertexCount: totalVerts)]
            : bodies
        var outEdges: [Float] = []
        var outBodies: [MeshBody] = []
        outBodies.reserveCapacity(effectiveBodies.count)

        let maxBodyTris = effectiveBodies.reduce(0) { max($0, $1.vertexCount / 3) }
        var cap = nextPow2(max(32, min(maxBodyTris * 4, 262_144)))
        var edgeA = [UInt64](repeating: emptyKey, count: cap)
        var edgeB = [UInt64](repeating: 0, count: cap)
        var edgeRef = [Int32](repeating: 0, count: cap)
        var edgeFlags = [UInt8](repeating: 0, count: cap)
        var usedSlots: [Int] = []
        usedSlots.reserveCapacity(min(maxBodyTris * 2, 131_072))

        verts.withUnsafeBufferPointer { vp in
            let qpOpt = qKeys
            for body in effectiveBodies {
                let eStart = outEdges.count / 6
                let tStart = body.vertexStart / 3
                let tEnd = (body.vertexStart + body.vertexCount) / 3
                let bodyTris = tEnd - tStart
                let neededCap = nextPow2(max(32, bodyTris * 4))
                if neededCap > cap {
                    cap = neededCap
                    edgeA = [UInt64](repeating: emptyKey, count: cap)
                    edgeB = [UInt64](repeating: 0, count: cap)
                    edgeRef = [Int32](repeating: 0, count: cap)
                    edgeFlags = [UInt8](repeating: 0, count: cap)
                } else {
                    for s in usedSlots { edgeA[s] = emptyKey }
                }
                usedSlots.removeAll(keepingCapacity: true)
                var mask = cap - 1

                @inline(__always)
                func insertEdge(_ ka: UInt64, _ kb: UInt64, _ t: Int, _ e: Int, _ nx: Float, _ ny: Float, _ nz: Float) {
                    if ka == kb { return }
                    let lo = ka < kb ? ka : kb
                    let hi = ka < kb ? kb : ka
                    if (usedSlots.count &+ 1) * 4 >= cap * 3 {
                        let newCap = cap << 1
                        let newMask = newCap - 1
                        var nA = [UInt64](repeating: emptyKey, count: newCap)
                        var nB = [UInt64](repeating: 0, count: newCap)
                        var nR = [Int32](repeating: 0, count: newCap)
                        var nF = [UInt8](repeating: 0, count: newCap)
                        var newUsed: [Int] = []
                        newUsed.reserveCapacity(usedSlots.count * 2)
                        for oldS in usedSlots {
                            let oa = edgeA[oldS], ob = edgeB[oldS]
                            var s = Int(mix64(oa ^ (ob &* 0x9e3779b97f4a7c15)) & UInt64(newMask))
                            while nA[s] != emptyKey { s = (s &+ 1) & newMask }
                            nA[s] = oa; nB[s] = ob; nR[s] = edgeRef[oldS]; nF[s] = edgeFlags[oldS]
                            newUsed.append(s)
                        }
                        edgeA = nA; edgeB = nB; edgeRef = nR; edgeFlags = nF
                        usedSlots = newUsed; cap = newCap; mask = newMask
                    }
                    var slot = Int(mix64(lo ^ (hi &* 0x9e3779b97f4a7c15)) & UInt64(mask))
                    while true {
                        let cur = edgeA[slot]
                        if cur == emptyKey {
                            edgeA[slot] = lo
                            edgeB[slot] = hi
                            edgeRef[slot] = Int32((t << 2) | e)
                            edgeFlags[slot] = 1
                            usedSlots.append(slot)
                            return
                        }
                        if cur == lo && edgeB[slot] == hi {
                            if edgeFlags[slot] != 3 {
                                let firstTri = Int(edgeRef[slot] >> 2)
                                let fb = firstTri * 18
                                let dot = vp[fb + 3] * nx + vp[fb + 4] * ny + vp[fb + 5] * nz
                                edgeFlags[slot] = dot < cosThresh ? 3 : 2
                            }
                            return
                        }
                        slot = (slot &+ 1) & mask
                    }
                }

                for t in tStart..<tEnd {
                    if t & 1023 == 0 && cancelled() { return }
                    let b0 = t * 18
                    let nx = vp[b0 + 3], ny = vp[b0 + 4], nz = vp[b0 + 5]
                    let q0: UInt64, q1: UInt64, q2: UInt64
                    if let qp = qpOpt {
                        let ci = t * 3
                        q0 = qp[ci]; q1 = qp[ci + 1]; q2 = qp[ci + 2]
                    } else {
                        q0 = quantizeFloat(vp[b0], vp[b0 + 1], vp[b0 + 2])
                        q1 = quantizeFloat(vp[b0 + 6], vp[b0 + 7], vp[b0 + 8])
                        q2 = quantizeFloat(vp[b0 + 12], vp[b0 + 13], vp[b0 + 14])
                    }
                    insertEdge(q0, q1, t, 0, nx, ny, nz)
                    insertEdge(q1, q2, t, 1, nx, ny, nz)
                    insertEdge(q2, q0, t, 2, nx, ny, nz)
                }

                var emitCount = 0
                for s in usedSlots where edgeFlags[s] == 1 || edgeFlags[s] == 3 { emitCount &+= 1 }
                outEdges.reserveCapacity(outEdges.count + emitCount * 6)
                for s in usedSlots where edgeFlags[s] == 1 || edgeFlags[s] == 3 {
                    let ref = Int(edgeRef[s])
                    let t = ref >> 2
                    let e = ref & 3
                    let b0 = t * 18
                    let p0 = b0 + e * 6
                    let p1 = b0 + ((e + 1) % 3) * 6
                    outEdges.append(vp[p0]); outEdges.append(vp[p0 + 1]); outEdges.append(vp[p0 + 2])
                    outEdges.append(vp[p1]); outEdges.append(vp[p1 + 1]); outEdges.append(vp[p1 + 2])
                }
                let eCount = (outEdges.count / 6) - eStart
                outBodies.append(MeshBody(id: body.id, name: body.name, color: body.color, vertexStart: body.vertexStart, vertexCount: body.vertexCount, edgeStart: eStart, edgeCount: eCount))
            }
        }
        if cancelled() { return ([], bodies) }
        return (outEdges, bodies.isEmpty ? [] : outBodies)
    }

    /// Splits a mesh into connected solid bodies by quantized vertex positions + RGB color so even
    /// spatially disconnected bodies with the same color can be toggled independently. Reorders
    /// vertices/colors so each body is a single contiguous range for zero-overhead GPU draws.
    static func extractBodies(verts: [Float], colors: [UInt32], cancelled: () -> Bool = { false }) -> ([Float], [UInt32], [MeshBody]) {
        let (ov, oc, _, bodies) = extractBodiesFast(verts: verts, colors: colors, qKeys: nil, cancelled: cancelled)
        return (ov, oc, bodies)
    }

    private static func extractBodiesFast(verts: [Float], colors: [UInt32], qKeys: [UInt64]?, cancelled: () -> Bool = { false }) -> ([Float], [UInt32], [UInt64]?, [MeshBody]) {
        let triCount = colors.count / 3
        guard triCount > 0, triCount <= 200_000, verts.count == triCount * 18 else {
            return (verts, colors, qKeys, [])
        }
        var parent = [Int32](repeating: 0, count: triCount)
        for i in 0..<triCount { parent[i] = Int32(i) }
        var rank = [UInt8](repeating: 0, count: triCount)

        @inline(__always)
        func find(_ x: Int) -> Int {
            var r = x
            while Int(parent[r]) != r { r = Int(parent[r]) }
            var c = x
            while Int(parent[c]) != r { let n = Int(parent[c]); parent[c] = Int32(r); c = n }
            return r
        }
        @inline(__always)
        func unite(_ a: Int, _ b: Int) {
            let ra = find(a), rb = find(b)
            if ra == rb { return }
            if rank[ra] < rank[rb] { parent[ra] = Int32(rb) }
            else if rank[ra] > rank[rb] { parent[rb] = Int32(ra) }
            else { parent[rb] = Int32(ra); rank[ra] &+= 1 }
        }

        let emptyKey = UInt64.max
        var cap = nextPow2(max(32, min(triCount * 2, 262_144)))
        var mask = cap - 1
        var tKey = [UInt64](repeating: emptyKey, count: cap)
        var tRgb = [UInt32](repeating: 0, count: cap)
        var tVal = [Int32](repeating: 0, count: cap)
        var tCount = 0

        let keys: [UInt64]
        if let pre = qKeys {
            keys = pre
        } else {
            var computed = [UInt64](repeating: 0, count: triCount * 3)
            verts.withUnsafeBufferPointer { vp in
                computed.withUnsafeMutableBufferPointer { kp in
                    for i in 0..<(triCount * 3) {
                        let o = i * 6
                        kp[i] = quantizeFloat(vp[o], vp[o + 1], vp[o + 2])
                    }
                }
            }
            keys = computed
        }

        for t in 0..<triCount {
            if t & 1023 == 0 && cancelled() { return (verts, colors, qKeys, []) }
            let rgb = colors[t * 3] & 0x00FF_FFFF
            let ci = t * 3
            for k in 0..<3 {
                let q = keys[ci + k]
                if (tCount &+ 1) * 4 >= cap * 3 {
                    let newCap = cap << 1
                    let newMask = newCap - 1
                    var nK = [UInt64](repeating: emptyKey, count: newCap)
                    var nR = [UInt32](repeating: 0, count: newCap)
                    var nV = [Int32](repeating: 0, count: newCap)
                    for i in 0..<cap where tKey[i] != emptyKey {
                        let ok = tKey[i], or = tRgb[i]
                        var s = Int(mix64(ok ^ (UInt64(or) &* 0x9e3779b97f4a7c15)) & UInt64(newMask))
                        while nK[s] != emptyKey { s = (s &+ 1) & newMask }
                        nK[s] = ok; nR[s] = or; nV[s] = tVal[i]
                    }
                    tKey = nK; tRgb = nR; tVal = nV; cap = newCap; mask = newMask
                }
                var slot = Int(mix64(q ^ (UInt64(rgb) &* 0x9e3779b97f4a7c15)) & UInt64(mask))
                while true {
                    let cur = tKey[slot]
                    if cur == emptyKey {
                        tKey[slot] = q; tRgb[slot] = rgb; tVal[slot] = Int32(t)
                        tCount &+= 1
                        break
                    }
                    if cur == q && tRgb[slot] == rgb {
                        unite(Int(tVal[slot]), t)
                        break
                    }
                    slot = (slot &+ 1) & mask
                }
            }
        }

        // Dense component IDs + counting sort (zero Dictionary allocations)
        var rootToComp = [Int32](repeating: -1, count: triCount)
        var compCounts: [Int] = []
        var compColors: [UInt32] = []
        var compSumX: [Double] = []
        var compSumY: [Double] = []
        var compSumZ: [Double] = []
        var triComp = [Int32](repeating: 0, count: triCount)

        verts.withUnsafeBufferPointer { vp in
            for t in 0..<triCount {
                let r = find(t)
                var cid = Int(rootToComp[r])
                if cid < 0 {
                    cid = compCounts.count
                    rootToComp[r] = Int32(cid)
                    compCounts.append(0)
                    compColors.append(colors[t * 3] & 0x00FF_FFFF)
                    compSumX.append(0); compSumY.append(0); compSumZ.append(0)
                }
                triComp[t] = Int32(cid)
                compCounts[cid] &+= 1
                let base = t * 18
                compSumX[cid] += Double(vp[base] + vp[base + 6] + vp[base + 12]) / 3.0
                compSumY[cid] += Double(vp[base + 1] + vp[base + 7] + vp[base + 13]) / 3.0
                compSumZ[cid] += Double(vp[base + 2] + vp[base + 8] + vp[base + 14]) / 3.0
            }
        }

        let numComps = compCounts.count
        if numComps <= 1 {
            let c0 = colors[0] & 0x00FF_FFFF
            return (verts, colors, keys, [MeshBody(id: 0, name: "Body 1", color: c0, vertexStart: 0, vertexCount: triCount * 3)])
        }

        var offsets = [Int](repeating: 0, count: numComps + 1)
        for c in 0..<numComps { offsets[c + 1] = offsets[c] + compCounts[c] }
        var cursors = offsets
        var orderedTris = [Int32](repeating: 0, count: triCount)
        for t in 0..<triCount {
            let c = Int(triComp[t])
            orderedTris[cursors[c]] = Int32(t)
            cursors[c] &+= 1
        }

        var order = Array(0..<numComps)
        // Deterministic order: largest body first, then spatial centroid (X, Y, Z), then color.
        order.sort { a, b in
            if compCounts[a] != compCounts[b] { return compCounts[a] > compCounts[b] }
            let invA = 1.0 / Double(max(compCounts[a], 1))
            let invB = 1.0 / Double(max(compCounts[b], 1))
            let ax = compSumX[a] * invA, bx = compSumX[b] * invB
            if abs(ax - bx) > 1.0 { return ax < bx }
            let ay = compSumY[a] * invA, by = compSumY[b] * invB
            if abs(ay - by) > 1.0 { return ay < by }
            let az = compSumZ[a] * invA, bz = compSumZ[b] * invB
            if abs(az - bz) > 1.0 { return az < bz }
            return compColors[a] < compColors[b]
        }

        let maxBodies = 24
        var outVerts = [Float](repeating: 0, count: verts.count)
        var outColors = [UInt32](repeating: 0, count: colors.count)
        var outKeys = [UInt64](repeating: 0, count: keys.count)
        var bodies: [MeshBody] = []
        bodies.reserveCapacity(min(numComps, maxBodies))

        outVerts.withUnsafeMutableBufferPointer { dstV in
            verts.withUnsafeBufferPointer { srcV in
                outColors.withUnsafeMutableBufferPointer { dstC in
                    colors.withUnsafeBufferPointer { srcC in
                        outKeys.withUnsafeMutableBufferPointer { dstK in
                            keys.withUnsafeBufferPointer { srcK in
                                var dstTri = 0
                                let directCount = numComps <= maxBodies ? numComps : maxBodies - 1
                                for idx in 0..<directCount {
                                    let c = order[idx]
                                    let vStart = dstTri * 3
                                    let start = offsets[c], end = offsets[c + 1]
                                    for p in start..<end {
                                        let srcTri = Int(orderedTris[p])
                                        memcpy(dstV.baseAddress! + dstTri * 18, srcV.baseAddress! + srcTri * 18, 18 * MemoryLayout<Float>.stride)
                                        let sC = srcTri * 3, dC = dstTri * 3
                                        dstC[dC] = srcC[sC]; dstC[dC + 1] = srcC[sC + 1]; dstC[dC + 2] = srcC[sC + 2]
                                        dstK[dC] = srcK[sC]; dstK[dC + 1] = srcK[sC + 1]; dstK[dC + 2] = srcK[sC + 2]
                                        dstTri &+= 1
                                    }
                                    bodies.append(MeshBody(id: idx, name: "Body \(idx + 1)", color: compColors[c], vertexStart: vStart, vertexCount: (end - start) * 3))
                                }
                                if numComps > maxBodies {
                                    let vStart = dstTri * 3
                                    for idx in (maxBodies - 1)..<numComps {
                                        let c = order[idx]
                                        let start = offsets[c], end = offsets[c + 1]
                                        for p in start..<end {
                                            let srcTri = Int(orderedTris[p])
                                            memcpy(dstV.baseAddress! + dstTri * 18, srcV.baseAddress! + srcTri * 18, 18 * MemoryLayout<Float>.stride)
                                            let sC = srcTri * 3, dC = dstTri * 3
                                            dstC[dC] = srcC[sC]; dstC[dC + 1] = srcC[sC + 1]; dstC[dC + 2] = srcC[sC + 2]
                                            dstK[dC] = srcK[sC]; dstK[dC + 1] = srcK[sC + 1]; dstK[dC + 2] = srcK[sC + 2]
                                            dstTri &+= 1
                                        }
                                    }
                                    bodies.append(MeshBody(id: maxBodies - 1, name: "Other", color: compColors[order[maxBodies - 1]], vertexStart: vStart, vertexCount: dstTri * 3 - vStart))
                                }
                            }
                        }
                    }
                }
            }
        }
        return (outVerts, outColors, outKeys, bodies)
    }
    /// A model's id: FNV-1a, 64 bits, of its wire bytes, as 16 hex digits (the hub's plot::mesh_id). `viewer.watch {kept}` names the
    /// cached model with it, and the hub sends the model only if it is another.
    static func id(_ d: Data) -> String {
        var h: UInt64 = 0xcbf29ce484222325
        for b in d { h = (h ^ UInt64(b)) &* 0x100000001b3 }
        return String(format: "%016llx", h)
    }
}

/// The last model each view showed (hub, thread, kind, path), as the hub sent it, in the app's caches: shown at once when the view opens
/// again, on another launch or offline, and not downloaded again while the hub's model is the same. The newest few are kept.
enum MeshDisk {
    private static let most = 8
    private static var dir: URL? {
        guard let c = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first else { return nil }
        let d = c.appendingPathComponent("models", isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d
    }
    private static func file(_ slot: String) -> URL? { dir?.appendingPathComponent(PlotMesh.id(Data(slot.utf8)) + ".plist") }
    /// {key, n, box3, mesh}: the frame's own fields, so PlotMesh.decode reads it as it reads the wire
    static func load(_ slot: String) -> [String: Any]? {
        guard !slot.isEmpty, let f = file(slot), let d = try? Data(contentsOf: f),
              let o = try? PropertyListSerialization.propertyList(from: d, format: nil) as? [String: Any], o["mesh"] is Data, o["key"] is String else { return nil }
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: f.path)
        return o
    }
    static func save(_ slot: String, key: String, n: Int, box3: [Int], mesh: Data) {
        guard !slot.isEmpty, let f = file(slot), let dir,
              let d = try? PropertyListSerialization.data(fromPropertyList: ["key": key, "n": n, "box3": box3, "mesh": mesh] as [String: Any], format: .binary, options: 0) else { return }
        try? d.write(to: f, options: .atomic)
        let fs = (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        let old = fs.sorted { ((try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast) > ((try? $1.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast) }.dropFirst(most)
        for u in old { try? FileManager.default.removeItem(at: u) }
    }
}

// What the renderer draws: the chunks in paint order and which of them
// just arrived (they fade in), the box, the board's rectangle (empty
// from an older hub, or x0 > x1 for a schematic) and thickness, or why
// there is nothing to draw. fam: the file the source is a version of
// (versions of one file share it; the key itself when the hub names none).
struct PlotFrame {
    var badReference = false
    let key: String
    let fam: String
    let box: [Float]
    let edge: [Float]
    let thick: Float
    let chunks: [PlotChunk]
    let fresh: Set<Int>
    let none: String
    let at: Date
}

struct MeshFrame {
    let key: String
    let mesh: PlotMesh?
    let none: String
    let at: Date
    var decoding = false
    /// What is on show is the rough first picture: the quiet line under it says that detail is loading, or why none comes.
    var rough: Bool { mesh?.rough == true }
    var detail: String { rough ? (none.isEmpty ? "Loading detail…" : none) : "" }
}

// Exact wire revision cache, independent of view lifetime. Locks protect reset,
// demultiplexing and the dedicated mesh queue; immutable geometry is shared.
private final class PlotMeshAssets: @unchecked Sendable {
    private struct Entry { let n: Int; let bytes: Data; let frame: MeshFrame }
    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private var order: [String] = []
    private var tickets: [String: UInt64] = [:]
    private var serial: UInt64 = 0
    private var generation = 0
    func epoch() -> Int { lock.withLock { generation } }
    func reset() { lock.withLock { serial &+= 1; generation += 1; tickets = [:]; entries = [:]; order = [] } }
    func issue(_ key: String, epoch: Int) -> UInt64? { lock.withLock { guard generation == epoch else { return nil }; serial &+= 1; tickets.removeAll(keepingCapacity: true); tickets[key] = serial; return serial } }
    func current(_ key: String, _ ticket: UInt64) -> Bool { lock.withLock { tickets[key] == ticket } }
    func frame(_ key: String) -> MeshFrame? { lock.withLock { entries[key]?.frame } }
    func same(_ key: String, n: Int, bytes: Data) -> PlotMesh? {
        lock.withLock { guard let e = entries[key], e.n == n, e.bytes == bytes else { return nil }; return e.frame.mesh }
    }
    func put(_ key: String, n: Int, bytes: Data, mesh: PlotMesh, ticket: UInt64) {
        lock.withLock {
            guard tickets[key] == ticket else { return }
            entries[key] = Entry(n: n, bytes: bytes, frame: MeshFrame(key: key, mesh: mesh, none: "", at: Date()))
            order.removeAll { $0 == key }; order.append(key)
            func size() -> Int { entries.values.reduce(0) { $0 + $1.bytes.count + ($1.frame.mesh?.verts.count ?? 0) * 4 + ($1.frame.mesh?.colors.count ?? 0) * 4 } }
            while order.count > 4 || (size() > 64 << 20 && order.count > 1) { entries.removeValue(forKey: order.removeFirst()) }
        }
    }
}

/// The pieces the hub counts on this connection holding, per picture: a change lists a piece by its place in the picture the frame names
/// (`base`; none named is the last one applied). Split shows two pictures at once, so the last one received is not always that one.
struct HeldPieces<T> {
    private var pictures: [String: (String, [T])] = [:], order: [String] = []
    private let most: Int
    init(most: Int = 4) { self.most = most }
    func of(_ base: String, id: String? = nil) -> [T] {
        guard let picture = pictures[base.isEmpty ? order.last ?? "" : base], id == nil || id == picture.0 else { return [] }
        return picture.1
    }
    mutating func keep(_ key: String, _ all: [T], id: String = "") {
        order.removeAll { $0 == key }; order.append(key); pictures[key] = (id, all)
        while order.count > most { pictures[order.removeFirst()] = nil }
    }
    mutating func clear() { pictures = [:]; order = [] }
}

/// 2D pieces by the hash of what is in them (`keptChunks`): a watch names them, and the hub sends a piece it was named as its hash alone.
/// Names go up the line, 19 bytes each: a watch names only what the last picture of its own page had.
struct KeptPieces<T> {
    private var pictures: [String: [String]] = [:], seen: [String] = [] // by the hub's key of the plot
    private var plots: [String: String] = [:], pages: [String] = []     // the plot a page showed last
    private var all: [String: T] = [:], order: [String] = []
    private let most: Int
    init(most: Int = 1024) { self.most = most }
    mutating func picture(_ key: String, _ names: [String]) {
        pictures[key] = names; seen.removeAll { $0 == key }; seen.append(key)
        while seen.count > 16 { pictures[seen.removeFirst()] = nil }
    }
    /// The hub answered a page's watch with the keys of its plots.
    mutating func opened(_ pages: [String], _ keys: [String]) {
        for p in pages {
            guard let key = keys.first(where: { $0.hasPrefix(p.prefix { $0 != "|" } + "|") }) else { continue }
            plots[p] = key; self.pages.removeAll { $0 == p }; self.pages.append(p)
        }
        while self.pages.count > 64 { plots[self.pages.removeFirst()] = nil }
    }
    func names(_ pages: [String]) -> [String] {
        var had = Set<String>()
        return pages.flatMap { plots[$0].flatMap { pictures[$0] } ?? [] }.filter { all[$0] != nil && had.insert($0).inserted }
    }
    // A late picture from the previous tab can evict advertised hashes
    // before the reply. Pin at most one watch's offer (including Split).
    private var offered: [String: T] = [:]
    mutating func offer(_ pages: [String]) -> [String] {
        let hashes = names(pages)
        offered = Dictionary(uniqueKeysWithValues: hashes.compactMap { h in all[h].map { (h, $0) } })
        return hashes
    }
    /// One picture: its new pieces are kept, and the ones it only names are answered. Those are looked up first: a big board's new pieces
    /// may push out the very ones it names.
    mutating func take(_ fresh: [(String, T)], named: [String]) -> [String: T] {
        var found: [String: T] = [:]
        for h in named { found[h] = all[h] ?? offered[h] }
        guard !fresh.isEmpty else { return found }
        // A full picture can refresh every hash. Move them to the back in one pass,
        // keeping the last occurrence of each (both its value and its position).
        var touched = Set<String>(), newest: [String] = []
        for (h, piece) in fresh.reversed() where touched.insert(h).inserted {
            all[h] = piece
            newest.append(h)
        }
        order.removeAll { touched.contains($0) }
        order.append(contentsOf: newest.reversed())
        if order.count > most {
            let excess = order.count - most
            for h in order.prefix(excess) { all[h] = nil }
            order.removeFirst(excess)
        }
        return found
    }
}

@MainActor
@Observable
final class PlotStore {
    private(set) var frame: PlotFrame?
    private(set) var mesh: MeshFrame?
    @ObservationIgnored private var held = HeldPieces<PlotChunk>()
    @ObservationIgnored private var splitFrames: [String: PlotFrame] = [:]
    @ObservationIgnored private var splitOrder: [String] = []
    @ObservationIgnored private let queue = DispatchQueue(label: "plot", qos: .userInitiated)
    private(set) var generation = 0
    @ObservationIgnored private let assets = PlotMeshAssets()
    /// the parts of the board model streaming in after it (PlotParts.swift)
    let parts = PartsStore()
    @ObservationIgnored private let meshQueue = DispatchQueue(label: "plot.mesh", qos: .userInitiated)
    /// The view the models now arriving are for (MeshDisk's slot), set by `cached`
    @ObservationIgnored private var slot = ""
    #if DEBUG && targetEnvironment(simulator)
    @ObservationIgnored private var qualificationDrop = ProcessInfo.processInfo.environment["BACKPLANE_QUALIFICATION"] == "1"
        ? ProcessInfo.processInfo.environment["BACKPLANE_QUALIFICATION_DROP_PLOTS"] ?? "" : ""
    #endif

    func cachedMesh(_ key: String) -> MeshFrame? { assets.frame(key) }

    // The view on show: the hub's keys of the plots it shows (`viewer.watch` answers them), nil while its watch is on its way.
    // A plot for another key came late for a view that was left and is dropped; one that comes before the answer waits for it.
    @ObservationIgnored private var accept: Set<String>? = []
    @ObservationIgnored private var parked: [(key: String, o: [String: Any]?, f: PlotFrame?)] = []
    /// Content-addressed 2D chunk cache (`keptChunks`) surviving board/tab switches.
    @ObservationIgnored private var kept2D = KeptPieces<PlotChunk>()
    func keptChunkHashes(_ pages: [String]) -> [String] { kept2D.offer(pages) }
    func opened(_ pages: [String], _ keys: [String]) { kept2D.opened(pages, keys) }
    @ObservationIgnored var watchWhole: ((String) -> Void)?
    @ObservationIgnored private var recovering = Set<String>()
    func current(_ serial: Int) -> Bool { watching == serial }
    func needsRecovery(_ key: String, _ serial: Int) -> Bool {
        current(serial) && recovering.contains(key) && wanted(key) == true
    }
    func stop() -> Int {
        watching += 1; accept = []; parked = []; disk = nil; stopRecovery()
        queue.async { [model] in model.clear() }
        return watching
    }
    func retry(_ key: String) {
        guard wanted(key) == true else { return }
        watchWhole?(key)
    }
    private func show(_ f: PlotFrame) {
        frame = f; keepFrame()
        if f.badReference {
            if recovering.insert(f.key).inserted { retry(f.key) }
        } else { recovering.remove(f.key) }
    }
    /// The 3D model's frame received last (on `queue`): a changed one comes as a patch of it.
    @ObservationIgnored private let model = HeldModel()
    /// A patch that did not fit it: the whole model is asked for, once; the one on show stays until it comes.
    private func lost(_ key: String) {
        if wanted(key) != false, recovering.insert(key).inserted { retry(key) }
    }
    private func stopRecovery() {
        watchWhole = nil; recovering.removeAll()
        _ = kept2D.offer([])
    }
    /// This view's cached model (MeshDisk), drawn once the hub names its key among the view's
    @ObservationIgnored private var disk: [String: Any]?
    /// The latest watch (`begin`): only its answer opens the gate
    @ObservationIgnored private var watching = 0
    private func wanted(_ key: String) -> Bool? { accept.map { $0.contains(key) } }
    private func park(_ key: String, _ o: [String: Any]?, _ f: PlotFrame?) {
        // a newer plot or model replaces the parked one of its key; a model's parts all wait, in order
        parked.removeAll { $0.key == key && (($0.f != nil && f != nil) || ($0.o.map(PlotStore.isModel) == true && o.map(PlotStore.isModel) == true)) }
        parked.append((key, o, f))
    }

    /// A viewer switches (a tab, a file, a thread): what the last one showed goes at once, plots for it are dropped from now on, and the
    /// view's own cached model (`slot`: hub, thread, kind, path) waits to be named. Returns `viewer.watch {kept}` ("" for no cached model).
    /// `serial` names the watch: the answer of an older one (a viewer left before its watch was answered) is not this view's.
    func begin(_ slot: String) -> (kept: String, serial: Int) {
        stopRecovery(); self.slot = slot; watching += 1
        accept = nil; parked = []; frame = nil; mesh = nil; parts.reset() // the last view's parts go with its model
        _ = assets.issue("", epoch: assets.epoch()) // a model still decoding for the last view is not shown
        disk = slot.isEmpty ? nil : MeshDisk.load(slot)
        guard let o = disk, let key = o["key"] as? String, let bytes = o["mesh"] as? Data else { return ("", watching) }
        return (key + "\t" + PlotMesh.id(bytes), watching)
    }
    /// The hub named the view's plots: what waited for them is shown, the rest dropped; the cached model shows if it is of this view's file.
    func shown(_ keys: [String], of serial: Int) {
        guard serial == watching else { return } // the answer for a viewer that was left: its plots are not this one's
        accept = Set(keys)
        let waiting = parked; parked = []
        for key in Array(recovering) { retry(key) } // a patch lost before the answer
        for p in waiting where accept!.contains(p.key) {
            if let f = p.f { show(f) } else if let o = p.o { route(o) }
        }
        if let o = disk, let key = o["key"] as? String, accept!.contains(key), mesh?.key != key { showDisk(o, key) }
        disk = nil
    }
    /// The watch failed (no hub): the view's own cached model is all there is to show.
    func failed(of serial: Int) {
        guard serial == watching else { return }
        accept = []; parked = []
        if let o = disk, let key = o["key"] as? String { accept = [key]; showDisk(o, key) }
        disk = nil
    }
    private static func isAbsPath(_ p: String) -> Bool {
        if p.hasPrefix("/") || p.hasPrefix("\\\\") { return true }
        let u = Array(p.utf8)
        return u.count >= 3 && ((u[0] >= 65 && u[0] <= 90) || (u[0] >= 97 && u[0] <= 122)) && u[1] == 58 && (u[2] == 47 || u[2] == 92)
    }
    /// Whether a view has a 2D plot: a board's 3D model comes with the board beside it, a part's (a STEP) with none.
    nonisolated static func shows2D(kind: String, path: String) -> Bool {
        switch kind {
        case "board", "schematic", "gerbers", "split": return true
        case "3d", "3d-bare", "3d-full": return path.isEmpty || path.hasSuffix(".kicad_pcb")
        default: return false
        }
    }
    /// The pages whose last picture a watch may name pieces of: the first part of the plot's key (0 board, 1 schematic), the project (its
    /// threads show the same boards) and the file. A board's page and its 3D are one; the hub shows Gerbers as a board, on a page of their own.
    nonisolated static func pages(kind: String, project: String, path: String, board: String) -> [String] {
        switch kind {
        case "split": return ["1|\(project)|", "0|\(project)|\(board)"]
        case "schematic": return ["1|\(project)|\(path)"]
        case "gerbers": return ["0|\(project)|\(path)|gerbers"]
        default: return ["0|\(project)|\(path)"]
        }
    }
    /// The keys a view shows by the hub's rule (kicad/watch.rs `key`), for a hub that does not answer them.
    static func keys(kind: String, root: String, path: String) -> [String] {
        let p = path.isEmpty || isAbsPath(path) ? path : root + "/" + path
        let k = { (n: Int, q: String) in "\(n)|\(root)|\(q)" }
        switch kind {
        case "board": return [k(0, p)]
        case "schematic": return [k(1, p)]
        case "3d": return [k(2, p), k(0, p)]
        case "3d-bare": return [k(3, p), k(0, p)]
        case "3d-full": return [k(4, p), k(0, p)]
        case "split": return [k(1, p), k(0, ""), k(2, "")]
        default: return []
        }
    }
    private func showDisk(_ o: [String: Any], _ key: String) {
        guard let bytes = o["mesh"] as? Data, let ticket = assets.issue(key, epoch: assets.epoch()) else { return }
        let n = o["n"] as? Int ?? 0
        let assets = self.assets, gen = generation
        meshQueue.async {
            guard assets.current(key, ticket) else { return }
            let cached = assets.same(key, n: n, bytes: bytes)
            guard let m = cached ?? (try? PlotMesh.decode(o, cancelled: { !assets.current(key, ticket) })) else { return }
            if cached == nil { assets.put(key, n: n, bytes: bytes, mesh: m, ticket: ticket) }
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard gen == self.generation, assets.current(key, ticket) else { return }
                    self.mesh = MeshFrame(key: key, mesh: m, none: "", at: Date())
                }
            }
        }
    }
    func cachedFrame(_ key: String) -> PlotFrame? {
        if frame?.key == key { return frame }
        return splitFrames[key]
    }
    private func keepFrame() {
        guard let frame else { return }
        splitOrder.removeAll { $0 == frame.key }
        splitOrder.append(frame.key)
        splitFrames[frame.key] = frame
        while splitOrder.count > 3 { splitFrames.removeValue(forKey: splitOrder.removeFirst()) }
    }

    /// A frame of a board model's parts (`parts` starts them again, `part` is one model with its instances; the latter carries a `mesh` of
    /// its own, which is not the board's). A model of the board is a `mesh` that is not one of these.
    nonisolated static func isPart(_ o: [String: Any]) -> Bool { o["parts"] != nil || o["part"] != nil }
    nonisolated static func isRough(_ o: [String: Any]) -> Bool { o["level"] as? Int == 0 && isModel(o) }
    nonisolated static func isModel(_ o: [String: Any]) -> Bool { o["mesh"] != nil && !isPart(o) }

    // a plot frame: a map whose first key is 1 ("t") and value "plot"
    static func isPlot(_ d: Data) -> Bool {
        d.count > 7 && d[d.startIndex] >= 0xA0 && d[d.startIndex] <= 0xB7 &&
            d[d.startIndex + 1] == 1 && [UInt8](d[(d.startIndex + 2)..<(d.startIndex + 7)]) == [0x64, 0x70, 0x6C, 0x6F, 0x74]
    }

    // a new connection holds nothing
    func reset() {
        generation += 1; watching += 1; stopRecovery(); disk = nil
        assets.reset()
        parts.reset()
        held.clear(); queue.async { [model] in model.clear() }
        splitFrames = [:]
        splitOrder = []
        frame = nil
        mesh = nil
        accept = []; parked = []
    }

    /// A plot as JSON (the data socket's own frames: `{t:"plot", key, none}`, why a view has nothing to show)
    func receiveJSON(_ o: [String: Any]) { guard o["none"] is String else { return }; route(o) }

    // decoded off the main thread, applied in arrival order
    func receive(_ d: Data) {
        let gen = generation
        #if DEBUG && targetEnvironment(simulator)
        let drop = qualificationDrop
        #else
        let drop = ""
        #endif
        queue.async { [model] in
            guard let got = Cbor.decode(d) as? [String: Any] else { return }
            let key = got["key"] as? String ?? ""
            guard let whole = model.take(d, got) else {
                DispatchQueue.main.async { MainActor.assumeIsolated { if gen == self.generation { self.lost(key) } } }
                return
            }
            guard let o = whole.patched ? Cbor.decode(whole.frame) as? [String: Any] : got else { return }
            let fam = (o["fam"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? key
            // a 3D model: with its parts (2) or the board alone (3)
            let solid = key.hasPrefix("2|") || key.hasPrefix("3|") || key.hasPrefix("4|")
            #if DEBUG && targetEnvironment(simulator)
            if ProcessInfo.processInfo.environment["BACKPLANE_QUALIFICATION"] == "1" {
                // Counts and a fixed kind only; no source paths, payloads or errors.
                let kind = solid ? "mesh" : "geometry"
                NSLog("Backplane simulator plot kind=%@ bytes=%lu meshBytes=%lu none=%@ generation=%ld",
                      kind, d.count, (o["mesh"] as? Data)?.count ?? 0,
                      String(o["none"] != nil), gen)
            }
            #endif
            guard drop != "all", !(drop == "mesh" && solid) else { return }
            // a note about the model (parts with no 3D model) is not a model
            if o["none"] is String || solid {
                // A model and its streamed parts pass through the same routing checks.
                if solid && o["none"] == nil && o["mesh"] == nil && !PlotStore.isPart(o) { return }
                DispatchQueue.main.async { MainActor.assumeIsolated { guard gen == self.generation else { return }; self.route(o) } }
                return
            }
            let base = o["base"] as? String ?? ""
            let refs = o["cs"] as? [Any] ?? []
            var cs: [PlotChunk?] = Array(repeating: nil, count: refs.count)
            var fresh = Set<Int>()
            // new chunks decode side by side
            let objs = refs.enumerated().compactMap { i, r in (r as? [String: Any]).map { (i, $0) } }
            let hashes: [(Int, String)] = objs.compactMap { i, obj in
                (obj["h"] as? String).flatMap { $0.isEmpty ? nil : (i, $0) }
            }
            let decoded = UnsafeMutableBufferPointer<PlotChunk?>.allocate(capacity: objs.count)
            decoded.initialize(repeating: nil)
            DispatchQueue.concurrentPerform(iterations: objs.count) { k in decoded[k] = PlotChunk.decode(objs[k].1) }
            for (k, (i, _)) in objs.enumerated() { cs[i] = decoded[k]; fresh.insert(i) }
            decoded.deinitialize(); decoded.deallocate()
            let box = (o["box"] as? [Int] ?? []).map { Float($0) }
            let edge = (o["edge"] as? [Int] ?? []).map { Float($0) }
            let thick = Float(o["thick"] as? Int ?? 1600)
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    guard gen == self.generation else { return }
                    for (i, h) in hashes { cs[i]?.name = h }
                    let named = self.kept2D.take(hashes.compactMap { i, h in cs[i].map { (h, $0) } }, named: refs.compactMap { $0 as? String })
                    let from = self.held.of(base, id: o["baseId"] as? String)
                    for (i, r) in refs.enumerated() {
                        if let k = r as? Int, k >= 0, k < from.count {
                            cs[i] = from[k]
                        } else if let h = r as? String, let cached = named[h] {
                            cs[i] = cached
                        }
                    }
                    guard cs.allSatisfy({ $0 != nil }) else {
                        self.held.keep(key, [])
                        let failure = PlotFrame(badReference: true, key: key, fam: fam, box: [], edge: [], thick: 0, chunks: [], fresh: [], none: "Invalid geometry reference. Retry to reload this view.", at: Date())
                        switch self.wanted(key) {
                        case .some(true): self.show(failure)
                        case .none: self.park(key, nil, failure)
                        case .some(false): break
                        }
                        return
                    }
                    let all = cs.compactMap { $0 }
                    self.held.keep(key, all, id: o["plotId"] as? String ?? "") // the hub's deltas count on what it sent, shown or not
                    self.kept2D.picture(key, all.compactMap { $0.name.isEmpty ? nil : $0.name })
                    let f = PlotFrame(key: key, fam: fam, box: box, edge: edge, thick: thick, chunks: all, fresh: fresh, none: "", at: Date())
                    switch self.wanted(key) {
                    case .some(true): self.show(f)
                    case .none: self.park(key, nil, f)
                    case .some(false): break
                    }
                }
            }
        }
    }

    /// A model or a plot's absence, on the main thread: for the view on show, waiting for it, or dropped
    private func route(_ o: [String: Any]) {
        let key = o["key"] as? String ?? ""
        if PlotStore.isModel(o) { recovering.remove(key) }
        switch wanted(key) { case .none: park(key, o, nil); return; case .some(false): return; default: break }
        let fam = (o["fam"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? key
        let solid = key.hasPrefix("2|") || key.hasPrefix("3|") || key.hasPrefix("4|")
        if solid && PlotStore.isPart(o) { parts.receive(key, o); return } // parts after (or without) the model: for the view on show only
        let assets = self.assets, meshQueue = self.meshQueue, gen = generation, slot = self.slot
        let onShow = mesh?.key == key ? mesh?.mesh : nil, exact = assets.frame(key)?.mesh
        let rough = PlotStore.isRough(o)
        if rough, exact != nil || onShow?.rough == false { return } // a model is there already: it has more detail
        guard let ticket = solid ? assets.issue(key, epoch: assets.epoch()) : 0 else { return }
        let previous = solid ? exact ?? onShow : nil
        let tail = previous == nil ? "" : previous!.rough ? " — rough picture shown" : " — previous saved revision shown"
        if let why = o["none"] as? String {
            if solid { mesh = MeshFrame(key: key, mesh: previous, none: why + tail, at: Date()); return }
            held.keep(key, [])
            frame = PlotFrame(key: key, fam: fam, box: [], edge: [], thick: 0, chunks: [], fresh: [], none: why, at: Date())
            keepFrame()
            return
        }
        parts.boardChanged(key)
        // (over the rough picture nothing changes until the model is ready)
        if previous?.rough != true { mesh = MeshFrame(key: key, mesh: previous, none: "Received model; decoding…" + tail, at: Date(), decoding: true) }
        meshQueue.async {
            guard assets.current(key, ticket) else { return }
            do {
                let bytes = o["mesh"] as? Data ?? Data(), n = o["n"] as? Int ?? 0
                let m = try assets.same(key, n: n, bytes: bytes) ?? PlotMesh.decode(o, cancelled: { !assets.current(key, ticket) })
                guard assets.current(key, ticket) else { return }
                if !rough { assets.put(key, n: n, bytes: bytes, mesh: m, ticket: ticket) }
                if !rough { MeshDisk.save(slot, key: key, n: n, box3: o["box3"] as? [Int] ?? [], mesh: bytes) }
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard gen == self.generation, assets.current(key, ticket) else { return }
                        self.mesh = MeshFrame(key: key, mesh: m, none: "", at: Date())
                    }
                }
            } catch {
                if rough { return } // the model itself is on its way
                let why = (error as NSError).code == 4 ? error.localizedDescription : "Unable to decode model"
                DispatchQueue.main.async {
                    MainActor.assumeIsolated {
                        guard gen == self.generation, assets.current(key, ticket) else { return }
                        self.mesh = MeshFrame(key: key, mesh: previous, none: why + tail, at: Date())
                    }
                }
            }
        }
    }
}

/// Standard CAD camera presets with explicit pole-safe orthonormal bases.
enum CameraPreset: String, CaseIterable, Equatable, Sendable {
    case iso, top, bottom, front, back, right, left

    var shortLabel: String {
        switch self {
        case .iso: return "Iso"
        case .top: return "Top"
        case .bottom: return "Btm"
        case .front: return "Front"
        case .back: return "Back"
        case .right: return "Right"
        case .left: return "Left"
        }
    }

    var fullName: String {
        switch self {
        case .iso: return "Isometric"
        case .top: return "Top"
        case .bottom: return "Bottom"
        case .front: return "Front"
        case .back: return "Back"
        case .right: return "Right"
        case .left: return "Left"
        }
    }

    var opposite: CameraPreset? {
        switch self {
        case .top: return .bottom
        case .bottom: return .top
        case .front: return .back
        case .back: return .front
        case .right: return .left
        case .left: return .right
        case .iso: return nil
        }
    }

    /// Explicit pole-safe (forward, up) vectors in the world right-handed Z-up frame.
    var basis: (f: SIMD3<Float>, u: SIMD3<Float>) {
        switch self {
        case .iso:
            let yaw: Float = 0.5, pitch: Float = 0.6154797 // atan(1/sqrt(2)) true isometric elevation
            return (SIMD3(-sin(yaw) * cos(pitch), cos(yaw) * cos(pitch), -sin(pitch)), SIMD3(0, 0, 1))
        case .top:    return (SIMD3(0, 0, -1), SIMD3(0, 1, 0))
        case .bottom: return (SIMD3(0, 0, 1), SIMD3(0, -1, 0))
        case .front:  return (SIMD3(0, 1, 0), SIMD3(0, 0, 1))
        case .back:   return (SIMD3(0, -1, 0), SIMD3(0, 0, 1))
        case .right:  return (SIMD3(-1, 0, 0), SIMD3(0, 0, 1))
        case .left:   return (SIMD3(1, 0, 0), SIMD3(0, 0, 1))
        }
    }
}

/// CAD 3D display modes (matched 1:1 with Android GLES 3.0).
enum CADShadingMode: Int, CaseIterable, Equatable, Sendable {
    case shaded = 0
    case edges = 1
    case xray = 2
    case wire = 3

    var label: String {
        switch self {
        case .shaded: return "Shaded"
        case .edges: return "Edges"
        case .xray: return "X-Ray"
        case .wire: return "Wire"
        }
    }

    var next: CADShadingMode {
        CADShadingMode(rawValue: (rawValue + 1) % CADShadingMode.allCases.count) ?? .shaded
    }
}

/// Live camera basis snapshot for the HUD's mini XYZ orientation triad.
struct OrbitTriad: Equatable, Sendable {
    var r: SIMD3<Float> = SIMD3(1, 0, 0)
    var u: SIMD3<Float> = SIMD3(0, 0, 1)
    var f: SIMD3<Float> = SIMD3(0, 1, 0)

    init(r: SIMD3<Float> = SIMD3(1, 0, 0), u: SIMD3<Float> = SIMD3(0, 0, 1), f: SIMD3<Float> = SIMD3(0, 1, 0)) {
        self.r = r; self.u = u; self.f = f
    }
    init(_ o: Orbit) { self.r = o.r; self.u = o.u; self.f = o.f }

    /// Projects a world unit axis into 2D screen space (+x right, +y down) plus depth (+z toward viewer).
    func project(_ axis: SIMD3<Float>) -> (x: Float, y: Float, depth: Float) {
        (simd_dot(axis, r), -simd_dot(axis, u), -simd_dot(axis, f))
    }
}

// a 3D camera turning freely about a pivot (a board's rectangle's centre), like
// SolidWorks, in a right-handed world where the board's y is flipped
// (KiCad's y points down the screen), micrometres. r, u, f: the view's
// right, up and forward; pan: in the view plane; dist: from the eye to the
// pivot's depth
struct Orbit {
    var pivot = SIMD3<Float>(0, 0, 0)
    var r = SIMD3<Float>(1, 0, 0)
    var u = SIMD3<Float>(0, 0, 1)
    var f = SIMD3<Float>(0, 1, 0)
    var pan = SIMD2<Float>(0, 0)
    var dist: Float = 100_000
    var fov: Float = 35
    var ortho: Bool = false

    var target: SIMD3<Float> { pivot + r * pan.x + u * pan.y }
    var eye: SIMD3<Float> { target - f * dist }

    // world units per point (or pixel) at the pivot's depth, in a view h tall
    // Identical in Perspective and Orthographic so switching preserves screen scale.
    func unit(_ h: Float) -> Float { dist * 2 * tan(fov * .pi / 360) / max(h, 1) }

    // looking at the pivot from yaw and pitch (radians), world z up (pole-safe at ±pi/2)
    mutating func aim(yaw: Float, pitch: Float) {
        let cp = cos(pitch)
        f = SIMD3(-sin(yaw) * cp, cos(yaw) * cp, -sin(pitch))
        if abs(cp) < 1e-4 {
            // At the poles, choose a continuous reference up aligned with yaw so cross(f, u) never degenerates.
            let sign: Float = pitch >= 0 ? 1 : -1
            u = SIMD3(-sin(yaw) * sign, cos(yaw) * sign, 0)
        } else {
            u = SIMD3(0, 0, 1)
        }
        square()
    }

    mutating func applyPreset(_ preset: CameraPreset) {
        let b = preset.basis
        f = b.f
        u = b.u
        pan = .zero
        square()
    }

    /// Proper right-handed orientation quaternion for (r, u, -f) basis (det == +1).
    var orientation: simd_quatf {
        simd_quatf(float3x3(columns: (r, u, -f)))
    }

    mutating func setOrientation(_ q: simd_quatf) {
        let m = float3x3(simd_normalize(q))
        r = m.columns.0
        u = m.columns.1
        f = -m.columns.2
        square()
    }

    // orthonormal again (no drift, pole-safe): f, then r = f x u, u = r x f
    private mutating func square() {
        let fl = simd_length(f)
        f = fl > 1e-6 ? f / fl : SIMD3(0, 1, 0)
        var cr = simd_cross(f, u)
        if simd_length_squared(cr) < 1e-8 {
            let fallback = abs(f.y) < 0.9 ? SIMD3<Float>(0, 1, 0) : SIMD3<Float>(1, 0, 0)
            cr = simd_cross(f, fallback)
        }
        r = simd_normalize(cr)
        u = simd_normalize(simd_cross(r, f))
    }

    // the view turned by a about a unit axis (the model turns by -a)
    private mutating func turn(_ k: SIMD3<Float>, _ a: Float) {
        let q = simd_quatf(angle: a, axis: k)
        r = q.act(r)
        u = q.act(u)
        f = q.act(f)
        square()
    }

    // a finger moved m on screen, radians per unit: the model under it follows
    mutating func spin(_ m: SIMD2<Float>, _ k: Float) {
        let l = simd_length(m)
        guard l > 1e-6 else { return }
        turn((u * m.x + r * m.y) / l, -l * k)
    }

    // the model turned clockwise on screen by a
    mutating func roll(_ a: Float) { turn(f, -a) }

    // the point under the fingers at the pivot's depth moves with them (s: world per unit)
    mutating func move(_ m: SIMD2<Float>, _ s: Float) { pan += SIMD2(-m.x, m.y) * s }

    // dist over k, keeping the point at p (world units from the view's centre) where it is
    // within 1/60 and 20 times the fitted distance (home), so any model's
    // size zooms alike
    var home: Float = 0

    mutating func zoom(_ k: Float, _ p: SIMD2<Float>) {
        guard k.isFinite, k > 0.01 else { return }
        let d = min(max(dist / k, home > 0 ? home / 60 : 2_000), home > 0 ? home * 20 : 5_000_000)
        pan += p * (1 - d / dist)
        dist = d
    }

    func proj(_ aspect: Float) -> float4x4 {
        let safeAspect = max(aspect, 0.01)
        if ortho {
            let hh = max(dist * tan(fov * .pi / 360), 1)
            let hw = max(hh * safeAspect, 1)
            let span = max(home > 0 ? home * 12 : dist * 12, dist * 10, 500_000)
            let n = dist - span
            let fa = dist + span
            let invSpan = 1 / max(fa - n, 1)
            return float4x4(columns: (
                SIMD4(1 / hw, 0, 0, 0),
                SIMD4(0, 1 / hh, 0, 0),
                SIMD4(0, 0, -invSpan, 0),
                SIMD4(0, 0, -n * invSpan, 1)
            ))
        }
        let f = 1 / tan(fov * .pi / 360), n = max(dist * 0.01, 1), fa = dist * 20 + 1_000_000
        return float4x4(columns: (SIMD4(f / safeAspect, 0, 0, 0), SIMD4(0, f, 0, 0), SIMD4(0, 0, fa / (n - fa), -1), SIMD4(0, 0, n * fa / (n - fa), 0)))
    }

    var view: float4x4 {
        let e = eye
        return float4x4(columns: (SIMD4(r.x, u.x, -f.x, 0), SIMD4(r.y, u.y, -f.y, 0), SIMD4(r.z, u.z, -f.z, 0),
                                  SIMD4(-simd_dot(r, e), -simd_dot(u, e), simd_dot(f, e), 1)))
    }

    // board micrometres to clip space
    func mvp(_ aspect: Float) -> float4x4 {
        proj(aspect) * view * float4x4(diagonal: SIMD4(1, -1, 1, 1))
    }
}

struct RefineReply: Decodable { let started: Bool? }
/// A view at rest that sees less than `share` of a STEP asks the hub to mesh its solids there finer (`viewer.refine`, as the desktop's
/// solid.rs): the point it looks at and the size around it, millimetres. A place is asked for once a model.
struct FinerAsk {
    static let share: Float = 0.35
    private var key = ""
    private var asked: (at: SIMD3<Float>, r: Float)?

    mutating func next(_ o: Orbit, _ mesh: PlotMesh, key: String, aspect: Float) -> (at: [Double], r: Double)? {
        if key != self.key { self.key = key; asked = nil }
        let file = key.split(separator: "|", maxSplits: 2, omittingEmptySubsequences: false).last?.lowercased() ?? "", b = mesh.box
        guard !mesh.rough, b.count == 6, file.hasSuffix(".step") || file.hasSuffix(".stp") else { return nil }
        let half = tan(o.fov * .pi / 360) * o.dist * max(aspect, 1)
        guard half < simd_length(SIMD3(b[3] - b[0], b[4] - b[1], b[5] - b[2])) / 2 * Self.share else { return nil }
        let at = o.target / 1000, r = half * 1.5 / 1000
        if let a = asked, r * 4 > a.r, simd_distance(a.at, at) + r <= a.r { return nil }
        asked = (at, r)
        return ([Double(at.x), Double(at.y), Double(at.z)], Double(r))
    }
}

/// Smooth shortest-arc SLERP camera transition with cubic ease-out.
struct OrbitTransition {
    let from: Orbit
    let to: Orbit
    let startTime: Double
    let duration: Double

    init(from: Orbit, to: Orbit, startTime: Double, duration: Double = 0.28) {
        self.from = from
        self.to = to
        self.startTime = startTime
        self.duration = max(duration, 0)
    }

    func sample(at now: Double) -> (orbit: Orbit, done: Bool) {
        let raw: Float = duration > 0 ? Float(min(max((now - startTime) / duration, 0), 1)) : 1
        if raw >= 1 { return (to, true) }
        let inv = 1 - raw
        let ease = 1 - inv * inv * inv
        var out = to
        out.pivot = simd_mix(from.pivot, to.pivot, SIMD3(repeating: ease))
        out.pan = simd_mix(from.pan, to.pan, SIMD2(repeating: ease))
        let d0 = max(from.dist, 1), d1 = max(to.dist, 1)
        out.dist = exp(log(d0) + (log(d1) - log(d0)) * ease)
        out.setOrientation(simd_slerp(from.orientation, to.orientation, ease))
        return (out, false)
    }
}

/// Pure, unit-testable multi-touch gesture state machine for 3D CAD navigation:
/// - 1-finger drag: orbit + smoothed release inertia velocity
/// - 2-finger drag + pinch: simultaneous pan + zoom-to-pinch-center
/// - 1->2 and 2->1 touch-count transitions: zero centroid-jump spike; on 2->1 re-anchors the remaining
///   finger with a small deliberate-movement deadzone (6pt) so subsequent dragging orbits smoothly.
enum OrbitGestureAction: Equatable {
    case none
    case orbit(SIMD2<Float>)
    case pan(SIMD2<Float>)
}

struct OrbitGestureEngine {
    static let reanchorDeadzone: Float = 6.0
    static let maxInertiaSpeed: Float = 2400.0
    static let minInertiaSpeed: Float = 45.0
    static let stopInertiaSpeed: Float = 6.0
    static let pauseCutoffSeconds: Double = 0.085

    private(set) var activeTouches: Int = 0
    private(set) var wasMultiTouch: Bool = false
    private(set) var reanchorRemaining: Float = 0
    private var reanchorAccum = SIMD2<Float>(0, 0)
    private(set) var smoothedVelocity = SIMD2<Float>(0, 0)
    private(set) var lastMoveTime: Double = 0

    mutating func begin(touches: Int, now: Double = 0) {
        activeTouches = max(touches, 0)
        wasMultiTouch = touches >= 2
        reanchorRemaining = 0
        reanchorAccum = .zero
        smoothedVelocity = .zero
        lastMoveTime = now
    }

    mutating func pan(delta: SIMD2<Float>, touches: Int, dt: Float, now: Double = 0) -> OrbitGestureAction {
        guard touches > 0 else { return .none }
        if touches != activeTouches {
            let prev = activeTouches
            activeTouches = touches
            smoothedVelocity = .zero
            if touches >= 2 {
                wasMultiTouch = true
                reanchorRemaining = 0
                reanchorAccum = .zero
            } else if prev >= 2 && touches == 1 {
                // Re-anchor remaining finger: discard centroid-jump frame and require deliberate travel before orbiting.
                reanchorRemaining = Self.reanchorDeadzone
                reanchorAccum = .zero
            }
            return .none
        }
        if touches >= 2 {
            wasMultiTouch = true
            if now > 0 { lastMoveTime = now }
            return .pan(delta)
        }
        // Single finger
        if reanchorRemaining > 0 {
            reanchorAccum += delta
            let mag = simd_length(reanchorAccum)
            if mag <= reanchorRemaining { return .none }
            // Emit only the deliberate travel past the deadzone so there is zero snap.
            let excess = reanchorAccum * ((mag - reanchorRemaining) / mag)
            reanchorRemaining = 0
            reanchorAccum = .zero
            wasMultiTouch = false
            if now > 0 { lastMoveTime = now }
            updateVelocity(delta: excess, dt: dt)
            return .orbit(excess)
        }
        if simd_length(delta) > 0.25 && now > 0 { lastMoveTime = now }
        updateVelocity(delta: delta, dt: dt)
        return .orbit(delta)
    }

    mutating func pinch(scale: Float, touches: Int) -> Float? {
        guard touches >= 2, scale.isFinite, scale > 0.01 else { return nil }
        wasMultiTouch = true
        return scale
    }

    mutating func end(velocity: SIMD2<Float>, reduceMotion: Bool, now: Double = 0) -> SIMD2<Float> {
        defer {
            activeTouches = 0
            reanchorRemaining = 0
            reanchorAccum = .zero
            smoothedVelocity = .zero
            lastMoveTime = 0
        }
        guard !reduceMotion, !wasMultiTouch, reanchorRemaining <= 0 else { return .zero }
        if now > 0 && lastMoveTime > 0 && (now - lastMoveTime) > Self.pauseCutoffSeconds {
            return .zero
        }
        let candidate = simd_length(smoothedVelocity) > 1 ? smoothedVelocity : velocity
        let speed = simd_length(candidate)
        guard speed >= Self.minInertiaSpeed else { return .zero }
        if speed > Self.maxInertiaSpeed {
            return candidate * (Self.maxInertiaSpeed / speed)
        }
        return candidate
    }

    mutating func reset() {
        activeTouches = 0
        wasMultiTouch = false
        reanchorRemaining = 0
        reanchorAccum = .zero
        smoothedVelocity = .zero
        lastMoveTime = 0
    }

    private mutating func updateVelocity(delta: SIMD2<Float>, dt: Float) {
        let clampedDt = max(dt, 1.0 / 240.0)
        let inst = delta / clampedDt
        if simd_length(smoothedVelocity) < 1e-3 {
            smoothedVelocity = inst
        } else {
            smoothedVelocity = smoothedVelocity * 0.65 + inst * 0.35
        }
    }
}

// Smallest visible piece under the finger, with paint order breaking ties.
func plotPick(_ chunks: [PlotChunk], _ q: SIMD2<Float>, _ tol: Float, _ face: [Int]?, shown: (Int) -> Bool) -> (Int, Int)? {
    var best: (Int, Int)?
    var bestArea = Int.max
    for (ci, c) in chunks.enumerated() {
        guard shown(c.layer) else { continue }
        if let face, !face.isEmpty, !face.contains(c.layer) { continue }
        for piece in c.pieces {
            let b = piece.box
            guard q.x >= b.x - tol, q.x <= b.z + tol, q.y >= b.y - tol, q.y <= b.w + tol else { continue }
            let w: Float = max(b.z - b.x, 1)
            let h: Float = max(b.w - b.y, 1)
            let scaled: Float = min(w * h / 100, 4e9)
            let area = Int(scaled)
            guard area < bestArea, c.distance(piece, q.x, q.y) <= tol else { continue }
            bestArea = area
            best = (ci, piece.info)
        }
    }
    return best
}
