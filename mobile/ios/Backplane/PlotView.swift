import MetalKit
import simd
import SwiftUI

// The board viewer uploads the plot once. Gestures change the transform.
// Frames are drawn on demand while a finger
// moves, a fade runs or a fling coasts, and never otherwise.

private struct Uniforms {
    var size: SIMD2<Float>
    var off: SIMD2<Float>
    var scale: Float
    var fade: Float
    var z: Float = 0
    var focal: Float = 0
    var color: SIMD4<Float>
    var mvp = matrix_identity_float4x4
    var light = SIMD4<Float>(0, 0, 1, 0)
    var eye = SIMD4<Float>(0, 0, 0, 0)
    var right = SIMD4<Float>(1, 0, 0, 0)
    var up = SIMD4<Float>(0, 0, 1, 0)
    var forward = SIMD4<Float>(0, 1, 0, 0)
    var thermal = SIMD4<Float>(0, 25, 0, 0)
}

// one layer's share of the buffers: capsules and fill vertices, the chunks
// already shown first, then those fading in
private struct LayerDraw {
    var layer: Int
    var color: SIMD4<Float>
    var caps: Range<Int>
    var freshCaps: Range<Int>
    var tris: Range<Int>
    var freshTris: Range<Int>
}

@MainActor
final class PlotRenderer: NSObject, MTKViewDelegate {
    let device: MTLDevice
    private let queue: MTLCommandQueue
    private let lib: MTLLibrary
    private var pipes: [String: MTLRenderPipelineState] = [:]
    private let plain, stencilWrite, stencilCover, depthRead, depthWrite, depthStencilWrite, depthStencilCover: MTLDepthStencilState
    private var capBuf, triBuf, meshBuf, colorBuf, edgeBuf, slabBuf, colorSlab: MTLBuffer?
    private var layers: [LayerDraw] = []
    private var lastMeshDraw: MTLCommandBuffer?
    private var meshCount = 0
    private var edgeCount = 0
    private(set) var meshBodies: [MeshBody] = []
    var hiddenBodies: Set<Int> = []
    var shadingMode: CADShadingMode = .shaded
    // the parts: one buffer that grows by appending, a range per arrived group (never the board's buffer)
    private var partBuf, partColors: MTLBuffer?
    private var partCapacity = 0     // vertices
    private var partCount = 0        // vertices held
    private var partRanges: [(start: Int, count: Int, at: Double)] = []
    private var partEpoch = -1
    /// Pieces drawn once more over the plot, in one colour
    private struct Lit { var caps: MTLBuffer?; var tris: MTLBuffer?; var count = (0, 0); var layer = -1 }
    /// what was picked or found, what was boxed, what an agent works on
    private var picked = Lit(), boxed = Lit(), worked = Lit()
    private var slabCount = 0
    private var cov, stencil, depth, msColor, msDepth, msCov, msStencil: MTLTexture?
    // the model's multisampling (4x where the GPU has it)
    private let samples: Int
    var bg = SIMD4<Float>(0, 0, 0, 1)
    // the 3D viewers' gradient, sRGB 0 to 1 (Settings > Appearance; the 2D plot keeps the hub's bg)
    var ground = (top: SIMD4<Float>(0, 0, 0, 1), bottom: SIMD4<Float>(0, 0, 0, 1))
    private struct Ground { var top: SIMD4<Float>; var bottom: SIMD4<Float>; var size: SIMD2<Float> }
    // the gradient under the model, first in a pass that clears (no depth test, no depth write)
    private func drawGround(_ e: MTLRenderCommandEncoder, _ w: Int, _ h: Int, samples n: Int) {
        var g = Ground(top: ground.top, bottom: ground.bottom, size: SIMD2(Float(w), Float(h)))
        e.setRenderPipelineState(pipe("quad_v", "ground_f", cov: false, three: true, samples: n))
        e.setDepthStencilState(plain)
        e.setFragmentBytes(&g, length: MemoryLayout<Ground>.stride, index: 0)
        e.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
    }
    // each layer's colour on the viewer's light ground (empty: the chunks' own)
    var look: [UInt32] = []
    // the layers the user turned off, a bit each
    var hiddenLayers: UInt32 = 0
    func shown(_ layer: Int) -> Bool { layer < 0 || layer > 31 || (hiddenLayers >> UInt32(layer)) & 1 == 0 }
    // the layer focus: layers drawn at a quarter, a bit
    // each, and the active one, drawn after the rest (255 none)
    var dimLayers: UInt32 = 0
    var liftLayer = 255
    func dimmed(_ layer: Int) -> Bool { layer >= 0 && layer <= 31 && (dimLayers >> UInt32(layer)) & 1 == 1 }
    private func tint(_ l: LayerDraw) -> SIMD4<Float> {
        var c = l.color
        if dimmed(l.layer) { c.w *= 0.25 }
        return c
    }
    // 2D view: pixels per micrometre and where 0,0 lands, in points
    var scale: Float = 0.01
    var off = SIMD2<Float>(0, 0)
    var fade: Float = 1
    var moving2D = false
    private var frames2D = PlotFrameGate.ready
    // 3D
    var three = false
    var orbit = Orbit()
    var thermal = SIMD4<Float>(0, 25, 0, 0)
    var thick: Float = 1600
    var top: [Int] = []
    var bottom: [Int] = []

    private static var compiled: MTLLibrary?

    private static func library(_ d: MTLDevice) -> MTLLibrary? {
        if let l = compiled { return l }
        do {
            compiled = try d.makeLibrary(source: PlotShaders.source, options: nil)
        } catch {
            NSLog("plot shaders: %@", "\(error)")
        }
        return compiled
    }

    init?(view: MTKView) {
        guard let d = MTLCreateSystemDefaultDevice(), let q = d.makeCommandQueue(), let l = Self.library(d) else { return nil }
        device = d
        queue = q
        lib = l
        view.device = d
        view.colorPixelFormat = .bgra8Unorm
        samples = [4, 2].first { d.supportsTextureSampleCount($0) } ?? 1
        func ds(_ f: (MTLDepthStencilDescriptor) -> Void) -> MTLDepthStencilState { let x = MTLDepthStencilDescriptor(); f(x); return d.makeDepthStencilState(descriptor: x)! }
        // nonzero winding: counter-clockwise triangles count up, others down
        func windUp(_ x: MTLDepthStencilDescriptor) {
            let up = MTLStencilDescriptor(), down = MTLStencilDescriptor()
            up.depthStencilPassOperation = .incrementWrap
            down.depthStencilPassOperation = .decrementWrap
            x.frontFaceStencil = up
            x.backFaceStencil = down
        }
        // cover where the count is not zero, and zero it again
        func cover(_ x: MTLDepthStencilDescriptor) {
            let s = MTLStencilDescriptor()
            s.stencilCompareFunction = .notEqual
            s.depthStencilPassOperation = .zero
            x.frontFaceStencil = s
            x.backFaceStencil = s
        }
        plain = ds { _ in }
        stencilWrite = ds(windUp)
        stencilCover = ds(cover)
        depthRead = ds { $0.depthCompareFunction = .lessEqual }
        depthWrite = ds { $0.depthCompareFunction = .less; $0.isDepthWriteEnabled = true }
        depthStencilWrite = ds { $0.depthCompareFunction = .lessEqual; windUp($0) }
        depthStencilCover = ds { $0.depthCompareFunction = .lessEqual; cover($0) }
        super.init()
    }

    // a pipeline: vertex and fragment functions, the target (coverage or
    // the frame), writing or not, blending by max (coverage) or over; in 3D
    // with depth
    private func pipe(_ v: String, _ f: String, cov: Bool, write: Bool = true, three: Bool, samples n: Int = 1) -> MTLRenderPipelineState {
        let key = "\(v)|\(f)|\(cov)|\(write)|\(three)|\(n)"
        if let p = pipes[key] { return p }
        let p = MTLRenderPipelineDescriptor()
        p.vertexFunction = lib.makeFunction(name: v)
        p.fragmentFunction = lib.makeFunction(name: f)
        let c = p.colorAttachments[0]!
        c.pixelFormat = cov ? .r8Unorm : .bgra8Unorm
        c.writeMask = write ? .all : []
        if write && f != "mesh_f" {  // mesh_fa blends
            c.isBlendingEnabled = true
            if cov {
                c.rgbBlendOperation = .max
                c.alphaBlendOperation = .max
                c.sourceRGBBlendFactor = .one
                c.destinationRGBBlendFactor = .one
                c.sourceAlphaBlendFactor = .one
                c.destinationAlphaBlendFactor = .one
            } else {
                c.sourceRGBBlendFactor = .one
                c.sourceAlphaBlendFactor = .one
                c.destinationRGBBlendFactor = .oneMinusSourceAlpha
                c.destinationAlphaBlendFactor = .oneMinusSourceAlpha
            }
        }
        if n > 1 && !cov {
            // the model's multisampled pass: depth, no stencil
            p.rasterSampleCount = n
            p.depthAttachmentPixelFormat = .depth32Float
        } else if cov && n > 1 && !three {
            // 2D coverage pass with hardware MSAA: crisp anti-aliased polygon fills (pads, zones, symbols)
            p.rasterSampleCount = n
            p.stencilAttachmentPixelFormat = .stencil8
        } else if three {
            p.depthAttachmentPixelFormat = .depth32Float_stencil8
            p.stencilAttachmentPixelFormat = .depth32Float_stencil8
        } else if cov {
            p.stencilAttachmentPixelFormat = .stencil8
        }
        let s = try! device.makeRenderPipelineState(descriptor: p)
        pipes[key] = s
        return s
    }

    private func buffer(_ a: [Float]) -> MTLBuffer? {
        a.isEmpty ? nil : device.makeBuffer(bytes: a, length: a.count * 4, options: .storageModeShared)
    }

    // a plot's chunks into two buffers, layer by layer (the hub sends them
    // in paint order)
    func load(_ chunks: [PlotChunk], fresh: Set<Int>) {
        var caps: [Float] = [], tris: [Float] = []
        caps.reserveCapacity(chunks.reduce(0) { $0 + $1.caps.count })
        tris.reserveCapacity(chunks.reduce(0) { $0 + $1.tris.count })
        var out: [LayerDraw] = []
        var i = 0
        while i < chunks.count {
            let first = chunks[i]
            var j = i
            while j < chunks.count, chunks[j].layer == first.layer, chunks[j].own == first.own,
                  !first.own || (chunks[j].color == first.color && chunks[j].alpha == first.alpha) { j += 1 }
            let c0 = caps.count / 5, t0 = tris.count / 2
            for k in i..<j where !fresh.contains(k) { caps += chunks[k].caps; tris += chunks[k].tris }
            let c1 = caps.count / 5, t1 = tris.count / 2
            for k in i..<j where fresh.contains(k) { caps += chunks[k].caps; tris += chunks[k].tris }
            let rgb = !first.own && first.layer >= 0 && first.layer < look.count ? look[first.layer] : first.color
            out.append(LayerDraw(layer: first.layer,
                color: SIMD4(Float((rgb >> 16) & 255) / 255, Float((rgb >> 8) & 255) / 255, Float(rgb & 255) / 255, first.alpha),
                caps: c0..<c1, freshCaps: c1..<(caps.count / 5), tris: t0..<t1, freshTris: t1..<(tris.count / 2)))
            i = j
        }
        capBuf = buffer(caps)
        triBuf = buffer(tris)
        layers = out
    }

    private func reuseBuffer(_ existing: MTLBuffer?, bytes: UnsafeRawPointer, length: Int) -> MTLBuffer? {
        guard length > 0 else { return nil }
        if let buf = existing, buf.length >= length, buf.length <= max(length * 2, 65_536) {
            memcpy(buf.contents(), bytes, length)
            return buf
        }
        return device.makeBuffer(bytes: bytes, length: length, options: .storageModeShared)
    }

    func load(mesh m: PlotMesh?) {
        // Draws share one queue. If the last reader is still in flight, let Metal
        // retain its buffers and allocate fresh ones without waiting on the UI thread.
        if let lastMeshDraw, lastMeshDraw.status != .completed {
            meshBuf = nil; colorBuf = nil; edgeBuf = nil
        }
        lastMeshDraw = nil
        guard let m, !m.colors.isEmpty else {
            meshBuf = nil; colorBuf = nil; edgeBuf = nil; meshCount = 0; edgeCount = 0; meshBodies = []
            return
        }
        meshBuf = m.verts.isEmpty ? nil : m.verts.withUnsafeBytes { reuseBuffer(meshBuf, bytes: $0.baseAddress!, length: $0.count) }
        colorBuf = m.colors.withUnsafeBytes { reuseBuffer(colorBuf, bytes: $0.baseAddress!, length: $0.count) }
        edgeBuf = m.edges.isEmpty ? nil : m.edges.withUnsafeBytes { reuseBuffer(edgeBuf, bytes: $0.baseAddress!, length: $0.count) }
        meshCount = m.colors.count
        edgeCount = m.edges.count / 6
        meshBodies = m.bodies
    }

    /// The parts held: groups past the ones already in the buffer are appended; another epoch (the parts started again) starts over.
    func load(parts p: PartsFrame?) {
        guard let p else { partRanges = []; partCount = 0; partEpoch = -1; return }
        if p.epoch != partEpoch || p.groups.count < partRanges.count { partRanges = []; partCount = 0; partEpoch = p.epoch }
        for g in p.groups[partRanges.count...] where g.count > 0 {
            let need = partCount + g.count
            if need > partCapacity {
                let cap = max(need, partCapacity * 2, 4096)
                let nb = device.makeBuffer(length: cap * 24, options: .storageModeShared)
                let nc = device.makeBuffer(length: cap * 4, options: .storageModeShared)
                if let nb, let nc {
                    if let partBuf, let partColors, partCount > 0 {
                        memcpy(nb.contents(), partBuf.contents(), partCount * 24)
                        memcpy(nc.contents(), partColors.contents(), partCount * 4)
                    }
                    partBuf = nb; partColors = nc; partCapacity = cap
                } else { return }
            }
            g.verts.withUnsafeBytes { memcpy(partBuf!.contents() + partCount * 24, $0.baseAddress!, g.verts.count * 4) }
            g.colors.withUnsafeBytes { memcpy(partColors!.contents() + partCount * 4, $0.baseAddress!, g.count * 4) }
            partRanges.append((partCount, g.count, g.at))
            partCount = need
        }
        // groups with no triangles still take their place in the order
        while partRanges.count < p.groups.count { partRanges.append((partCount, 0, p.groups[partRanges.count].at)) }
    }

    /// Whether some part is still fading in at `now` (the display link runs while so)
    func fading(_ now: Double) -> Bool { partRanges.contains { $0.count > 0 && now - $0.at < PartFade.ms / 1000 } }

    // the board as a plain slab (before its model arrives)
    func slab(_ box: [Float], color: UInt32) {
        guard box.count == 4 else { slabBuf = nil; slabCount = 0; return }
        let (x0, y0, x1, y1, z0, z1) = (box[0], box[1], box[2], box[3], Float(0), thick)
        let p: [SIMD3<Float>] = [SIMD3(x0, y0, z0), SIMD3(x1, y0, z0), SIMD3(x1, y1, z0), SIMD3(x0, y1, z0),
                                 SIMD3(x0, y0, z1), SIMD3(x1, y0, z1), SIMD3(x1, y1, z1), SIMD3(x0, y1, z1)]
        let faces = [[0, 1, 2, 3], [4, 5, 6, 7], [0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]]
        var v: [Float] = [], c: [UInt32] = []
        for f in faces {
            let n = simd_normalize(simd_cross(p[f[1]] - p[f[0]], p[f[2]] - p[f[0]]))
            for k in [0, 1, 2, 0, 2, 3] { let q = p[f[k]]; v += [q.x, q.y, q.z, n.x, n.y, n.z]; c.append(color) }
        }
        slabBuf = buffer(v)
        colorSlab = device.makeBuffer(bytes: c, length: c.count * 4, options: .storageModeShared)
        slabCount = c.count
    }

    private func lit(_ pieces: [(PlotChunk, PlotChunk.Piece)]) -> Lit {
        var caps = [Float](), tris = [Float]()
        for (c, p) in pieces {
            caps.append(contentsOf: c.caps[(p.caps.lowerBound * 5)..<(p.caps.upperBound * 5)])
            tris.append(contentsOf: c.tris[(p.tris.lowerBound * 6)..<(p.tris.upperBound * 6)])
        }
        return Lit(caps: buffer(caps), tris: buffer(tris), count: (caps.count / 5, tris.count / 2), layer: pieces.first?.0.layer ?? -1)
    }
    // the picked piece, drawn bright over everything
    func highlight(_ pieces: [(PlotChunk, PlotChunk.Piece)]) { picked = lit(pieces) }
    func highlight(boxed pieces: [(PlotChunk, PlotChunk.Piece)]) { boxed = lit(pieces) }
    func highlight(worked pieces: [(PlotChunk, PlotChunk.Piece)]) { worked = lit(pieces) }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        cov = nil
    }

    private func targets(_ w: Int, _ h: Int) {
        if let c = cov, c.width == w, c.height == h { return }
        func tex(_ f: MTLPixelFormat, _ u: MTLTextureUsage, _ m: MTLStorageMode, samples n: Int = 1) -> MTLTexture? {
            let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: f, width: w, height: h, mipmapped: false)
            d.usage = u
            d.storageMode = m
            if n > 1 {
                d.textureType = .type2DMultisample
                d.sampleCount = n
            }
            return device.makeTexture(descriptor: d)
        }
        cov = tex(.r8Unorm, [.renderTarget, .shaderRead], .private)
        stencil = tex(.stencil8, .renderTarget, .memoryless)
        depth = tex(.depth32Float_stencil8, .renderTarget, .private)
        if samples > 1 {
            msColor = tex(.bgra8Unorm, .renderTarget, .memoryless, samples: samples)
            msDepth = tex(.depth32Float, .renderTarget, .memoryless, samples: samples)
            msCov = tex(.r8Unorm, .renderTarget, .memoryless, samples: samples)
            msStencil = tex(.stencil8, .renderTarget, .memoryless, samples: samples)
        }
    }

    private func frame(_ cb: MTLCommandBuffer, _ t: MTLTexture, clear: Bool, depth d: Bool, depthLoad: Bool = false, _ f: (MTLRenderCommandEncoder) -> Void) {
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = t
        pass.colorAttachments[0].loadAction = clear ? .clear : .load
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(bg.x), green: Double(bg.y), blue: Double(bg.z), alpha: 1)
        pass.colorAttachments[0].storeAction = .store
        if d {
            pass.depthAttachment.texture = depth
            pass.depthAttachment.loadAction = .clear
            pass.depthAttachment.clearDepth = 1
            pass.depthAttachment.storeAction = .store
            pass.stencilAttachment.texture = depth
            pass.stencilAttachment.loadAction = .clear
            pass.stencilAttachment.storeAction = .store
        }
        if depthLoad {
            pass.depthAttachment.texture = depth
            pass.depthAttachment.loadAction = .load
            pass.depthAttachment.storeAction = .dontCare
            pass.stencilAttachment.texture = depth
            pass.stencilAttachment.loadAction = .load
            pass.stencilAttachment.storeAction = .dontCare
        }
        guard let e = cb.makeRenderCommandEncoder(descriptor: pass) else { return }
        f(e)
        e.endEncoding()
    }

    // one layer's coverage (fills by stencil, then capsules), laid over the frame
    private func layer(_ cb: MTLCommandBuffer, _ drawable: MTLTexture, _ u: inout Uniforms, color: SIMD4<Float>,
                       caps: [(MTLBuffer?, Range<Int>, Float)], tris: [(MTLBuffer?, Range<Int>, Float)]) {
        guard caps.contains(where: { !$0.1.isEmpty }) || tris.contains(where: { !$0.1.isEmpty }) else { return }
        let useMsaa2D = !three && !moving2D && samples > 1 && msCov != nil && msStencil != nil
        let covSamples = useMsaa2D ? samples : 1
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = useMsaa2D ? msCov : cov
        pass.colorAttachments[0].resolveTexture = useMsaa2D ? cov : nil
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        pass.colorAttachments[0].storeAction = useMsaa2D ? .multisampleResolve : .store
        if three {
            pass.depthAttachment.texture = depth
            pass.depthAttachment.loadAction = .load
            pass.depthAttachment.storeAction = .store
            pass.stencilAttachment.texture = depth
        } else {
            pass.stencilAttachment.texture = useMsaa2D ? msStencil : stencil
        }
        pass.stencilAttachment.loadAction = .clear
        pass.stencilAttachment.storeAction = three ? .store : .dontCare
        guard let e = cb.makeRenderCommandEncoder(descriptor: pass) else { return }
        e.setFrontFacing(.counterClockwise)
        e.setCullMode(.none)
        let fillV = three ? "fill3_v" : "fill_v", capV = three ? "cap3_v" : "cap_v"
        for (b, r, f) in tris where !r.isEmpty && b != nil {
            u.fade = f
            e.setVertexBuffer(b, offset: r.lowerBound * 8, index: 0)
            e.setVertexBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
            e.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
            e.setRenderPipelineState(pipe(fillV, "fill_f", cov: true, write: false, three: three, samples: covSamples))
            e.setDepthStencilState(three ? depthStencilWrite : stencilWrite)
            e.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: r.count)
            // The stencil already identifies exactly which samples belong to
            // this group. Cover and clear them once, retaining its fade. Only
            // the depth-tested 3D pass needs the original triangle positions.
            e.setRenderPipelineState(pipe(three ? fillV : "quad_v", "fill_f", cov: true, three: three, samples: covSamples))
            e.setDepthStencilState(three ? depthStencilCover : stencilCover)
            e.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: three ? r.count : 3)
        }
        e.setRenderPipelineState(pipe(capV, "cap_f", cov: true, three: three, samples: covSamples))
        e.setDepthStencilState(three ? depthRead : plain)
        for (b, r, f) in caps where !r.isEmpty && b != nil {
            u.fade = f
            e.setVertexBuffer(b, offset: r.lowerBound * 20, index: 0)
            e.setVertexBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
            e.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
            e.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: r.count)
        }
        e.endEncoding()
        frame(cb, drawable, clear: false, depth: false) { q in
            u.color = color
            q.setRenderPipelineState(pipe("quad_v", "quad_f", cov: false, three: false))
            q.setFragmentTexture(cov, index: 0)
            q.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
            q.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        }
    }

    private func draws(_ l: LayerDraw) -> ([(MTLBuffer?, Range<Int>, Float)], [(MTLBuffer?, Range<Int>, Float)]) {
        ([(capBuf, l.caps, 1), (capBuf, l.freshCaps, fade)], [(triBuf, l.tris, 1), (triBuf, l.freshTris, fade)])
    }

    private func hi(_ cb: MTLCommandBuffer, _ t: MTLTexture, _ u: inout Uniforms, _ lit: Lit, agent: Bool = false) {
        guard lit.count.0 + lit.count.1 > 0 else { return }
        // white on a dark page; on a light page white only fades the lit piece away, so there it is the accent blue
        let light = 0.299 * bg.x + 0.587 * bg.y + 0.114 * bg.z > 0.5
        let color = agent ? (light ? SIMD4<Float>(0.12, 0.44, 0.82, 0.8) : SIMD4<Float>(0.37, 0.70, 1, 0.8)) : (light ? SIMD4<Float>(1, 0.55, 0.02, 1) : SIMD4<Float>(1, 0.88, 0.2, 1))
        layer(cb, t, &u, color: color, caps: [(lit.caps, 0..<lit.count.0, 1)], tris: [(lit.tris, 0..<lit.count.1, 1)])
    }

    func draw(in view: MTKView) {
        let w = Int(view.drawableSize.width), h = Int(view.drawableSize.height)
        guard w > 0, h > 0 else { return }
        // Never wait for a drawable behind our own stale pan or fling poses.
        // The completion callback requests the latest state on the main actor.
        guard three || frames2D.begin() else { return }
        guard let drawable = view.currentDrawable, let cb = queue.makeCommandBuffer() else {
            if !three { _ = frames2D.finish() }
            return
        }
        if !three {
            cb.addCompletedHandler { [weak self, weak view] _ in
                DispatchQueue.main.async { [weak self, weak view] in
                    guard let self, self.frames2D.finish(), let view, view.window != nil else { return }
                    view.setNeedsDisplay()
                }
            }
        }
        encode(cb, drawable.texture, w, h, Float(view.contentScaleFactor))
        if three && meshCount > 0 { lastMeshDraw = cb }
        cb.present(drawable)
        cb.commit()
    }

    /// The view as it is now, drawn once more off the screen: what a selection's picture is cut from. Nothing of the system's bars or our own is in it.
    func still(_ w: Int, _ h: Int, _ k: Float) -> CGImage? {
        guard w > 0, h > 0, let cb = queue.makeCommandBuffer() else { return nil }
        let d = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: w, height: h, mipmapped: false)
        d.usage = [.renderTarget, .shaderRead]
        d.storageMode = .private
        let row = (w * 4 + 255) / 256 * 256
        guard let t = device.makeTexture(descriptor: d), let out = device.makeBuffer(length: row * h, options: .storageModeShared) else { return nil }
        let moving = moving2D, faded = fade
        moving2D = false; fade = 1
        encode(cb, t, w, h, k)
        moving2D = moving; fade = faded
        guard let blit = cb.makeBlitCommandEncoder() else { return nil }
        blit.copy(from: t, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0), sourceSize: MTLSize(width: w, height: h, depth: 1),
                  to: out, destinationOffset: 0, destinationBytesPerRow: row, destinationBytesPerImage: row * h)
        blit.endEncoding()
        cb.commit()
        cb.waitUntilCompleted()
        guard cb.status == .completed, let data = CGDataProvider(data: Data(bytes: out.contents(), count: row * h) as CFData) else { return nil }
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        return CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: row, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                       bitmapInfo: info, provider: data, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    private func encode(_ cb: MTLCommandBuffer, _ t: MTLTexture, _ w: Int, _ h: Int, _ k: Float) {
        targets(w, h)
        // Compute 2D camera centre in Double so (p - camCenter) * scale stays float32-exact at 200x zoom
        let sPx = Double(scale) * Double(k)
        let camCenter = sPx > 0
            ? SIMD2<Float>(Float((Double(w) * 0.5 - Double(off.x) * Double(k)) / sPx),
                           Float((Double(h) * 0.5 - Double(off.y) * Double(k)) / sPx))
            : SIMD2<Float>(0, 0)
        var u = Uniforms(size: SIMD2(Float(w), Float(h)), off: camCenter, scale: scale * k, fade: 1, color: .zero)
        if three {
            let lightBg: Float = (0.299 * ground.top.x + 0.587 * ground.top.y + 0.114 * ground.top.z) > 0.5 ? 1.0 : 0.0
            u.mvp = orbit.mvp(Float(w) / Float(h))
            u.focal = orbit.ortho
                ? (1 / max(orbit.unit(Float(h)), 1e-6))
                : (1 / tan(orbit.fov * .pi / 360) * Float(h) / 2)
            u.eye = SIMD4(orbit.eye, orbit.ortho ? 1.0 : 0.0)
            u.right = SIMD4(orbit.r, Float(shadingMode.rawValue))
            u.up = SIMD4(orbit.u, lightBg)
            u.forward = SIMD4(orbit.f, 0)
            u.thermal = thermal
            // the model (or a slab) with depth, then the faces' layers over it
            let useMesh = meshCount > 0
            let (mb, cbuf, mc) = useMesh ? (meshBuf, colorBuf, meshCount) : (slabBuf, colorSlab, slabCount)
            let isXray = useMesh && shadingMode == .xray
            let isWire = useMesh && shadingMode == .wire
            let isEdges = useMesh && shadingMode == .edges && edgeCount > 0 && edgeBuf != nil
            let meshFrag = isXray ? "mesh_fxray" : isWire ? "mesh_fwire" : "mesh_f"
            let modelDepthState = isXray ? plain : depthWrite
            let now = CACurrentMediaTime()
            var solidGroups = 0
            while solidGroups < partRanges.count, now - partRanges[solidGroups].at >= PartFade.ms / 1000 { solidGroups += 1 }
            let opaque = solidGroups < partRanges.count ? partRanges[solidGroups].start : partCount
            func drawEdges(_ e: MTLRenderCommandEncoder, _ ep: MTLRenderPipelineState) {
                guard isEdges, let eb = edgeBuf else { return }
                e.setFrontFacing(.counterClockwise)
                e.setCullMode(.none)
                e.setDepthStencilState(depthRead)
                e.setRenderPipelineState(ep)
                e.setVertexBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                e.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                if !hiddenBodies.isEmpty && !meshBodies.isEmpty {
                    for b in meshBodies where !hiddenBodies.contains(b.id) && b.edgeCount > 0 {
                        e.setVertexBuffer(eb, offset: b.edgeStart * 24, index: 0)
                        e.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: b.edgeCount)
                    }
                } else {
                    e.setVertexBuffer(eb, offset: 0, index: 0)
                    e.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: edgeCount)
                }
            }
            func model(_ e: MTLRenderCommandEncoder, _ p: MTLRenderPipelineState, _ ds: MTLDepthStencilState) {
                e.setFrontFacing(.counterClockwise)
                e.setCullMode(.none)
                e.setDepthStencilState(ds)
                e.setRenderPipelineState(p)
                e.setVertexBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                e.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                guard mc > 0, let mb, let cbuf else { return }
                e.setVertexBuffer(mb, offset: 0, index: 0)
                e.setVertexBuffer(cbuf, offset: 0, index: 2)
                if useMesh && !hiddenBodies.isEmpty && !meshBodies.isEmpty {
                    for b in meshBodies where !hiddenBodies.contains(b.id) && b.vertexCount > 0 {
                        e.drawPrimitives(type: .triangle, vertexStart: b.vertexStart, vertexCount: b.vertexCount)
                    }
                } else {
                    e.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: mc)
                }
                // the parts that have finished fading (arrival order, so they are a prefix), with the opaque model
                if opaque > 0, let pb = partBuf, let pc = partColors {
                    e.setVertexBuffer(pb, offset: 0, index: 0)
                    e.setVertexBuffer(pc, offset: 0, index: 2)
                    e.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: opaque)
                }
            }
            if samples > 1, let mcol = msColor, let mdep = msDepth {
                // multisampled and resolved into the frame; the layers test
                // against the model's depth drawn again single-sampled
                let pass = MTLRenderPassDescriptor()
                pass.colorAttachments[0].texture = mcol
                pass.colorAttachments[0].resolveTexture = t
                pass.colorAttachments[0].loadAction = .clear
                pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(bg.x), green: Double(bg.y), blue: Double(bg.z), alpha: 1)
                pass.colorAttachments[0].storeAction = .multisampleResolve
                pass.depthAttachment.texture = mdep
                pass.depthAttachment.loadAction = .clear
                pass.depthAttachment.clearDepth = 1
                pass.depthAttachment.storeAction = .dontCare
                let ms = pipe("mesh_v", meshFrag, cov: false, three: true, samples: samples)
                let ems = isEdges ? pipe("edge3_v", "edge3_f", cov: false, three: true, samples: samples) : nil
                if let e = cb.makeRenderCommandEncoder(descriptor: pass) {
                    drawGround(e, w, h, samples: samples)
                    model(e, ms, modelDepthState)
                    if let ems { drawEdges(e, ems) }
                    e.endEncoding()
                }
                if !isXray && !isWire {
                    let dp = pipe("mesh_v", "mesh_f", cov: false, write: false, three: true)
                    frame(cb, t, clear: false, depth: true) { e in model(e, dp, depthWrite) }
                } else {
                    // Clear depth buffer so back-side PCB 3D layers / fading parts aren't occluded in X-Ray/Wire.
                    frame(cb, t, clear: false, depth: true) { _ in }
                }
            } else {
                let mp = pipe("mesh_v", meshFrag, cov: false, three: true)
                let emp = isEdges ? pipe("edge3_v", "edge3_f", cov: false, three: true) : nil
                frame(cb, t, clear: true, depth: true) { e in
                    drawGround(e, w, h, samples: 1)
                    model(e, mp, modelDepthState)
                    if let emp { drawEdges(e, emp) }
                }
            }
            // the board's layers lie on a plain slab until its model comes,
            // which has its own mask, silk and pads (a picked piece still shows)
            for (face, z) in [(top, thick + 40), (bottom, Float(-40))] {
                u.z = z
                for id in face where meshCount == 0 {
                    for l in layers where l.layer == id && shown(l.layer) {
                        let (c, tr) = draws(l)
                        layer(cb, t, &u, color: l.color, caps: c, tris: tr)
                    }
                }
                if face.contains(picked.layer) { hi(cb, t, &u, picked) }
            }
            // the parts still fading: blended over everything drawn, tested against the depth, not written to it
            if solidGroups < partRanges.count, let pb = partBuf, let pc = partColors {
                let fp = pipe("mesh_v", "mesh_fa", cov: false, three: true)
                frame(cb, t, clear: false, depth: false, depthLoad: true) { e in
                    e.setFrontFacing(.counterClockwise)
                    e.setCullMode(.none)
                    e.setDepthStencilState(depthRead)
                    e.setRenderPipelineState(fp)
                    e.setVertexBuffer(pb, offset: 0, index: 0)
                    e.setVertexBuffer(pc, offset: 0, index: 2)
                    for r in partRanges[solidGroups...] where r.count > 0 {
                        u.fade = PartFade.alpha(now - r.at)
                        e.setVertexBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                        e.setFragmentBytes(&u, length: MemoryLayout<Uniforms>.stride, index: 1)
                        e.drawPrimitives(type: .triangle, vertexStart: r.start, vertexCount: r.count)
                    }
                }
            }
        } else {
            frame(cb, t, clear: true, depth: false) { _ in }
            // the active layer on top, as KiCad draws it
            for l in layers where shown(l.layer) && l.layer != liftLayer {
                let (c, tr) = draws(l)
                layer(cb, t, &u, color: tint(l), caps: c, tris: tr)
            }
            for l in layers where shown(l.layer) && l.layer == liftLayer {
                let (c, tr) = draws(l)
                layer(cb, t, &u, color: tint(l), caps: c, tris: tr)
            }
            hi(cb, t, &u, worked, agent: true)
            hi(cb, t, &u, boxed)
            hi(cb, t, &u, picked)
        }
    }
}

/// Lightweight bridge letting SwiftUI CAD HUD controls drive a live `PlotCanvas`.
@MainActor
final class PlotCameraController {
    weak var canvas: PlotCanvas?
    var onTriadChanged: ((OrbitTriad) -> Void)?
    var onUserOrbit: (() -> Void)?
    var onFitReset: (() -> Void)?
    /// The person moved the view, with a finger, a key or a button: following an agent stops until they ask for it back.
    var onUserCamera: (() -> Void)?

    func applyPreset(_ preset: CameraPreset, animated: Bool = true) {
        onUserCamera?()
        canvas?.applyPreset(preset, animated: animated)
    }

    func fit(animated: Bool = true) {
        onUserCamera?()
        canvas?.fitCurrent(animated: animated)
    }

    func setOrtho(_ ortho: Bool) {
        canvas?.setOrtho(ortho)
    }

    func setShading(_ mode: CADShadingMode) {
        canvas?.setShadingMode(mode)
    }

    func setHiddenBodies(_ hidden: Set<Int>) {
        canvas?.setHiddenBodies(hidden)
    }

    func currentTriad() -> OrbitTriad {
        guard let c = canvas else { return OrbitTriad() }
        return OrbitTriad(c.renderer.orbit)
    }
}

// The view: gestures move the transform; a display link runs only while
// something moves by itself (a fade, a fling, orbit inertia, or a camera transition).
// A tap asks what lies under the finger.
final class PlotCanvas: MTKView {
    var renderer: PlotRenderer!
    var box: [Float] = []
    // the board's rectangle: the 3D view turns about its centre
    var edge: [Float] = []
    var margin: Float = 0.9
    var zmin: Float = 0.5
    var zmax: Float = 0.5
    var tap: Float = 14
    var fadeMs: Double = 220
    var chunks: [PlotChunk] = []
    /// The frame `chunks` is of: an index into it means nothing in another
    private(set) var shownAt: Date?
    var onPick: ((Int, Int)?) -> Void = { _ in }
    // a schematic's sheet symbols (micrometres) and what a tap on one opens
    var sheetHits: [(value: String, box: [Float])] = []
    var onSheet: (String) -> Void = { _ in }
    private var sourceEpoch = 0
    private var touchDownEpoch = 0
    private var lastSheetNavAt: CFTimeInterval = 0
    func bumpSourceEpoch() { sourceEpoch &+= 1 }
    // review comments: a long press at a place (mm of the file) asks for a
    // note; a pin is a button over the plot that follows the camera
    var onNote: (Double, Double) -> Void = { _, _ in }
    var onPin: (String) -> Void = { _ in }
    weak var cameraController: PlotCameraController?
    private let ink = DesignInk()
    private let location = UIImageView(image: UIImage(systemName: "scope", withConfiguration: UIImage.SymbolConfiguration(pointSize: 32, weight: .bold)))
    var finding: [Float]? {
        didSet {
            guard finding != nil else { location.removeFromSuperview(); return }
            location.tintColor = .systemRed
            location.isUserInteractionEnabled = false
            addSubview(location)
            layoutPins()
        }
    }
    var viewport: DesignViewport { DesignViewport(size: bounds.size, offset: renderer.off, scale: renderer.scale) }
    // MARK: the marks

    private let marking = MarkTouches()
    /// The space the page's own controls take at the edges: the mark's bar stays clear of them.
    var barRoom = UIEdgeInsets(top: 8, left: 0, bottom: 64, right: 0)
    private var steady: [UIGestureRecognizer] = []
    /// `tool`: what one finger draws; nil while it moves the view or selects.
    func drawReview(_ draft: DesignDraft?, tool: DesignMark.Tool? = nil) {
        if ink.draft !== draft || (draft == nil && ink.superview != nil) {
            ink.removeFromSuperview()
            ink.draft = draft
            if draft != nil {
                fling = .zero
                ink.frame = bounds
                ink.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                addSubview(ink)
            }
        }
        let tool = draft == nil ? nil : tool
        if ink.tool != tool {
            ink.tool = tool
            // a tap, a double tap and a long press are the tool's while it is on
            for g in steady { g.isEnabled = tool == nil }
            oneFinger()
        }
        marking.isEnabled = draft != nil
        if draft != nil { ink.redraw() }
    }
    func redrawMarks() { if ink.draft != nil { ink.redraw() } }
    private func oneFinger() { panGesture?.minimumNumberOfTouches = boxing || ink.tool != nil ? 2 : 1 }

    /// The view as a mark about `anchor` sees it: of a plot the camera itself; of a model a plane through that place, facing the reader.
    func lens(_ anchor: SIMD3<Float>?) -> DesignViewport? {
        guard three else { return viewport }
        guard let anchor, bounds.width > 0, bounds.height > 0 else { return nil }
        let o = renderer.orbit, h = Float(bounds.height)
        let depth = simd_dot(anchor * SIMD3(1, -1, 1) - o.eye, o.f) // (the model's y runs the other way: Orbit.mvp)
        guard o.ortho || depth > 1 else { return nil }
        let q = o.mvp(Float(bounds.width) / h) * SIMD4(anchor.x, anchor.y, anchor.z, 1)
        guard q.w != 0 else { return nil }
        let unit = o.ortho ? o.unit(h) : o.unit(h) * depth / o.dist
        return DesignViewport(size: bounds.size, offset: SIMD2((q.x / q.w + 1) / 2 * Float(bounds.width), (1 - q.y / q.w) / 2 * h), scale: 1 / unit)
    }
    /// The place on the model under a finger; beside the model, in the plane the camera turns about. Nil on a plot.
    func place(under p: CGPoint) -> SIMD3<Float>? {
        guard three, bounds.width > 0, bounds.height > 0 else { return nil }
        let w = Float(bounds.width), h = Float(bounds.height)
        let inv = renderer.orbit.mvp(w / h).inverse, n = SIMD2(Float(p.x) / w * 2 - 1, 1 - Float(p.y) / h * 2)
        func at(_ z: Float) -> SIMD3<Float> { let q = inv * SIMD4(n.x, n.y, z, 1); return SIMD3(q.x, q.y, q.z) / q.w }
        let a = at(0), d = simd_normalize(at(1) - a)
        if let m = model, let t = MeshRay.hit(m.verts, from: a, along: d, skip: hiddenRuns(m)) { return a + d * t }
        let y = SIMD3<Float>(1, -1, 1), f = renderer.orbit.f * y, target = renderer.orbit.target * y, side = simd_dot(d, f)
        return abs(side) < 1e-6 ? target : a + d * (simd_dot(target - a, f) / side)
    }
    private func hiddenRuns(_ m: PlotMesh) -> [Range<Int>] {
        m.bodies.filter { renderer.hiddenBodies.contains($0.id) }.map { $0.vertexStart..<($0.vertexStart + $0.vertexCount) }
    }
    /// A mark put down: on a model it belongs to what is under its point or its middle.
    func settled(_ m: DesignMark) -> DesignMark {
        guard three, let old = lens(m.anchor), let at = place(under: MarkTouch.about(m, old)), let new = lens(at) else { return m }
        return MarkTouch.anchored(m, from: old, to: at, new)
    }
    /// Above the keyboard while its words are typed.
    func reveal(_ r: CGRect) {
        if kept == nil || kept!.until != nil { kept = (bounds.size, renderer.off, renderer.scale, renderer.orbit, nil) }
        let low = bounds.height * 0.36, by = r.minY < 12 ? 12 - r.minY : r.midY > low ? max(low - r.midY, 12 - r.minY) : 0
        slide(by)
    }
    /// The words are written: the view goes back to what it was before them, and once more when the keyboard has given back the room it took.
    func unreveal() {
        guard kept != nil else { return }
        kept!.until = Date().addingTimeInterval(2)
        putBack()
    }
    private var kept: (size: CGSize, off: SIMD2<Float>, scale: Float, orbit: Orbit, until: Date?)?
    private func putBack() {
        guard let k = kept, let until = k.until else { return }
        if Date() > until { kept = nil; return }
        renderer.off = k.off; renderer.scale = k.scale; renderer.orbit = k.orbit
        if bounds.size == k.size { kept = nil }
        setNeedsDisplay()
    }
    private func slide(_ by: CGFloat) {
        guard by != 0 else { return }
        touchedCamera()
        let d = SIMD2<Float>(0, Float(by))
        if three { var o = renderer.orbit; o.move(d, o.unit(Float(bounds.height))); renderer.orbit = o } else { renderer.off += d }
        setNeedsDisplay()
    }
    /// The whole view with its marks, as a PNG: what goes with a message where the hub draws no markup.
    func markedPicture() -> Data? {
        let k = contentScaleFactor, size = bounds.size
        guard size.width > 0, size.height > 0, let still = renderer.still(Int(size.width * k), Int(size.height * k), Float(k)) else { return nil }
        let f = UIGraphicsImageRendererFormat(); f.scale = min(k, 2); f.opaque = true
        return UIGraphicsImageRenderer(size: size, format: f).image { _ in
            UIImage(cgImage: still).draw(in: CGRect(origin: .zero, size: size))
            ink.paint(hands: false)
        }.pngData()
    }

    // MARK: a box drawn over the plot, and what an agent works on
    private let over = PlotOverlay()
    private var drag: MarqueeDrag!
    /// The rectangle was let go (this view's points).
    var onBox: (CGRect) -> Void = { _ in }
    /// One finger draws a box; two still pan and pinch.
    var boxing = false {
        didSet {
            guard boxing != oldValue else { return }
            oneFinger()
            drag.pan.isEnabled = boxing
        }
    }
    private var dragging: CGRect?
    /// The box that stays after the drag: on a plot in µm, so it goes along with a pan; over a model it lasts until the camera turns.
    private(set) var region: SIMD4<Float>?
    private var modelRegion: CGRect?
    private var boxedBodies: Set<Int> = []
    private var marks: [LiveMark] = []
    private var markBoxes: [SIMD4<Float>] = []
    private var modelWorked = false
    private var changedBodies: Set<Int> = []
    private var model: PlotMesh?
    /// At rest close to a STEP: the key, and where its solids are wanted finer (`FinerAsk`).
    var onFiner: ((String, [Double], Double) -> Void)?
    private var finer = FinerAsk(), modelKey = "", resting = false
    private func restSoon() {
        guard !resting, onFiner != nil, model != nil, let was = renderer?.orbit else { return }
        resting = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self else { return }
            self.resting = false
            guard let o = self.renderer?.orbit, let m = self.model, self.bounds.height > 0 else { return }
            guard o.dist == was.dist, o.target == was.target else { self.restSoon(); return }
            if let a = self.finer.next(o, m, key: self.modelKey, aspect: Float(self.bounds.width / self.bounds.height)) { self.onFiner?(self.modelKey, a.at, a.r) }
        }
    }
    private var modelBounds: [Int: [Float]] = [:]
    private var tween: (from: (scale: Float, off: SIMD2<Float>), to: (scale: Float, off: SIMD2<Float>), start: Double)?

    private func finishBox(_ r: CGRect) {
        dragging = nil
        if three { modelRegion = r } else {
            let a = (SIMD2(Float(r.minX), Float(r.minY)) - renderer.off) / renderer.scale, b = (SIMD2(Float(r.maxX), Float(r.maxY)) - renderer.off) / renderer.scale
            region = SIMD4(a.x, a.y, b.x, b.y)
        }
        Haptics.impact(.light)
        placeOverlay()
        onBox(r)
    }
    #if DEBUG
    func drawBox(_ r: CGRect) { touchedCamera(); finishBox(r) }
    #endif
    /// What the hub found in the box: `[chunk, piece]` of a plot, or bodies of a model.
    func showBoxed(pieces: [[Int]] = [], bodies: [Int] = []) {
        boxedBodies = Set(bodies)
        renderer.highlight(boxed: pieces.compactMap { p in
            guard p.count == 2, chunks.indices.contains(p[0]), chunks[p[0]].pieces.indices.contains(p[1]) else { return nil }
            if pour(chunks[p[0]].pieces[p[1]]) { return nil }
            return (chunks[p[0]], chunks[p[0]].pieces[p[1]])
        })
        setNeedsDisplay()
    }
    func clearBox() {
        guard region != nil || modelRegion != nil || dragging != nil || !boxedBodies.isEmpty else { return }
        region = nil; modelRegion = nil; dragging = nil
        showBoxed()
    }
    /// The view inside `r` with its outlines, as a PNG.
    func picture(of r: CGRect) -> Data? {
        let k = contentScaleFactor, size = bounds.size
        guard size.width > 0, size.height > 0, let still = renderer.still(Int(size.width * k), Int(size.height * k), Float(k)) else { return nil }
        let part = ModelView.crop(r, in: size)
        placeOverlay()
        let f = UIGraphicsImageRendererFormat(); f.scale = min(k, 2); f.opaque = true
        return UIGraphicsImageRenderer(size: part.size, format: f).image { c in
            c.cgContext.translateBy(x: -part.minX, y: -part.minY)
            UIImage(cgImage: still).draw(in: CGRect(origin: .zero, size: size))
            over.layer.render(in: c.cgContext)
        }.pngData()
    }
    private func touchedCamera() {
        tween = nil
        if modelRegion != nil { modelRegion = nil }
        cameraController?.onUserCamera?()
    }

    /// The steps on show. On a plot: their parts and nets, when they were read from the plot on show, else their place. On a model: whether one is at work on it.
    func setMarks(_ next: [LiveMark], frame at: Date?, model working: Bool) {
        if working != modelWorked { modelWorked = working; if !working { changedBodies = [] }; setNeedsDisplay() }
        guard next != marks || at != marksAt else { return }
        marks = next; marksAt = at
        var pieces: [(PlotChunk, PlotChunk.Piece)] = []
        markBoxes = []
        for m in next {
            var boxes: [SIMD4<Float>] = []
            if m.at != nil, m.at == at, !three {
                for part in m.parts {
                    let own = found(part)
                    pieces += own
                    if let first = own.first?.1.box {
                        boxes.append(own.reduce(first) { a, p in SIMD4(min(a.x, p.1.box.x), min(a.y, p.1.box.y), max(a.z, p.1.box.z), max(a.w, p.1.box.w)) })
                    }
                }
                pieces += found(m.nets).filter { !pour($0.1) }
            }
            if boxes.isEmpty, let b = m.box { boxes = [b] }
            markBoxes += boxes
        }
        renderer.highlight(worked: pieces)
        setNeedsDisplay()
    }
    private var marksAt: Date?
    private func pour(_ p: PlotChunk.Piece) -> Bool { FollowCamera.swamps(p.box, filled: !p.tris.isEmpty, of: box) }
    private func found(_ ids: [[Int]]) -> [(PlotChunk, PlotChunk.Piece)] {
        var wanted: [Int: Set<Int>] = [:]
        for p in ids where p.count == 2 { wanted[p[0], default: []].insert(p[1]) }
        return wanted.flatMap { i, infos -> [(PlotChunk, PlotChunk.Piece)] in
            guard chunks.indices.contains(i), renderer.shown(chunks[i].layer) else { return [] }
            return chunks[i].pieces.filter { infos.contains($0.info) }.map { (chunks[i], $0) }
        }
    }

    /// Goes along to what the steps touch. `always`: asked for by hand, so also when it is in sight.
    func follow(always: Bool = false) {
        guard bounds.width > 0, bounds.height > 0, fitted, dragging == nil else { return }
        if three { followModel(); return }
        guard let first = markBoxes.first, renderer.scale > 0 else { return }
        let all = markBoxes.dropFirst().reduce(first) { a, b in SIMD4(min(a.x, b.x), min(a.y, b.y), max(a.z, b.z), max(a.w, b.w)) }
        let now: (scale: Float, off: SIMD2<Float>) = tween?.to ?? (scale: renderer.scale, off: renderer.off)
        let a = -now.off / now.scale, b = (SIMD2(Float(bounds.width), Float(bounds.height)) - now.off) / now.scale
        guard let to = FollowCamera.target(all, seen: SIMD4(a.x, a.y, b.x, b.y), always: always) else { return }
        var camera = viewport
        camera.focus(to, minimum: fit * zmin)
        fling = .zero
        if UIAccessibility.isReduceMotionEnabled {
            tween = nil; renderer.scale = camera.scale; renderer.off = camera.offset; setNeedsDisplay()
        } else {
            tween = ((renderer.scale, renderer.off), (camera.scale, camera.offset), CACurrentMediaTime()); run()
        }
    }
    private func followModel() {
        let boxes = changedBodies.compactMap(bodyBounds)
        guard let first = boxes.first else { return }
        let b = boxes.dropFirst().reduce(first) { a, b in (0..<3).map { min(a[$0], b[$0]) } + (3..<6).map { max(a[$0], b[$0]) } }
        let size = bounds.size, m = renderer.orbit.mvp(Float(size.width / size.height))
        let c = SIMD3((b[0] + b[3]) / 2, (b[1] + b[4]) / 2, (b[2] + b[5]) / 2)
        if let p = ModelView.point(c, m, size), CGRect(origin: .zero, size: size).insetBy(dx: size.width * 0.15, dy: size.height * 0.15).contains(p) { return }
        var o = renderer.orbit
        let d = SIMD3(c.x, -c.y, c.z) - o.pivot
        o.pan = SIMD2(simd_dot(d, o.r), simd_dot(d, o.u))
        animateOrbit(to: o, animated: true)
    }
    private func bodyBounds(_ id: Int) -> [Float]? {
        if let b = modelBounds[id] { return b.isEmpty ? nil : b }
        guard let model, let body = model.bodies.first(where: { $0.id == id }) else { return nil }
        let b = ModelView.bounds(model.verts, from: body.vertexStart, count: body.vertexCount)
        modelBounds[id] = b
        return b.isEmpty ? nil : b
    }
    /// Another revision of the same model: the bodies that are not as they were. The hub does not say which body a step changed; the shapes do.
    private func compare(_ old: PlotMesh?, _ new: PlotMesh) {
        guard modelWorked, let old, !old.bodies.isEmpty, new.verts.count <= 12_000_000 else { changedBodies = []; return }
        func shape(_ m: PlotMesh, _ b: MeshBody) -> [Float] { [Float(b.vertexCount), Float(b.color)] + ModelView.bounds(m.verts, from: b.vertexStart, count: b.vertexCount) }
        let was = Set(old.bodies.map { shape(old, $0) })
        let now = new.bodies.filter { !was.contains(shape(new, $0)) }.map(\.id)
        if !now.isEmpty { changedBodies = Set(now) } else { changedBodies = changedBodies.intersection(new.bodies.map(\.id)) }
    }

    private func placeOverlay() {
        guard renderer != nil else { return }
        if over.superview == nil {
            guard dragging != nil || region != nil || modelRegion != nil || !boxedBodies.isEmpty || !markBoxes.isEmpty || modelWorked else { return }
            over.frame = bounds
            over.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            insertSubview(over, at: 0)
        }
        let size = bounds.size
        guard size.width > 0, size.height > 0 else { return }
        var box = dragging, chosen: UIBezierPath?, parts: UIBezierPath?, whole: UIBezierPath?
        if three {
            box = box ?? modelRegion
            let m = renderer.orbit.mvp(Float(size.width / size.height))
            func line(_ into: inout UIBezierPath?, _ a: SIMD3<Float>, _ b: SIMD3<Float>) {
                guard let p = ModelView.point(a, m, size), let q = ModelView.point(b, m, size) else { return }
                if into == nil { into = UIBezierPath() }
                into?.move(to: p); into?.addLine(to: q)
            }
            for id in boxedBodies { if let b = bodyBounds(id) { for (a, c) in ModelView.edges(b) { line(&chosen, a, c) } } }
            if modelWorked {
                let known = changedBodies.compactMap(bodyBounds)
                for b in known { for (a, c) in ModelView.edges(b) { line(&parts, a, c) } }
                if known.isEmpty, solid.count == 6 { for (a, c) in ModelView.edges(solid) { line(&whole, a, c) } }
            }
            // a board's place, on its top
            let z = renderer.thick + 60
            for b in markBoxes {
                let c = [SIMD3(b.x, b.y, z), SIMD3(b.z, b.y, z), SIMD3(b.z, b.w, z), SIMD3(b.x, b.w, z)]
                for i in 0..<4 { line(&parts, c[i], c[(i + 1) % 4]) }
            }
        } else {
            func screen(_ b: SIMD4<Float>) -> CGRect {
                let a = SIMD2(b.x, b.y) * renderer.scale + renderer.off, c = SIMD2(b.z, b.w) * renderer.scale + renderer.off
                return CGRect(x: CGFloat(a.x), y: CGFloat(a.y), width: CGFloat(c.x - a.x), height: CGFloat(c.y - a.y))
            }
            box = box ?? region.map(screen)
            for b in markBoxes {
                // never smaller than one can see
                var r = screen(b).insetBy(dx: -5, dy: -5)
                r = r.insetBy(dx: min(0, (r.width - 18) / 2), dy: min(0, (r.height - 18) / 2))
                if parts == nil { parts = UIBezierPath() }
                parts?.append(UIBezierPath(roundedRect: r, cornerRadius: 4))
            }
        }
        over.show(marquee: box, picked: chosen, parts: parts, whole: whole)
    }

    private var pins: [ReviewPin] = []
    private var pinLanguage = ""
    private final class PinButton: UIButton {}
    private var pinViews: [String: PinButton] = [:]

    // Adjacent 44 pt targets often overlap before zooming. Respect the ink
    // toolbar and other controls, then give the closest pin the tap. UIKit's
    // frontmost button still wins exact ties, including coincident pins.
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        guard var best = hit as? PinButton, pinViews.count > 1 else { return hit }
        func distanceSquared(_ center: CGPoint) -> CGFloat {
            let x = center.x - point.x, y = center.y - point.y
            return x * x + y * y
        }
        var distance = distanceSquared(best.center)
        for case let button as PinButton in subviews.reversed() {
            guard !button.isHidden, button.frame.contains(point) else { continue }
            let candidate = distanceSquared(button.center)
            if candidate < distance {
                best = button
                distance = candidate
            }
        }
        return best
    }
    private var fitted = false
    private var shownFam = ""
    private var fadeFrom: Date?
    private var fling = SIMD2<Float>(0, 0)
    private var orbitVel = SIMD2<Float>(0, 0)
    private var orbitTransition: OrbitTransition?
    private var gestureEngine = OrbitGestureEngine()
    private var lastPanTime = CACurrentMediaTime()
    private var panGesture: UIPanGestureRecognizer?
    private var pinchGesture: UIPinchGestureRecognizer?
    private var link: CADisplayLink?
    private var lastTick = CACurrentMediaTime()
    private var lastReportedTriad = OrbitTriad()
    private var lastLayoutSize: CGSize = .zero
    #if DEBUG
    private var lastLiftJumpDeg: Float = 0
    #endif
    private static let orbitSensitivity: Float = 0.008

    private struct Pose { let scale: Float; let off: SIMD2<Float>; let orbit: Orbit; let size: CGSize }
    private static var poses: [String: Pose] = [:]
    private static var poseOrder: [String] = []
    private var stateKey = ""
    private var pendingPose: Pose?

    private func savePose() {
        guard fitted, !stateKey.isEmpty else { return }
        Self.poses[stateKey] = Pose(scale: renderer.scale, off: renderer.off, orbit: renderer.orbit, size: bounds.size)
        Self.poseOrder.removeAll { $0 == stateKey }; Self.poseOrder.append(stateKey)
        while Self.poseOrder.count > 64 { Self.poses.removeValue(forKey: Self.poseOrder.removeFirst()) }
    }
    func bindSource(_ key: String) {
        guard key != stateKey else { return }
        stopMoving2D()
        savePose(); stateKey = key; pendingPose = Self.poses[key]
        fitted = false; box = []; edge = []; solid = []; chunks = []; shownAt = nil
        renderer.load([], fresh: []); renderer.load(mesh: nil); renderer.load(parts: nil); renderer.slab([], color: 0)
        renderer.highlight([]); renderer.hiddenBodies = []; fling = .zero; orbitVel = .zero; orbitTransition = nil; gestureEngine.reset()
        tween = nil; clearBox(); showBoxed(); marks = []; marksAt = nil; markBoxes = []; renderer.highlight(worked: []); changedBodies = []; model = nil; modelBounds = [:]
        placeOverlay()
    }
    private func restorePose() {
        guard let pose = pendingPose, bounds.width > 0 else { return }
        renderer.scale = pose.scale
        renderer.off = pose.off + SIMD2(Float(bounds.width - pose.size.width), Float(bounds.height - pose.size.height)) / 2
        renderer.orbit = pose.orbit; fitted = true; pendingPose = nil
        notifyTriad()
    }
    /// Parts arrived (or started again): appended to the parts buffer, and the display link runs for their fade
    func showParts(_ p: PartsFrame?) {
        renderer.load(parts: p)
        if renderer.fading(CACurrentMediaTime()) { run() }
        setNeedsDisplay()
    }
    func showMesh(_ frame: MeshFrame, standalone: Bool) {
        if let cur = model, let next = frame.mesh, cur.revision == next.revision {
            return
        }
        if standalone, let next = frame.mesh { compare(model, next) }
        model = frame.mesh; modelKey = frame.key; modelBounds = [:]
        if !boxedBodies.isEmpty { boxedBodies = [] } // its numbers were the last model's
        renderer.load(mesh: frame.mesh)
        if standalone, let b = frame.mesh?.box, b.count == 6 {
            solid = b
            if !fitted { fitSolid(b) }
        }
        restorePose(); setNeedsDisplay()
    }

    init?(canvas frame: CGRect) {
        super.init(frame: frame, device: nil)
        guard let r = PlotRenderer(view: self) else { return nil }
        renderer = r
        delegate = r
        isPaused = true
        enableSetNeedsDisplay = true
        preferredFramesPerSecond = 120
        isMultipleTouchEnabled = true
        let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinched(_:)))
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned(_:)))
        pan.maximumNumberOfTouches = 2
        let twice = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        twice.numberOfTapsRequired = 2
        let once = UITapGestureRecognizer(target: self, action: #selector(picked(_:)))
        once.require(toFail: twice)
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(held(_:)))
        hold.minimumPressDuration = 0.6
        panGesture = pan
        pinchGesture = pinch
        drag = MarqueeDrag(on: self)
        drag.began = { [weak self] in self?.touchedCamera(); self?.region = nil; self?.modelRegion = nil; self?.showBoxed() }
        drag.moved = { [weak self] r in self?.dragging = r; self?.placeOverlay() }
        drag.done = { [weak self] r in self?.finishBox(r) }
        steady = [twice, once, hold]
        marking.addTarget(ink, action: #selector(DesignInk.touched(_:)))
        marking.takes = { [weak self] p in self?.ink.takes(p) ?? false }
        marking.isEnabled = false
        drag.pan.require(toFail: marking)
        for g in [pinch, pan, twice, once, hold, marking] as [UIGestureRecognizer] {
            g.delegate = self
            addGestureRecognizer(g)
        }
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        super.touchesBegan(touches, with: event)
        if (event?.allTouches?.count ?? touches.count) == 1 && CACurrentMediaTime() - lastSheetNavAt >= 0.6 {
            touchDownEpoch = sourceEpoch
        }
        if (event?.allTouches?.count ?? touches.count) > 1 { drag.cancel() }
        fling = .zero
        tween = nil
        // Any finger down stops coasting inertia or an in-flight camera preset transition immediately.
        orbitVel = .zero
        orbitTransition = nil
    }

    required init(coder: NSCoder) { fatalError() }

    // every physical pixel (the default scale can be below the panel's)
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if let s = window?.windowScene?.screen { contentScaleFactor = s.nativeScale }
        keepPage()
    }

    /// With the system's Back on show a swipe to the right anywhere on a page goes back (iOS 26): a board pulled to the right left the viewer. Off while a canvas is
    /// on the page; the swipe from the screen's edge stays.
    private func keepPage() {
        if window != nil {
            var r: UIResponder? = self
            while let now = r, !(now is UINavigationController) { r = now.next }
            pages = r as? UINavigationController
            Self.onShow.add(self)
        } else { Self.onShow.remove(self) }
        if #available(iOS 26, *), let pages { pages.interactiveContentPopGestureRecognizer?.isEnabled = !Self.onShow.allObjects.contains { $0.pages === pages } }
    }
    private weak var pages: UINavigationController?
    private static let onShow = NSHashTable<PlotCanvas>.weakObjects()

    override var canBecomeFirstResponder: Bool { true }
    override var keyCommands: [UIKeyCommand]? {
        let arrows = [UIKeyCommand.inputLeftArrow, UIKeyCommand.inputRightArrow, UIKeyCommand.inputUpArrow, UIKeyCommand.inputDownArrow]
        return arrows.flatMap { input in [UIKeyCommand(input: input, modifierFlags: [], action: #selector(keyPressed(_:))), UIKeyCommand(input: input, modifierFlags: .shift, action: #selector(keyPressed(_:)))] }
            + ["+", "-", "=", "f"].map { UIKeyCommand(input: $0, modifierFlags: [], action: #selector(keyPressed(_:))) }
            + ["+", "="].map { UIKeyCommand(input: $0, modifierFlags: .shift, action: #selector(keyPressed(_:))) }
    }
    @objc private func keyPressed(_ key: UIKeyCommand) {
        touchedCamera()
        let delta: SIMD2<Float>
        switch key.input {
        case UIKeyCommand.inputLeftArrow: delta = SIMD2(-12, 0)
        case UIKeyCommand.inputRightArrow: delta = SIMD2(12, 0)
        case UIKeyCommand.inputUpArrow: delta = SIMD2(0, -12)
        case UIKeyCommand.inputDownArrow: delta = SIMD2(0, 12)
        case "+", "=": zoom(by: 1.15, at: CGPoint(x: bounds.midX, y: bounds.midY)); setNeedsDisplay(); return
        case "-": zoom(by: 1 / 1.15, at: CGPoint(x: bounds.midX, y: bounds.midY)); setNeedsDisplay(); return
        case "f": fitCurrent(animated: true); return
        default: return
        }
        if three {
            var camera = renderer.orbit
            let units = camera.unit(Float(bounds.height))
            if key.modifierFlags.contains(.shift) { camera.move(delta, units) }
            else { camera.spin(delta, 0.008) }
            renderer.orbit = camera
        } else { renderer.off += delta }
        setNeedsDisplay()
    }

    private var three: Bool { renderer.three }

    // the zoom that shows the whole box, and the range around it
    private var fit: Float {
        guard box.count == 4 else { return renderer.scale }
        let w = Float(bounds.width), h = Float(bounds.height)
        return margin * min(w / max(box[2] - box[0], 1), h / max(box[3] - box[1], 1))
    }

    private func makeBoardFitOrbit() -> Orbit? {
        guard box.count == 4, bounds.width > 0 else { return nil }
        var o = Orbit(fov: renderer.orbit.fov)
        o.ortho = renderer.orbit.ortho
        let e = edge.count == 4 ? edge : box
        let cx = (e[0] + e[2]) / 2, cy = (e[1] + e[3]) / 2
        o.pivot = SIMD3(cx, -cy, renderer.thick / 2)
        o.applyPreset(.iso)
        // far enough to show the whole box round the pivot
        let reach = simd_length(SIMD2(max(abs(box[0] - cx), abs(box[2] - cx)), max(abs(box[1] - cy), abs(box[3] - cy))))
        // the narrower of the two fields of view takes the whole board
        let half = tan(o.fov * .pi / 360), aspect = Float(bounds.width) / Float(max(bounds.height, 1))
        o.dist = max(reach / (half * min(aspect, 1)) * 1.1, 1000)
        o.home = o.dist
        return o
    }

    private func makeSolidFitOrbit(_ b: [Float]) -> Orbit? {
        guard b.count == 6, bounds.width > 0 else { return nil }
        var o = Orbit(fov: renderer.orbit.fov)
        o.ortho = renderer.orbit.ortho
        o.pivot = SIMD3((b[0] + b[3]) / 2, -(b[1] + b[4]) / 2, (b[2] + b[5]) / 2)
        o.applyPreset(.iso)
        let diag = simd_length(SIMD3(b[3] - b[0], b[4] - b[1], b[5] - b[2]))
        let half = tan(o.fov * .pi / 360), aspect = Float(bounds.width) / Float(max(bounds.height, 1))
        let pad: Float = aspect > 1.25 ? 1.16 : 1.10
        o.dist = max(diag / 2 / (half * min(aspect, 1)) * pad, 1000)
        o.home = o.dist
        return o
    }

    func refit() {
        guard box.count == 4, bounds.width > 0 else { return }
        tween = nil
        let s = fit
        renderer.scale = s
        renderer.off = SIMD2(Float(bounds.width) / 2 - (box[0] + box[2]) / 2 * s, Float(bounds.height) / 2 - (box[1] + box[3]) / 2 * s)
        if let o = makeBoardFitOrbit() {
            renderer.orbit = o
            notifyTriad()
        }
        fitted = true
        setNeedsDisplay()
    }

    // the camera round a model's 3D box (x0 y0 z0 x1 y1 z1, the mesh's own
    // axes; the pivot's y is flipped, as refit's is)
    // a part alone: its box, fitted once there is room
    var solid: [Float] = []

    func fitSolid(_ b: [Float]) {
        guard let o = makeSolidFitOrbit(b) else { return }
        renderer.orbit = o
        fitted = true
        notifyTriad()
    }

    /// Fits either a standalone 3D solid (`solid`) or a board (`box`), smoothly animating when requested.
    func fitCurrent(animated: Bool = true) {
        if !three {
            fling = .zero
            refit()
            return
        }
        let target: Orbit?
        if box.count < 4, solid.count == 6 {
            target = makeSolidFitOrbit(solid)
        } else if box.count == 4 {
            target = makeBoardFitOrbit()
        } else {
            target = nil
        }
        guard let target else { return }
        animateOrbit(to: target, animated: animated)
    }

    func applyPreset(_ preset: CameraPreset, animated: Bool = true) {
        guard three else { return }
        var target = renderer.orbit
        if !fitted {
            if box.count < 4, solid.count == 6, let o = makeSolidFitOrbit(solid) { target = o }
            else if box.count == 4, let o = makeBoardFitOrbit() { target = o }
        }
        target.applyPreset(preset)
        if target.home > 0 { target.dist = target.home }
        animateOrbit(to: target, animated: animated)
    }

    func setOrtho(_ ortho: Bool) {
        guard renderer.orbit.ortho != ortho else { return }
        renderer.orbit.ortho = ortho
        if let tr = orbitTransition {
            var to = tr.to
            to.ortho = ortho
            orbitTransition = OrbitTransition(from: renderer.orbit, to: to, startTime: CACurrentMediaTime(), duration: tr.duration)
        }
        setNeedsDisplay()
    }

    func setShadingMode(_ mode: CADShadingMode) {
        guard renderer.shadingMode != mode else { return }
        renderer.shadingMode = mode
        setNeedsDisplay()
    }

    func setHiddenBodies(_ hidden: Set<Int>) {
        guard renderer.hiddenBodies != hidden else { return }
        renderer.hiddenBodies = hidden
        setNeedsDisplay()
    }

    private func animateOrbit(to target: Orbit, animated: Bool) {
        orbitVel = .zero
        if animated && !UIAccessibility.isReduceMotionEnabled {
            orbitTransition = OrbitTransition(from: renderer.orbit, to: target, startTime: CACurrentMediaTime(), duration: 0.28)
            fitted = true
            run()
        } else {
            orbitTransition = nil
            renderer.orbit = target
            fitted = true
            notifyTriad()
            setNeedsDisplay()
        }
    }

    private func notifyTriad() {
        guard three else { return }
        let t = OrbitTriad(renderer.orbit)
        if simd_distance(t.r, lastReportedTriad.r) > 0.002 ||
            simd_distance(t.u, lastReportedTriad.u) > 0.002 ||
            simd_distance(t.f, lastReportedTriad.f) > 0.002 {
            lastReportedTriad = t
            cameraController?.onTriadChanged?(t)
        }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let oldSize = lastLayoutSize
        let sizeChanged = bounds.size != oldSize
        if sizeChanged && fitted && !three && box.count == 4 && bounds.width > 0 && bounds.height > 0 && oldSize.width > 0 && oldSize.height > 0 {
            let middle = SIMD2(Float(oldSize.width), Float(oldSize.height)) / 2
            let center = (middle - renderer.off) / renderer.scale
            let oldFit = margin * min(Float(oldSize.width) / max(1, box[2] - box[0]), Float(oldSize.height) / max(1, box[3] - box[1]))
            if abs(renderer.scale - oldFit) < oldFit * 0.001 { renderer.scale = fit }
            renderer.off = SIMD2(Float(bounds.width), Float(bounds.height)) / 2 - center * renderer.scale
        }
        if sizeChanged { lastLayoutSize = bounds.size }
        if !fitted { if box.count < 4, solid.count == 6 { fitSolid(solid) } else { refit() } }
        if pendingPose != nil { restorePose(); setNeedsDisplay() }
        else if sizeChanged && bounds.width > 0 && bounds.height > 0 {
            if fitted && three {
                // Re-scale home & dist proportionally on Portrait <-> Landscape rotation so the model fills
                // the unobstructed viewport cleanly without shrinking tiny in landscape.
                let refHome: Float?
                if box.count < 4, solid.count == 6 { refHome = makeSolidFitOrbit(solid)?.home }
                else if box.count == 4 { refHome = makeBoardFitOrbit()?.home }
                else { refHome = nil }
                if let newHome = refHome, newHome > 0, renderer.orbit.home > 0 {
                    let ratio = newHome / renderer.orbit.home
                    renderer.orbit.dist *= ratio
                    renderer.orbit.home = newHome
                }
            }
            setNeedsDisplay()
        }
        if sizeChanged { putBack() }
        if sizeChanged { ink.resized() }
    }

    /// the 3D viewers' background; redraws only when it changed
    func setGround(_ b: ViewerBackdrop) {
        func v(_ c: UInt32) -> SIMD4<Float> { let (r, g, b) = ViewerBackdrop.unit(c); return SIMD4(r, g, b, 1) }
        let n = (top: v(b.top), bottom: v(b.bottom))
        guard n.top != renderer.ground.top || n.bottom != renderer.ground.bottom else { return }
        renderer.ground = n
        setNeedsDisplay()
    }

    func show(_ f: PlotFrame, bg: UInt32, slab: UInt32, look: [UInt32]) {
        let br = Float((bg >> 16) & 255) / 255, bgc = Float((bg >> 8) & 255) / 255, bb = Float(bg & 255) / 255
        renderer.bg = SIMD4(br, bgc, bb, 1)
        renderer.look = look
        renderer.thick = f.thick > 0 ? f.thick : 1600
        renderer.load(f.chunks, fresh: f.fresh)
        renderer.highlight(boxed: []) // its pieces were the last revision's
        chunks = f.chunks; shownAt = f.at
        // a new source (board to schematic, another sheet) fits anew; another
        // version of the same file keeps the view where the user left it
        let first = box.isEmpty || !fitted || f.fam != shownFam
        shownFam = f.fam
        let isSchematic = f.fam.lowercased().contains("sch") || f.key.lowercased().contains("sch") || (f.edge.count == 4 && f.edge[0] > f.edge[2])
        if isSchematic, f.box.count == 4 {
            box = Self.schematicContentBox(frameBox: f.box, chunks: f.chunks)
        } else {
            box = f.box
        }
        edge = f.edge.count == 4 && f.edge[0] <= f.edge[2] ? f.edge : f.box
        renderer.slab(edge, color: slab)
        if first { fitted = false; setNeedsLayout() }
        let animate = !f.fresh.isEmpty && !UIAccessibility.isReduceMotionEnabled
        fadeFrom = animate ? f.at : nil
        renderer.fade = animate ? 0 : 1
        restorePose()
        run()
        setNeedsDisplay()
    }

    /// Tight bounding box of drawn schematic content + 8% margin, excluding sheet frame border lines and title block.
    private static func schematicContentBox(frameBox: [Float], chunks: [PlotChunk]) -> [Float] {
        let fw = frameBox[2] - frameBox[0], fh = frameBox[3] - frameBox[1]
        guard fw > 0, fh > 0 else { return frameBox }
        let mx = fw * 0.04, my = fh * 0.04
        var minX = Float.greatestFiniteMagnitude, minY = Float.greatestFiniteMagnitude
        var maxX = -Float.greatestFiniteMagnitude, maxY = -Float.greatestFiniteMagnitude
        for c in chunks {
            for p in c.pieces {
                let b = p.box
                let pw = b.z - b.x, ph = b.w - b.y
                if pw < 0 || ph < 0 { continue }
                // Exclude full-sheet border segments (either horizontal or vertical span > 70% of sheet)
                if pw > fw * 0.70 || ph > fh * 0.70 { continue }
                // Exclude outer 4% border frame markings (grid letters/numbers/ticks)
                if b.z <= frameBox[0] + mx || b.x >= frameBox[2] - mx || b.w <= frameBox[1] + my || b.y >= frameBox[3] - my { continue }
                // Exclude bottom-right title block
                if b.x > frameBox[0] + fw * 0.55 && b.y > frameBox[1] + fh * 0.70 { continue }
                if b.x < minX { minX = b.x }
                if b.y < minY { minY = b.y }
                if b.z > maxX { maxX = b.z }
                if b.w > maxY { maxY = b.w }
            }
        }
        guard maxX > minX, maxY > minY else { return frameBox }
        // When cropping saves little, include the whole drawing frame and its title.
        if maxX - minX > fw * 0.7 || maxY - minY > fh * 0.7 { return frameBox }
        let dx = (maxX - minX) * 0.08, dy = (maxY - minY) * 0.08
        return [minX - dx, minY - dy, maxX + dx, maxY + dy]
    }

    // the picked piece ("chunk,info" of the held chunks), drawn bright
    func mark(_ picked: String, matches: [[Int]] = [], jump: Bool = false) {
        let single = picked.split(separator: ",").compactMap { Int($0) }
        let ids = matches.isEmpty ? [single] : matches
        var wanted: [Int: Set<Int>] = [:]
        for pair in ids where pair.count == 2 { wanted[pair[0], default: []].insert(pair[1]) }
        var pieces: [(PlotChunk, PlotChunk.Piece)] = []
        for (i, indices) in wanted where chunks.indices.contains(i) {
            let chunk = chunks[i]
            guard renderer.shown(chunk.layer) else { continue }
            for piece in chunk.pieces where indices.contains(piece.info) { pieces.append((chunk, piece)) }
        }
        renderer.highlight(pieces)
        if jump, var b = pieces.first?.1.box {
            for (_, p) in pieces {
                b = SIMD4(min(b.x, p.box.x), min(b.y, p.box.y), max(b.z, p.box.z), max(b.w, p.box.w))
            }
            focus(b)
        }
        setNeedsDisplay()
    }

    func focus(_ b: SIMD4<Float>) {
        guard !three, bounds.width > 0, bounds.height > 0 else { return }
        fling = .zero
        tween = nil
        var camera = viewport
        camera.focus(b, minimum: fit * zmin)
        renderer.scale = camera.scale
        renderer.off = camera.offset
        fitted = true
        setNeedsDisplay()
    }

    private func zoom(by f: Float, at p: CGPoint) {
        if three {
            // toward the point under the fingers
            let s = renderer.orbit.unit(Float(bounds.height))
            renderer.orbit.zoom(f, SIMD2(Float(p.x - bounds.width / 2), Float(bounds.height / 2 - p.y)) * s)
            return
        }
        let s0 = Double(renderer.scale)
        let maxZoom = max(Double(zmax), 2.0, Double(fit) * 200.0)
        let s = min(max(s0 * Double(f), Double(fit * zmin)), maxZoom)
        let k = s / s0
        let ax = Double(p.x), ay = Double(p.y)
        renderer.off = SIMD2(Float(ax - (ax - Double(renderer.off.x)) * k), Float(ay - (ay - Double(renderer.off.y)) * k))
        renderer.scale = Float(s)
    }

    // A single-sample coverage pass skips the full-screen MSAA resolve for each
    // layer while moving. One trailing redraw restores the fine edges even if
    // the fingers pause without lifting. No continuous render loop.
    private var settle2D: Timer?
    private func moving2D() {
        renderer.moving2D = true
        // Request the fast display cadence while touch events drive redraws.
        run()
        if let settle2D {
            settle2D.fireDate = Date(timeIntervalSinceNow: 0.10)
        } else {
            let timer = Timer(timeInterval: 0.10, target: self, selector: #selector(settled2D), userInfo: nil, repeats: false)
            settle2D = timer
            RunLoop.main.add(timer, forMode: .common)
        }
    }

    func stopMoving2D() {
        settle2D?.invalidate()
        settle2D = nil
        fling = .zero
        renderer?.moving2D = false
    }

    @objc private func settled2D() {
        settle2D = nil
        if link != nil && simd_length(fling) > 8 { moving2D(); return }
        renderer.moving2D = false
        setNeedsDisplay()
    }

    @objc private func pinched(_ g: UIPinchGestureRecognizer) {
        if g.state == .began {
            orbitVel = .zero
            orbitTransition = nil
            fling = .zero
            g.scale = 1
            touchedCamera()
            return
        }
        guard g.state == .changed else { g.scale = 1; return }
        let rawScale = Float(g.scale)
        g.scale = 1
        if three {
            guard let s = gestureEngine.pinch(scale: rawScale, touches: g.numberOfTouches) else { return }
            zoom(by: s, at: g.location(in: self))
            cameraController?.onUserOrbit?()
            #if DEBUG
            NSLog("[BP3DCAM] pinch touches=%ld scale=%.3f dist=%.0f pan=%.0f,%.0f", g.numberOfTouches, s, renderer.orbit.dist, renderer.orbit.pan.x, renderer.orbit.pan.y)
            #endif
            setNeedsDisplay()
            return
        }
        moving2D()
        zoom(by: rawScale, at: g.location(in: self))
        setNeedsDisplay()
    }

    @objc private func panned(_ g: UIPanGestureRecognizer) {
        let now = CACurrentMediaTime()
        if g.state == .began {
            becomeFirstResponder()
            touchedCamera()
            orbitVel = .zero
            orbitTransition = nil
            lastPanTime = now
            if three {
                gestureEngine.begin(touches: g.numberOfTouches, now: now)
                g.setTranslation(.zero, in: self)
                return
            }
        }
        let t = g.translation(in: self)
        g.setTranslation(.zero, in: self)
        if three {
            if g.state == .ended || g.state == .cancelled {
                let v = g.velocity(in: self)
                let coast = gestureEngine.end(
                    velocity: SIMD2(Float(v.x), Float(v.y)),
                    reduceMotion: UIAccessibility.isReduceMotionEnabled,
                    now: now
                )
                if simd_length(coast) > OrbitGestureEngine.stopInertiaSpeed {
                    orbitVel = coast
                    run()
                }
                return
            }
            let dt = Float(max(now - lastPanTime, 1.0 / 240.0))
            lastPanTime = now
            let m = SIMD2(Float(t.x), Float(t.y))
            let prevTouches = gestureEngine.activeTouches
            let beforeF = renderer.orbit.f
            switch gestureEngine.pan(delta: m, touches: g.numberOfTouches, dt: dt, now: now) {
            case .none:
                #if DEBUG
                if prevTouches >= 2 && g.numberOfTouches == 1 {
                    let cosA = min(max(simd_dot(beforeF, renderer.orbit.f), -1), 1)
                    lastLiftJumpDeg = acos(cosA) * 180 / .pi
                    NSLog("[BP3DCAM] liftoff 2->1 rawDelta=%.1f,%.1f jumpDeg=%.4f dist=%.0f pan=%.0f,%.0f", m.x, m.y, lastLiftJumpDeg, renderer.orbit.dist, renderer.orbit.pan.x, renderer.orbit.pan.y)
                }
                #endif
                break
            case .orbit(let d):
                var o = renderer.orbit
                o.spin(d, Self.orbitSensitivity)
                renderer.orbit = o
                cameraController?.onUserOrbit?()
                notifyTriad()
                #if DEBUG
                NSLog("[BP3DCAM] orbit touches=%ld delta=%.1f,%.1f f=%.3f,%.3f,%.3f", g.numberOfTouches, d.x, d.y, o.f.x, o.f.y, o.f.z)
                #endif
                setNeedsDisplay()
            case .pan(let d):
                var o = renderer.orbit
                o.move(d, o.unit(Float(bounds.height)))
                renderer.orbit = o
                cameraController?.onUserOrbit?()
                #if DEBUG
                NSLog("[BP3DCAM] pan2 touches=%ld delta=%.1f,%.1f pan=%.0f,%.0f dist=%.0f", g.numberOfTouches, d.x, d.y, o.pan.x, o.pan.y, o.dist)
                #endif
                setNeedsDisplay()
            }
            return
        }
        if g.state == .began || g.state == .changed || g.state == .ended { moving2D() }
        renderer.off += SIMD2(Float(t.x), Float(t.y))
        if g.state == .began { fling = .zero }
        if g.state == .ended && !UIAccessibility.isReduceMotionEnabled {
            let v = g.velocity(in: self)
            fling = SIMD2(Float(v.x), Float(v.y))
            run()
        }
        setNeedsDisplay()
    }

    @objc private func tapped(_ g: UITapGestureRecognizer) {
        let now = CACurrentMediaTime()
        guard touchDownEpoch == sourceEpoch, now - lastSheetNavAt >= 0.6 else { return }
        if !three, let (q, _) = board(g.location(in: self)),
           let hit = DSheet.pickHit(sheetHits, xUm: q.x, yUm: q.y) {
            sourceEpoch &+= 1
            lastSheetNavAt = now
            onSheet(hit)
            return
        }
        touchedCamera()
        if three {
            fitCurrent(animated: true)
            cameraController?.onFitReset?()
            return
        }
        if renderer.scale > fit * 1.5 { refit() } else { zoom(by: 3, at: g.location(in: self)) }
        setNeedsDisplay()
    }

    // where on the board a point of the view lands (micrometres), and on
    // which face's layers in 3D (the face toward the viewer)
    private func board(_ p: CGPoint) -> (SIMD2<Float>, [Int]?)? {
        guard three else {
            return ((SIMD2(Float(p.x), Float(p.y)) - renderer.off) / renderer.scale, nil)
        }
        let w = Float(bounds.width), h = Float(bounds.height)
        let inv = renderer.orbit.mvp(w / h).inverse
        let n = SIMD2(Float(p.x) / w * 2 - 1, 1 - Float(p.y) / h * 2)
        func at(_ z: Float) -> SIMD3<Float> { let q = inv * SIMD4(n.x, n.y, z, 1); return SIMD3(q.x, q.y, q.z) / q.w }
        let a = at(0), b = at(1)
        let above = renderer.orbit.eye.z > renderer.thick / 2
        let z = above ? renderer.thick + 40 : -40
        guard abs(b.z - a.z) > 1e-6 else { return nil }
        let t = (z - a.z) / (b.z - a.z)
        guard t > 0 else { return nil }
        let q = a + (b - a) * t
        return (SIMD2(q.x, q.y), above ? renderer.top : renderer.bottom)
    }

    // a long press on the board: where in the file's mm (2D views only)
    @objc private func held(_ g: UILongPressGestureRecognizer) {
        guard g.state == .began else { return }
        hold(at: g.location(in: self))
    }

    func hold(at p: CGPoint) {
        guard !three, !boxing, renderer.scale > 0 else { return }
        let q = (SIMD2(Float(p.x), Float(p.y)) - renderer.off) / renderer.scale
        Haptics.impact()
        onNote(Double(q.x) / 1000, Double(q.y) / 1000)
    }

    // the pins: thumb-sized buttons on the plot's own transform, moved
    // whenever the camera moves (setNeedsDisplay), no redraw of the plot
    func setPins(_ ps: [ReviewPin], lang: String) {
        guard ps != pins || lang != pinLanguage else { return }
        pins = ps
        pinLanguage = lang
        let ids = Set(ps.map { $0.id })
        for (id, v) in pinViews where !ids.contains(id) { v.removeFromSuperview(); pinViews[id] = nil }
        for p in ps where pinViews[p.id] == nil {
            let b = PinButton(frame: CGRect(x: 0, y: 0, width: 44, height: 44))
            let box = UIView(frame: CGRect(x: 8, y: 8, width: 28, height: 28))
            box.layer.cornerRadius = 14
            box.layer.shadowColor = UIColor.black.cgColor
            box.layer.shadowOpacity = 0.3
            box.layer.shadowRadius = 2
            box.layer.shadowOffset = CGSize(width: 0, height: 1)
            box.isUserInteractionEnabled = false
            box.tag = 1
            let n = UILabel(frame: box.bounds.insetBy(dx: 3, dy: 0))
            n.font = UIFontMetrics(forTextStyle: .caption1).scaledFont(
                for: .monospacedDigitSystemFont(ofSize: 12, weight: .bold), maximumPointSize: 18)
            n.adjustsFontForContentSizeCategory = true
            n.adjustsFontSizeToFitWidth = true
            n.minimumScaleFactor = 0.5
            n.textColor = .white
            n.textAlignment = .center
            n.tag = 2
            box.addSubview(n)
            b.addSubview(box)
            b.accessibilityIdentifier = "pin-" + p.id
            b.addAction(UIAction { [weak self] _ in self?.onPin(p.id) }, for: .touchUpInside)
            addSubview(b)
            pinViews[p.id] = b
        }
        for p in ps {
            guard let b = pinViews[p.id], let box = b.viewWithTag(1), let n = box.viewWithTag(2) as? UILabel else { continue }
            // White lettering needs a dark fill on both light and dark plots.
            box.backgroundColor = p.resolved
                ? UIColor(white: 0.31, alpha: 1)
                : UIColor(red: 0.25, green: 0.22, blue: 0.72, alpha: 1)
            box.layer.borderColor = UIColor.white.cgColor
            box.layer.borderWidth = 1.5
            n.text = p.resolved ? "✓" : p.count > 99 ? "99+" : p.count > 0 ? String(p.count) : "•••"
            b.accessibilityValue = p.resolved ? Tr.k("native.review.resolved") : nil
            b.accessibilityLabel = Tr.native_review_pin(kind: p.count > 0 ? "replies" : "none", count: String(p.count))
        }
        layoutPins()
    }

    private func layoutPins() {
        if let finding { location.center = viewport.screen(finding) }
        for p in pins {
            guard let b = pinViews[p.id] else { continue }
            b.isHidden = three
            let x = CGFloat(Float(p.x) * 1000 * renderer.scale + renderer.off.x)
            let y = CGFloat(Float(p.y) * 1000 * renderer.scale + renderer.off.y)
            b.center = CGPoint(x: x, y: y)
        }
    }

    override func setNeedsDisplay() {
        super.setNeedsDisplay()
        guard renderer != nil else { return }
        restSoon()
        layoutPins()
        placeOverlay()
        if ink.draft != nil { ink.redraw() }
        #if DEBUG
        if three {
            let o = renderer.orbit
            accessibilityHint = String(
                format: "dist=%.0f pan=%.0f,%.0f f=%.3f,%.3f,%.3f liftJump=%.3f",
                o.dist, o.pan.x, o.pan.y, o.f.x, o.f.y, o.f.z, lastLiftJumpDeg
            )
        }
        #endif
    }

    @objc private func picked(_ g: UITapGestureRecognizer) {
        guard touchDownEpoch == sourceEpoch, CACurrentMediaTime() - lastSheetNavAt >= 0.6 else { return }
        tap(at: g.location(in: self))
    }

    // what lies under a point, for to pick from (View.pick)
    func tap(at p: CGPoint) {
        if ink.tapped(at: p) { return }
        guard let (q, face) = board(p) else { onPick(nil); return }
        // a sheet symbol opens that sheet (the smallest when they nest)
        if !three, let hit = DSheet.pickHit(sheetHits, xUm: q.x, yUm: q.y) {
            sourceEpoch &+= 1
            lastSheetNavAt = CACurrentMediaTime()
            onSheet(hit)
            return
        }
        // the finger's reach, in micrometres
        let tol: Float
        if three {
            tol = tap * renderer.orbit.unit(Float(bounds.height))
        } else {
            tol = tap / renderer.scale
        }
        onPick(plotPick(chunks, q, tol, face, shown: renderer.shown))
    }

    private func run() {
        guard link == nil else { return }
        lastTick = CACurrentMediaTime()
        let l = CADisplayLink(target: self, selector: #selector(tick))
        l.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        l.add(to: .main, forMode: .common)
        link = l
    }

    @objc private func tick() {
        let now = CACurrentMediaTime()
        let dt = Float(min(max(now - lastTick, 0), 0.1))
        lastTick = now
        let hadAnimation = fadeFrom != nil || orbitTransition != nil
        var busy = false
        if let t0 = fadeFrom {
            let f = Float(min(1, Date().timeIntervalSince(t0) * 1000 / fadeMs))
            renderer.fade = f
            if f >= 1 { fadeFrom = nil } else { busy = true }
        }
        if renderer.fading(now) { busy = true }
        if let t = tween {
            let f = Float((now - t.start) / 0.45)
            let v = FollowCamera.between(t.from, t.to, size: SIMD2(Float(bounds.width), Float(bounds.height)), f)
            renderer.scale = v.scale; renderer.off = v.off
            moving2D()
            if f >= 1 { tween = nil } else { busy = true }
        }
        if !three && simd_length(fling) > 8 {
            moving2D()
            renderer.off += fling * dt
            fling *= pow(0.004, dt)
            busy = true
        } else {
            fling = .zero
        }
        if let tr = orbitTransition {
            let (sampled, done) = tr.sample(at: now)
            renderer.orbit = sampled
            notifyTriad()
            if done { orbitTransition = nil } else { busy = true }
        } else if simd_length(orbitVel) > OrbitGestureEngine.stopInertiaSpeed {
            var o = renderer.orbit
            o.spin(orbitVel * dt, Self.orbitSensitivity)
            renderer.orbit = o
            orbitVel *= pow(0.002, dt)
            notifyTriad()
            busy = true
        } else {
            orbitVel = .zero
        }
        let tracking = !three && renderer.moving2D
        if busy || hadAnimation || !tracking { setNeedsDisplay() }
        if !busy && !tracking {
            link?.invalidate()
            link = nil
        }
    }

    override func removeFromSuperview() {
        stopMoving2D()
        savePose()
        link?.invalidate()
        link = nil
        super.removeFromSuperview()
    }
}

extension PlotCanvas: UIGestureRecognizerDelegate {
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        // a finger on the mark in hand moves the mark, not the view; a second finger there still pinches
        if gestureRecognizer === panGesture, ink.tool == nil, ink.draft?.writing == nil, ink.takes(touch.location(in: self)) { return false }
        guard let v = touch.view else { return true }
        // Starting a pinch or pan over a comment must still move the plot.
        // The recognizer cancels the button press once movement begins.
        if v is PinButton { return gestureRecognizer === pinchGesture || gestureRecognizer === panGesture }
        return v === self || (!v.isDescendant(of: ink) && !(v is UIControl))
    }

    // Allow simultaneous pinch + pan ONLY among PlotCanvas's own gesture recognizers;
    // never share touches with parent ScrollViews, sheets, or UINavigationController's interactive pop.
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        other.view === self
    }

    // Ensure 1-finger orbit/pan inside the 3D canvas always wins over parent drawers, sheets, or edge-pop gestures.
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
        if (g === panGesture || g === marking) && other.view !== self { return true }
        return false
    }
}

struct PlotCanvasView: UIViewRepresentable {
    @Environment(\.backplaneLanguage) private var lang
    @Environment(\.colorScheme) private var scheme
    let frame: PlotFrame?
    let mesh: MeshFrame?
    /// the parts of this model streaming in after the bare board (nil for a model that has them in it)
    var parts: PartsFrame?
    var scope = ""
    var thermal = SIMD4<Float>(0, 25, 0, 0)
    let viewer: Viewer
    var cameraController: PlotCameraController? = nil
    var onFiner: ((String, [Double], Double) -> Void)?
    let pick: ((Int, Int)?) -> Void
    var sheet: (String) -> Void = { _ in }
    var onNote: (Double, Double) -> Void = { _, _ in }
    var onPin: (String) -> Void = { _ in }

    var pins: [ReviewPin] = []
    var draft: DesignDraft?
    /// What one finger draws; nil while it moves the view or selects.
    var tool: DesignMark.Tool?
    var highlights: [[Int]] = []
    var focusID: UUID?
    var focusPoint: [Float]?
    var childSheets: [DSheet] = []
    /// One finger draws a box (`onBox`, in the view's points); what the hub found in it, and whether the box stays.
    var boxing = false
    var onBox: (CGRect) -> Void = { _ in }
    var boxKept = false
    /// The steps of agents at work here, and whether the view goes along with them.
    var marks: [LiveMark] = []
    var working = false
    var follow: FollowState?

    func makeUIView(context: Context) -> UIView {
        guard let c = PlotCanvas(canvas: .zero) else {
            let l = UILabel()
            l.numberOfLines = 0
            l.font = .preferredFont(forTextStyle: .body)
            l.adjustsFontForContentSizeCategory = true
            l.text = Tr.k("native.viewer.metal")
            l.textAlignment = .center
            return l
        }
        return c
    }

    func updateUIView(_ v: UIView, context: Context) {
        guard let c = v as? PlotCanvas else {
            (v as? UILabel)?.text = Tr.k("native.viewer.metal")
            return
        }
        let source = scope + "\0" + (viewer.key.isEmpty ? viewer.layers : viewer.key) + "\0" + viewer.open
        if source != context.coordinator.source {
            context.coordinator.source = source; context.coordinator.shown = nil; context.coordinator.mesh = nil; context.coordinator.partsEpoch = -2; context.coordinator.partsCount = -1; context.coordinator.picked = ""
            c.bindSource(source)
            c.bumpSourceEpoch()
        }
        // the setting and the theme both redraw it at once (AppSettings is observed here)
        c.setGround(AppSettings.shared.viewerBackdrop(dark: scheme == .dark))
        if c.renderer.thermal != thermal { c.renderer.thermal = thermal; c.setNeedsDisplay() }
        c.margin = viewer.margin
        c.zmin = viewer.zmin
        c.zmax = viewer.zmax
        c.tap = viewer.tap
        c.fadeMs = Double(viewer.fade)
        c.onPick = pick
        c.onSheet = sheet
        if let f = frame, f.none.isEmpty {
            c.sheetHits = (viewer.sheets ?? []).compactMap { s in
                let n = (s.box ?? "").split(separator: " ").compactMap { Float($0) }
                guard n.count == 4 else { return nil }
                return (s.value, [min(n[0], n[2]) * 1000, min(n[1], n[3]) * 1000, max(n[0], n[2]) * 1000, max(n[1], n[3]) * 1000])
            }
            for child in childSheets {
                guard let box = child.boxUm else { continue }
                c.sheetHits.append((child.id, box))
            }
        } else {
            c.sheetHits = []
        }
        c.onNote = onNote
        c.onPin = onPin
        c.cameraController = cameraController
        c.onFiner = onFiner
        cameraController?.canvas = c
        c.onBox = onBox
        c.boxing = boxing
        if !boxKept && context.coordinator.boxKept { c.clearBox() }
        context.coordinator.boxKept = boxKept
        c.setPins(tool == nil ? (viewer.comments?.pins ?? pins) : [], lang: lang)
        c.barRoom = UIEdgeInsets(top: 56, left: 0, bottom: viewer.open == "3d" || viewer.open == "mech" ? 118 : 64, right: 0) // the view buttons, and Undo and Send
        c.drawReview(draft, tool: tool)
        c.renderer.top = viewer.top
        c.renderer.bottom = viewer.bottom
        c.renderer.orbit.fov = viewer.fov
        let three = viewer.open == "3d" || viewer.open == "mech"
        if c.renderer.three != three {
            if three { c.stopMoving2D() }
            c.renderer.three = three
        }
        if c.renderer.hiddenLayers != (viewer.off ?? 0) || c.renderer.dimLayers != (viewer.dim ?? 0) || c.renderer.liftLayer != (viewer.lift ?? 255) {
            c.renderer.hiddenLayers = viewer.off ?? 0
            c.renderer.dimLayers = viewer.dim ?? 0
            c.renderer.liftLayer = viewer.lift ?? 255
            c.setNeedsDisplay()
        }
        let changed = frame?.at != context.coordinator.shown || viewer.off != context.coordinator.hidden
        if let f = frame, f.at != context.coordinator.shown || (viewer.look ?? []) != context.coordinator.look {
            context.coordinator.shown = f.at
            context.coordinator.look = viewer.look ?? []
            c.show(f, bg: viewer.bg, slab: viewer.slab, look: viewer.look ?? [])
            #if DEBUG
            // headless checks: SIMCTL_CHILD_BACKPLANE_TAP=x,y (points) taps there once
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_TAP"], !context.coordinator.tapped {
                context.coordinator.tapped = true
                let xy = t.split(separator: ",").compactMap { Double($0) }
                if xy.count == 2 { DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { c.tap(at: CGPoint(x: xy[0], y: xy[1])) } }
            }
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_HOLD"], !context.coordinator.held {
                // a long press there (points), as a finger would
                context.coordinator.held = true
                let xy = t.split(separator: ",").compactMap { Double($0) }
                if xy.count == 2 { DispatchQueue.main.asyncAfter(deadline: .now() + 6) { c.hold(at: CGPoint(x: xy[0], y: xy[1])) } }
            }
            #endif
        }
        if three, let m = mesh, m.at != context.coordinator.mesh {
            context.coordinator.mesh = m.at
            c.showMesh(m, standalone: frame == nil)
        }
        #if DEBUG
        // headless checks: BACKPLANE_BOX=x0,y0,x1,y1 (points) draws that box once, as a finger would
        if let t = ProcessInfo.processInfo.environment["BACKPLANE_BOX"], !context.coordinator.dragged, frame != nil || mesh?.mesh != nil {
            context.coordinator.dragged = true
            let r = t.split(separator: ",").compactMap { Double($0) }
            if r.count == 4 { DispatchQueue.main.asyncAfter(deadline: .now() + 6) { c.drawBox(CGRect(x: min(r[0], r[2]), y: min(r[1], r[3]), width: abs(r[2] - r[0]), height: abs(r[3] - r[1]))) } }
        }
        #endif
        if three, parts?.epoch != context.coordinator.partsEpoch || (parts?.groups.count ?? 0) != context.coordinator.partsCount {
            context.coordinator.partsEpoch = parts?.epoch ?? -1
            context.coordinator.partsCount = parts?.groups.count ?? 0
            c.showParts(parts)
        }
        c.setMarks(marks, frame: frame?.at, model: working)
        let going = context.coordinator
        let moves = follow?.moves == true && tool == nil && draft?.writing == nil
        if moves, marks != going.marks || frame?.at != going.markedAt || mesh?.at != going.markedMesh || !going.moves {
            c.follow(always: going.wasPaused)
        }
        going.marks = marks; going.markedAt = frame?.at; going.markedMesh = mesh?.at; going.moves = moves; going.wasPaused = follow?.paused == true
        let state = context.coordinator
        let jump = focusID != nil && focusID != state.focusID
        if changed || focusID != state.focusID || viewer.picked != state.picked || highlights != state.highlights {
            state.picked = viewer.picked
            state.hidden = viewer.off
            state.highlights = highlights
            state.focusID = focusID
            c.finding = focusPoint
            c.mark(viewer.picked, matches: highlights, jump: jump)
            if jump, let p = focusPoint, p.count == 2 {
                c.focus(SIMD4(p[0], p[1], p[0], p[1]) * 1000)
            }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator {
        var boxKept = false
        var marks: [LiveMark] = []
        var markedAt: Date?, markedMesh: Date?
        var moves = false, wasPaused = false
        var focusID: UUID?
        var hidden: UInt32?
        var highlights: [[Int]] = []
        var source = ""
        var shown: Date?
        var look: [UInt32] = []
        var mesh: Date?
        var partsEpoch = -2
        var partsCount = -1
        var picked = ""
        var tapped = false
        var held = false
        var dragged = false
    }
}

extension Color {
    init(rgb: UInt32) {
        self.init(red: Double((rgb >> 16) & 255) / 255, green: Double((rgb >> 8) & 255) / 255, blue: Double(rgb & 255) / 255)
    }
}
