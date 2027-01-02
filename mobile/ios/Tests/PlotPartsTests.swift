// The parts of a board's 3D model against hand-built frames. Compiled with Plot.swift and PlotParts.swift alone, outside the app:
// scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

for layer in [4, 5] {
    var wire = ["l": layer, "m": 1, "w": 200, "c": 0xff8000, "a": 128]
    check(!PlotChunk.decode(wire).own, "automatic strokes follow the layer")
    wire["own"] = 1
    let stroke = PlotChunk.decode(wire)
    check(stroke.own && stroke.color == 0xff8000 && stroke.alpha == Float(128) / 255, "file stroke color")
}

do {
    var gate = PlotFrameGate.ready
    check(gate.begin(), "first frame submits immediately")
    check(!gate.begin(), "coalesce motion while one frame is executing")
    check(!gate.begin(), "coalesce the settled redraw too")
    check(gate.finish(), "completion requests one redraw of the latest state")
    check(gate.begin(), "the final frame can draw")
    check(!gate.finish(), "idle completion requests no more frames")
}

// A slit joins the outer boundary to a hole. Test both directions, including
// points on internal triangle edges and large KiCad board offsets, using the
// same signed triangles as Metal.
do {
    let ring: [SIMD2<Float>] = [
        SIMD2(0, 0), SIMD2(12, 0), SIMD2(12, 12), SIMD2(0, 12), SIMD2(0, 0),
        SIMD2(3, 3), SIMD2(3, 9), SIMD2(9, 9), SIMD2(9, 3), SIMD2(3, 3), SIMD2(0, 0)
    ]
    for offset in [SIMD2<Float>(0, 0), SIMD2<Float>(150_000, 150_000)] {
        let shifted = ring.map { $0 + offset }
        for contour in [shifted, Array(shifted.reversed())] {
            let c = PlotChunk(layer: 0, color: 0, alpha: 1)
            PlotChunk.fill(contour.flatMap { [$0.x, $0.y] }, into: &c.tris)
            let piece = PlotChunk.Piece(info: 0, caps: 0..<0, tris: 0..<(c.tris.count / 6), box: SIMD4(offset.x, offset.y, offset.x + 12, offset.y + 12))
            var correct = true
            for y in 0..<12 {
                for x in 0..<12 {
                    let inside = c.distance(piece, offset.x + Float(x) + 0.5, offset.y + Float(y) + 0.5) == 0
                    if inside != (x < 3 || x >= 9 || y < 3 || y >= 9) { correct = false }
                }
            }
            // Test midpoints of every emitted internal chord that lies strictly inside the hole or ring
            for y in [1.0, 2.0, 4.0, 5.0, 6.0, 7.0, 8.0, 10.0, 11.0] as [Float] {
                for x in [1.0, 2.0, 4.0, 5.0, 6.0, 7.0, 8.0, 10.0, 11.0] as [Float] {
                    let inside = c.distance(piece, offset.x + x, offset.y + y) == 0
                    let expect = x < 3 || x > 9 || y < 3 || y > 9
                    if inside != expect { correct = false }
                }
            }
            // Test exact polygon vertices where two tie-breakers fire at once (perturbed by (+eps, +eps^2)):
            // (0,0) -> inside; (12,0)/(12,12)/(0,12) -> outside;
            // (3,3) -> inside hole -> outside; (9,3)/(9,9)/(3,9) -> inside ring.
            let vertexCases: [(Float, Float, Bool)] = [
                (0, 0, true), (12, 0, false), (12, 12, false), (0, 12, false),
                (3, 3, false), (9, 3, true), (9, 9, true), (3, 9, true)
            ]
            for (vx, vy, expect) in vertexCases {
                let inside = c.distance(piece, offset.x + vx, offset.y + vy) == 0
                if inside != expect { correct = false }
            }
            check(correct, "winding retains holes and cancels internal chords at offset \(offset)")
        }
    }
}

// Verify exact triangle count and signed area across odd, even, and power-of-two vertex counts.
do {
    var allExact = true
    for n in 3...17 {
        var poly: [Float] = []
        for k in 0..<n {
            let a = Float(k) * 2 * .pi / Float(n)
            let r: Float = k % 2 == 0 ? 10 : 6
            poly += [cos(a) * r, sin(a) * r]
        }
        var expectedArea: Double = 0
        for k in 0..<n {
            let j = (k + 1) % n
            expectedArea += (Double(poly[2 * k]) * Double(poly[2 * j + 1]) - Double(poly[2 * j]) * Double(poly[2 * k + 1])) / 2
        }
        var t: [Float] = []
        PlotChunk.fill(poly, into: &t)
        var signed: Double = 0
        for i in stride(from: 0, to: t.count, by: 6) {
            let dx = Double(t[i + 2] - t[i]), dy = Double(t[i + 3] - t[i + 1])
            signed += (dx * Double(t[i + 5] - t[i + 1]) - dy * Double(t[i + 4] - t[i])) / 2
        }
        if t.count != (n - 2) * 6 || abs(signed - abs(expectedArea)) > 1e-2 { allExact = false }
    }
    check(allExact, "dyadic fill preserves triangle count and signed area for n = 3...17")
}

// Total unsigned triangle area measures overdraw independently of the GPU.
// The old fan covers 24,709 square units on this 643-unit serrated polygon.
do {
    var polygon: [Float] = [0, 0, 128, 0, 128, 8]
    for x in (0..<128).reversed() { polygon += [Float(x), x % 2 == 0 ? 2 : 8] }
    var t: [Float] = []
    PlotChunk.fill(polygon, into: &t)
    var signed: Float = 0, drawn: Float = 0
    for i in stride(from: 0, to: t.count, by: 6) {
        let dx = t[i + 2] - t[i], dy = t[i + 3] - t[i + 1]
        let area = (dx * (t[i + 5] - t[i + 1]) - dy * (t[i + 4] - t[i])) / 2
        signed += area
        drawn += abs(area)
    }
    check(t.count == (polygon.count / 2 - 2) * 6 && signed == 643, "retain triangle count and fill area", signed)
    check(drawn < 3 * signed, "limit overdraw on a jagged zone", drawn)
}

// A pad beats its surrounding copper. Equal areas retain the first hit.
do {
    func dot(_ layer: Int, _ radius: Float) -> PlotChunk {
        let c = PlotChunk(layer: layer, color: 0, alpha: 1)
        c.caps = [0, 0, 0, 0, radius]
        c.pieces = [.init(info: 7, caps: 0..<1, tris: 0..<0, box: SIMD4(-radius, -radius, radius, radius))]
        return c
    }
    let chunks = [dot(0, 200), dot(1, 50), dot(2, 50)]
    check(plotPick(chunks, .zero, 0, nil) { _ in true }?.0 == 1, "smallest visible pad, first on ties")
    check(plotPick(chunks, .zero, 0, nil) { $0 == 0 }?.0 == 0, "skip hidden layers")
    check(plotPick(chunks, .zero, 0, [2]) { _ in true }?.0 == 2, "restrict pick to visible face")
    check(plotPick(chunks, SIMD2(190, 190), 0, nil) { _ in true } == nil, "bounding box alone is not a hit")
}

// ---- encoders, as the hub's plot.rs writes them ----
func head(_ o: inout [UInt8], _ major: UInt8, _ n: Int) {
    if n < 24 { o.append(major << 5 | UInt8(n)) }
    else if n < 256 { o += [major << 5 | 24, UInt8(n)] }
    else if n < 65536 { o += [major << 5 | 25, UInt8(n >> 8), UInt8(n & 255)] }
    else { o += [major << 5 | 26, UInt8(n >> 24), UInt8((n >> 16) & 255), UInt8((n >> 8) & 255), UInt8(n & 255)] }
}
func text(_ o: inout [UInt8], _ s: String) { head(&o, 3, s.utf8.count); o += Array(s.utf8) }
func bytes(_ o: inout [UInt8], _ b: [UInt8]) { head(&o, 2, b.count); o += b }
func varint(_ o: inout [UInt8], _ v: UInt32) { var v = v; while v >= 128 { o.append(UInt8(v & 127) | 128); v >>= 7 }; o.append(UInt8(v)) }
func zig(_ v: Int32) -> UInt32 { UInt32(bitPattern: (v << 1) ^ (v >> 31)) }
/// triangles as colour-xor then three corners, each a zigzag delta from the last point
func mesh(_ tris: [(UInt32, [[Int32]])]) -> [UInt8] {
    var o: [UInt8] = [], color: UInt32 = 0, p: [Int32] = [0, 0, 0]
    for (c, corners) in tris {
        varint(&o, color ^ c); color = c
        for q in corners { for a in 0..<3 { varint(&o, zig(q[a] &- p[a])); p[a] = q[a] } }
    }
    return o
}
func floats(_ m: [[Float]]) -> [UInt8] { m.flatMap { $0.flatMap { f in withUnsafeBytes(of: f.bitPattern.littleEndian) { Array($0) } } } }
func partsFrame(_ key: String, of: Int, rev: String) -> Data {
    var o: [UInt8] = []; head(&o, 5, 3); head(&o, 0, 1); text(&o, "plot"); head(&o, 0, 31); text(&o, key)
    text(&o, "parts"); head(&o, 5, 2); text(&o, "of"); head(&o, 0, of); text(&o, "rev"); text(&o, rev)
    return Data(o)
}
func partFrame(_ key: String, id: String, n: Int, mesh m: [UInt8], at: [UInt8], refs: [String], done: Int) -> Data {
    var o: [UInt8] = []; head(&o, 5, 8); head(&o, 0, 1); text(&o, "plot"); head(&o, 0, 31); text(&o, key)
    text(&o, "part"); text(&o, id); text(&o, "n"); head(&o, 0, n); text(&o, "mesh"); bytes(&o, m); text(&o, "at"); bytes(&o, at)
    text(&o, "refs"); head(&o, 4, refs.count); for r in refs { text(&o, r) }; text(&o, "done"); head(&o, 0, done)
    return Data(o)
}
let tri = mesh([(0xff0000, [[0, 0, 0], [100, 0, 0], [0, 100, 0]])])
let identity: [Float] = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0]

// ---- the fade ----
check(PartFade.alpha(0) == 0 && PartFade.alpha(150) == 0.5 && PartFade.alpha(300) == 1 && PartFade.alpha(900) == 1 && PartFade.alpha(-5) == 0, "fade 0..1 over 300 ms")
check(PartsFrame.progress(done: 3, of: 10) == "parts 3/10", "progress while streaming", PartsFrame.progress(done: 3, of: 10))
check(PartsFrame.progress(done: 10, of: 10) == "" && PartsFrame.progress(done: 0, of: 0) == "", "no progress when done or none")

// ---- decode: the affine takes the integers, then 10 µm → µm ----
do {
    let g = try PartFrame.decode(n: 1, mesh: Data(tri), at: Data(floats([identity.enumerated().map { $0.offset == 3 ? 10 : $0.offset == 7 ? 20 : $0.offset == 11 ? 30 : $0.element }])))
    check(g.count == 3 && g.colors == [0xff0000, 0xff0000, 0xff0000], "one triangle, its colour per vertex", g.colors)
    check(Array(g.verts[0..<3]) == [100, 200, 300] && Array(g.verts[6..<9]) == [1100, 200, 300] && Array(g.verts[12..<15]) == [100, 1200, 300], "translated then scaled by 10", g.verts)
    check(abs(g.verts[5] - 1) < 1e-5 && g.verts[3] == 0, "flat normal", Array(g.verts[3..<6]))
    // two instances: the second doubled and shifted in x
    let two = try PartFrame.decode(n: 1, mesh: Data(tri), at: Data(floats([identity, [2, 0, 0, 5, 0, 2, 0, 0, 0, 0, 2, 0]])))
    check(two.count == 6, "an instance each", two.count)
    check(Array(two.verts[18..<21]) == [50, 0, 0] && Array(two.verts[24..<27]) == [2050, 0, 0] && Array(two.verts[30..<33]) == [50, 2000, 0], "second instance's affine", Array(two.verts[18...]))
    // a mirror turns the triangle over, the normal with it
    let mirror = try PartFrame.decode(n: 1, mesh: Data(tri), at: Data(floats([[-1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0]])))
    check(abs(mirror.verts[5] + 1) < 1e-5, "mirrored: normal turned over", mirror.verts[5])
} catch { check(false, "decode threw", error) }
func throwsDecode(_ n: Int, _ m: [UInt8], _ at: [UInt8]) -> Bool { (try? PartFrame.decode(n: n, mesh: Data(m), at: Data(at))) == nil }
check(throwsDecode(1, tri, Array(floats([identity]).dropLast())), "a placement that is not 48 bytes an instance is refused")
check(throwsDecode(1, tri, []), "no instance is refused")
check(throwsDecode(2, tri, floats([identity])), "a mesh shorter than n is refused")
check(throwsDecode(1, tri + [1], floats([identity])), "bytes left over are refused")
check(throwsDecode(1, tri, floats([[Float.nan] + identity.dropFirst()])), "a non-finite placement is refused")
check(throwsDecode(0, tri, floats([identity])), "no triangles is refused")

// ---- a STEP's streamed frame as the hub sends it: three equal boxes once with their three places, and the same three written out ----
let placedFrame: String = "qQFkcGxvdBgfZTJ8L2J8ZHBhcnRlc3RlcDFhbgxkbWVzaFivg5DoBAAAoAYA1wSfBgDYBAAAAACgBgDXBAAAAJ8GAJAD2ASgBgAAnwYA1wQAAADYBKAGANcEnwYAAKAGAADYBACPAwCfBpADAAAAAACgBo8DAAAAAJ8GAJAD1wSgBgAAnwaP" +
    "AwAAAJADAKAGjwMAnwYAAKAGAJADAJ8GjwPYBAAA1wQAAJADAAAA2AQAjwMAAACQA9cEoAaPAwAAANgEAACQA9cEAI8D2AQAkAMAAGJhdFiQAACAPwAAAIAAAAAAAAAAAAAAAIAAAIA/AAAAgAAAAIAAAAAAAAAAgAAAgD8AAAAAZjp+P2bv" +
    "xT2Krog9AAB6RPVLyr0To34/36bwPAAAAICzI4K9zX4SvYpRfz8AAAAAWvB4P2xHQj4l7wo+AAD6RDj4Sr6AkXo/TLBUPQAAAIDly/u98nyevcBIfT8AAAAAZHJlZnOAZGRvbmUDZWZhY2VzRgICAgICAg=="
let flatFrame: String = "qQFkcGxvdBgfZTJ8L2J8ZHBhcnRlc3RlcDFhbhgkZG1lc2hZAgqDkOgEAACgBgDXBJ8GANgEAAAAAKAGANcEAAAAnwYAkAPYBKAGAACfBgDXBAAAANgEoAYA1wSfBgAAoAYAANgEAI8DAJ8GkAMAAAAAAKAGjwMAAAAAnwYAkAPXBKAGAACf" +
    "Bo8DAAAAkAMAoAaPAwCfBgAAoAYAkAMAnwaPA9gEAADXBAAAkAMAAADYBACPAwAAAJAD1wSgBo8DAAAA2AQAAJAD1wQAjwPYBACQAwAAAPYMGAFv6wSHBjrUBBUANhieBjnVBBY1FZ0GAPwDxATuBTMXnQY50wQWAG7sBIgGbesEhwY0GJ4G" +
    "ADrUBBXBAxCDBo4DJxkANBieBosDKBo1F50GAIgD4wSaBjMXnQaNAygaAMIDD4QGwQMQgwY2Fp4GANgCPbcG0wL8BAQ50wQWAI4DJxk61AQVjQMoGgCIA+MEmgaLAyYaOtYEFQDSAvsEA9EC/AQEjAMnGQD6DDoU3QH1BOkFcswELQBsKpgG" +
    "ccsELmsplwYA5ASmBLgFbSmXBm/JBDAA3gH0BOgF3QHzBOcFbCiWBgByzAQt8QMm5QWEA08xAG4qmAaFA1AyaymXBgCAA/EElAZrJ5UGhQNOMADyAyXmBfEDJuUFbCqYBgCaAnfHBpMCmgUCccsELgCGA00vcMoEL4MDUDIAgAPxBJQGhQNQ" +
    "MnLMBC0AlAKbBQOTApwFBIYDTzFiYXRYMAAAgD8AAAAAAAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAAAAAAIA/AAAAAGRyZWZzgGRkb25lA2VmYWNlc1ICAgICAgICAgICAgICAgICAgI="
do {
    func read(_ s: String) -> [String: Any] { Cbor.decode(Data(base64Encoded: s)!) as! [String: Any] }
    func mesh(_ o: [String: Any]) -> PartGroup? { if case .part(let g, _)? = PartFrame.parse(o) { return g }; return nil }
    let a = read(placedFrame), b = read(flatFrame)
    check(a["n"] as? Int == 12 && (a["at"] as? Data)?.count == 144 && b["n"] as? Int == 36 && (b["at"] as? Data)?.count == 48, "12 triangles at three places, and 36 at one")
    if let m = mesh(a), let w = mesh(b) {
        check(m.count == 108 && m.colors == w.colors, "the count and colours of the flat frame", m.count)
        // the flat frame's corners are rounded to 10 µm, so a placed one is within half of that
        let off = zip(m.verts, w.verts).enumerated().filter { abs($0.element.0 - $0.element.1) > ($0.offset % 6 < 3 ? 5.1 : 0.01) }
        check(m.verts.count == w.verts.count && off.isEmpty, "every corner where the flat frame has it", off.count)
    } else { check(false, "both frames decode") }
}

// ---- the gate tells a part frame (which carries a mesh of its own) from the board's model ----
do {
    let part = Cbor.decode(partFrame(key, id: "0123456789abcdef", n: 1, mesh: tri, at: floats([identity]), refs: ["R1"], done: 1)) as! [String: Any]
    let start = Cbor.decode(partsFrame(key, of: 2, rev: "r1")) as! [String: Any]
    var board: [String: Any] = ["key": key, "n": 1, "mesh": Data(tri)]; board["box3"] = [0, 0, 0, 1, 1, 1]
    check(PlotStore.isPart(part) && PlotStore.isPart(start) && !PlotStore.isPart(board), "part and parts frames are parts, the board's model is not")
    check(!PlotStore.isModel(part) && !PlotStore.isModel(start) && PlotStore.isModel(board), "a part's own mesh is not a board model")
}

// ---- frames through the CBOR reader, and the held list ----
let key = "2|root|a.kicad_pcb"
MainActor.assumeIsolated {
    let store = PartsStore()
    @MainActor func feed(_ d: Data) { if let o = Cbor.decode(d) as? [String: Any], let f = PartFrame.parse(o) { store.apply((o["key"] as? String) ?? "", f) } }
    check(Cbor.decode(partsFrame(key, of: 2, rev: "r1")) != nil, "frame reads")
    feed(partFrame(key, id: "0123456789abcdef", n: 1, mesh: tri, at: floats([identity]), refs: ["R1"], done: 1))
    check(store.parts(key) == nil, "a part with no start is dropped")
    feed(partsFrame(key, of: 2, rev: "r1"))
    check(store.parts(key)?.of == 2 && store.parts(key)?.groups.isEmpty == true && store.parts(key)?.rev == "r1", "start holds nothing yet")
    check(store.parts(key)?.progress == "parts 0/2", "progress at start", store.parts(key)?.progress ?? "nil")
    feed(partFrame(key, id: "0123456789abcdef", n: 1, mesh: tri, at: floats([identity, identity]), refs: ["R1", "R2"], done: 2))
    check(store.parts(key)?.groups.count == 1 && store.parts(key)?.groups[0].count == 6 && store.parts(key)?.done == 2, "a frame is one group of both instances", store.parts(key)?.done ?? -1)
    check(store.parts(key)?.groups[0].at ?? 0 > 0, "arrival time stamped")
    check(store.parts("2|root|other") == nil, "another view's parts are not shown")
    let e = store.parts(key)!.epoch
    feed(partsFrame(key, of: 1, rev: "r2"))
    check(store.parts(key)?.groups.isEmpty == true && store.parts(key)!.epoch != e && store.parts(key)?.rev == "r2", "a new start drops the held parts", store.parts(key)?.groups.count ?? -1)
    feed(partFrame("2|root|other", id: "b123456789abcdef", n: 1, mesh: tri, at: floats([identity]), refs: ["U1"], done: 1))
    check(store.parts(key)?.groups.isEmpty == true, "a part under another key does not join")
    store.reset()
    check(store.frame == nil, "reset (a viewer switch) holds nothing")
}

// ---- a saved board in Split is built from the board's own pieces, not from the schematic's ----
do {
    var held = HeldPieces<String>()
    held.keep("0|/p|", ["track", "pad"]); held.keep("1|/p|", ["wire", "symbol"])   // Split: the schematic came last
    check(held.of("0|/p|") == ["track", "pad"], "a board's change counts in the board's pieces")
    held.keep("0|/p|", ["track 2", "pad"])
    check(held.of("1|/p|") == ["wire", "symbol"], "the schematic keeps its own")
    check(held.of("") == ["track 2", "pad"], "no picture named: the last one")
    check(held.of("0|/q|").isEmpty, "a picture not held gives nothing")
    for i in 1...4 { held.keep("0|/p/\(i)|", ["\(i)"]) }
    check(held.of("1|/p|").isEmpty, "old pictures go")
    held.clear(); check(held.of("").isEmpty, "a new connection holds nothing")
}

// ---- 2D pieces a watch names: the hub sends their names alone ----
do {
    var kept = KeptPieces<String>(most: 3)
    let page = ["0|p|a"]
    func names(_ all: String) -> [String] { kept.opened(page, ["0|/p|a"]); kept.picture("0|/p|a", all.map(String.init)); return kept.names(page) }
    check(kept.take([("a", "A"), ("b", "B"), ("c", "C")], named: []).isEmpty && names("abc") == ["a", "b", "c"], "new pieces are kept")
    let got = kept.take([("d", "D"), ("e", "E")], named: ["a", "b", "x"])
    check(got == ["a": "A", "b": "B"], "named pieces are there though the new ones push them out; one never held is not made up", got)
    check(names("abcde") == ["c", "d", "e"], "the oldest go, and what is gone is not named", names("abcde"))
    _ = kept.take([("c", "C")], named: []); _ = kept.take([("f", "F")], named: [])
    check(names("abcdef") == ["c", "e", "f"], "a piece that came again is new", names("abcdef"))
    check(["board", "schematic", "gerbers", "split", "3d"].allSatisfy { PlotStore.shows2D(kind: $0, path: "") }, "views with a 2D plot")
    check(PlotStore.shows2D(kind: "3d", path: "/p/a.kicad_pcb") && !PlotStore.shows2D(kind: "3d", path: "mech/a.step") && !PlotStore.shows2D(kind: "", path: ""), "a part's model has no board beside it")
}

// ---- a watch names only its own page's pieces: names go up the line ----
do {
    var kept = KeptPieces<String>()
    let big = (0..<900).map { "big\($0)" }, small = ["small", big[3]], sch = ["sheet"]
    _ = kept.take((big + ["small"] + sch).map { ($0, "x") }, named: [])
    func page(_ kind: String, _ path: String = "", board: String = "", project: String = "p") -> [String] { PlotStore.pages(kind: kind, project: project, path: path, board: board) }
    check(kept.names(page("board")).isEmpty, "nothing was seen yet")
    kept.opened(page("board"), ["0|/p|"]); kept.picture("0|/p|", big)
    kept.opened(page("board", "small.kicad_pcb"), ["0|/p|/p/small.kicad_pcb"]); kept.picture("0|/p|/p/small.kicad_pcb", small)
    kept.opened(page("schematic"), ["1|/p|"]); kept.picture("1|/p|", sch)
    check(kept.names(page("3d", "small.kicad_pcb")) == small, "a small board after a big one")
    check(kept.names(page("3d")) == big, "the board's page and its 3D are one")
    check(kept.names(page("board", "new.kicad_pcb")).isEmpty && kept.names(page("board", project: "q")).isEmpty, "a board not seen yet, another project")
    check(Set(kept.names(page("split", board: "small.kicad_pcb"))) == Set(sch + small), "schematic and board side by side")
    kept.opened(page("gerbers"), ["0|/p|/p/mfg"]); kept.picture("0|/p|/p/mfg", sch)
    check(kept.names(page("gerbers")) == sch && kept.names(page("board")) == big, "Gerbers have a board's key and their own page")
    kept.opened(page("3d"), ["2|/p|", "0|/p|"]); kept.picture("0|/p|", small)
    check(kept.names(page("board")) == small, "after a save the new picture counts")
}

// Close to a STEP its solids there are asked for finer, once a place, and never of its rough first picture.
do {
    let key = "2|/r|/r/lid.STEP", box: [Float] = [0, 0, 0, 100_000, 100_000, 100_000]
    let m = PlotMesh(verts: [], colors: [], box: box), rough = PlotMesh(verts: [], colors: [], box: box, rough: true)
    var ask = FinerAsk(), far = Orbit(); far.pivot = SIMD3(50_000, -50_000, 50_000); far.dist = 300_000
    var near = far; near.dist = 20_000
    check(ask.next(far, m, key: key, aspect: 1) == nil && ask.next(near, rough, key: key, aspect: 1) == nil, "far away or rough asks nothing")
    check(ask.next(near, m, key: "2|/r|/r/a.kicad_pcb", aspect: 1) == nil, "a board is as fine as it gets")
    let a = ask.next(near, m, key: key, aspect: 1)
    check(a?.at == [50, -50, 50] && abs((a?.r ?? 0) - 9.459) < 0.01, "the point looked at, in millimetres")
    near.dist = 8_000
    check(ask.next(near, m, key: key, aspect: 1) == nil, "within what was asked for")
    near.dist = 4_000
    check(ask.next(near, m, key: key, aspect: 1) != nil, "much closer: meshed by what is seen")
    check(ask.next(near, m, key: "2|/r|/r/b.step", aspect: 1) != nil, "another model")
}

// Real CBOR through the plot queue, including replies that beat the watch's keys.
MainActor.assumeIsolated {
    let store = PlotStore(), board = "0|/p|", sheet = "1|/p|power", other = "1|/p|io"
    var requests: [String] = []
    func wire(_ key: String, _ id: String, _ previous: String, _ refs: [Any]) -> Data {
        var o: [UInt8] = []
        head(&o, 5, previous.isEmpty ? 4 : 6)
        head(&o, 0, 1); text(&o, "plot"); head(&o, 0, 31); text(&o, key)
        text(&o, "plotId"); text(&o, id)
        if !previous.isEmpty { text(&o, "base"); text(&o, key); text(&o, "baseId"); text(&o, previous) }
        text(&o, "cs"); head(&o, 4, refs.count)
        for ref in refs {
            if let n = ref as? Int { head(&o, 0, n) }
            else if let h = ref as? String { text(&o, h) }
            else { head(&o, 5, 1); text(&o, "h"); text(&o, (ref as! [String])[0]) }
        }
        return Data(o)
    }
    @MainActor func waitFor(_ test: () -> Bool) {
        let deadline = Date().addingTimeInterval(4)
        while !test() && Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        check(test(), "plot queue delivered the expected frame")
    }
    let serial = store.begin("").serial
    store.watchWhole = { requests.append($0) }
    store.shown([board, sheet], of: serial)
    store.receive(wire(board, "b", "", [["trace"]]))
    store.receive(wire(sheet, "a", "", [["wire"]]))
    waitFor { store.frame?.key == sheet }
    store.receive(wire(board, "c", "b", [0]))
    waitFor { store.frame?.chunks.first?.name == "trace" }
    // Skipped a revision: even an in-range index would silently paint the wrong piece.
    store.receive(wire(sheet, "d", "dropped", [0]))
    store.receive(wire(sheet, "e", "d", [0]))
    store.receive(wire(board, "f", "c", [0,0]))
    waitFor { store.frame?.chunks.count == 2 }
    check(requests == [sheet] && store.cachedFrame(sheet)?.badReference == true, "one automatic retry per broken chain")
    store.retry(sheet); check(requests == [sheet, sheet], "manual Retry still sends")
    store.receive(wire(sheet, "full", "", [["pad"]]))
    waitFor { store.frame?.chunks.first?.name == "pad" }
    let pending = store.begin("").serial
    store.watchWhole = { requests.append($0) }
    store.receive(wire(sheet, "late", "", ["evicted"]))
    store.receive(wire(other, "new", "", [["new"]]))
    store.shown([other], of: pending)
    waitFor { store.frame?.key == other }
    check(requests.count == 2, "a stale sheet cannot spend the new watch's retry")
    store.reset(); store.shown([sheet], of: pending)
    check(!store.current(pending) && store.frame == nil, "reset invalidates outstanding watch replies")
    var cache = KeptPieces<String>()
    _ = cache.take([("pad", "old")], named: [])
    cache.opened(["1|p|power"], [sheet]); cache.picture(sheet, ["pad"])
    _ = cache.offer(["1|p|power"])
    _ = cache.take((0...1024).map { (String($0), "new") }, named: [])
    check(cache.take([], named: ["pad"])["pad"] == "old", "late large frame cannot evict an outstanding offer")
}

// ---- PlotStore.keys preserves Unix and Windows absolute paths without prepending root ----
MainActor.assumeIsolated {
    let winRoot = "C:\\work\\proj"
    check(PlotStore.keys(kind: "board", root: winRoot, path: "C:\\work\\proj\\a.kicad_pcb") == ["0|\(winRoot)|C:\\work\\proj\\a.kicad_pcb"], "keys keeps Windows backslash path")
    check(PlotStore.keys(kind: "board", root: winRoot, path: "C:/work/proj/a.kicad_pcb") == ["0|\(winRoot)|C:/work/proj/a.kicad_pcb"], "keys keeps Windows forward-slash path")
    check(PlotStore.keys(kind: "board", root: winRoot, path: "\\\\server\\share\\a.kicad_pcb") == ["0|\(winRoot)|\\\\server\\share\\a.kicad_pcb"], "keys keeps UNC path")
    check(PlotStore.keys(kind: "schematic", root: winRoot, path: "sch/sub.kicad_sch") == ["1|\(winRoot)|\(winRoot)/sch/sub.kicad_sch"], "keys joins relative path onto root")
}


do {
    var kept = KeptPieces<String>(most: 3)
    let keys = ["a", "b", "c", "d", "e"]
    _ = kept.take([("a", "A"), ("b", "B"), ("c", "C")], named: [])
    let prior = kept.take([("a", "1"), ("d", "D"), ("b", "2"), ("a", "3")], named: keys)
    check(prior == ["a": "A", "b": "B", "c": "C"], "resolve against the preceding picture")
    check(kept.take([("e", "E")], named: keys) == ["a": "3", "b": "2", "d": "D"], "last value wins")
    check(kept.take([], named: keys) == ["a": "3", "b": "2", "e": "E"], "last occurrence sets eviction order")
}
print("plot parts: \(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
