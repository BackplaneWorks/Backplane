import ImageIO
import QuickLookThumbnailing
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Share to Backplane, in every app's share sheet. The hubs come from the vault the app keeps, so nothing is asked again here.
final class ShareController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        WebCache.memoryOnly()
        Tr.lang = Tr.resolve(SurfaceVault.share.lang)
        let m = ShareModel(close: { [weak self] sent in
            ShareInbox.clear()
            if sent { self?.extensionContext?.completeRequest(returningItems: nil) } else { self?.extensionContext?.cancelRequest(withError: CocoaError(.userCancelled)) }
        })
        let host = UIHostingController(rootView: ShareView(m: m))
        addChild(host); view.addSubview(host.view); host.view.frame = view.bounds; host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]; host.didMove(toParent: self)
        isModalInPresentation = true // a swipe must not lose what was written
        let given = (extensionContext?.inputItems as? [NSExtensionItem] ?? [])
        Task { await m.take(given) }
    }
}

/// What the other app gave, copied to this extension's own folder: a large PDF goes from disk to disk, never through memory.
enum ShareInbox {
    static let folder = FileManager.default.temporaryDirectory.appendingPathComponent("share", isDirectory: true)
    static func clear() { try? FileManager.default.removeItem(at: folder) }

    static func item(_ p: NSItemProvider) async -> ShareItem? {
        func has(_ t: UTType) -> Bool { p.hasItemConformingToTypeIdentifier(t.identifier) }
        if !has(.fileURL) {
            if has(.url), let u = await object(p, NSURL.self) as URL?, !u.isFileURL { return ShareItem(kind: .link, name: u.host() ?? u.absoluteString, text: u.absoluteString) }
            if has(.plainText), !p.registeredTypeIdentifiers.contains(where: { UTType($0)?.conforms(to: .image) == true || UTType($0)?.conforms(to: .pdf) == true }), let s = await object(p, NSString.self) as String?, !s.isEmpty { return ShareItem(kind: .text, name: Tr.k("surface.share.text"), text: s) }
        }
        let types = p.registeredTypeIdentifiers.compactMap { UTType($0) }
        guard let t = types.first(where: { $0.conforms(to: .image) }) ?? types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) ?? types.first else { return nil }
        guard var f = await file(p, t) else { return nil }
        // an iPhone's own photo is HEIC, which most agents cannot open
        if t.conforms(to: .heic) || t.conforms(to: .heif), let j = jpeg(f) { f = j }
        let size = (try? FileManager.default.attributesOfItem(atPath: f.path)[.size] as? NSNumber)?.int64Value ?? 0
        return ShareItem(kind: t.conforms(to: .image) ? .image : .file, name: f.lastPathComponent, file: f, bytes: size)
    }
    private static func object<T: NSItemProviderReading & Sendable>(_ p: NSItemProvider, _: T.Type) async -> T? {
        await withCheckedContinuation { c in _ = p.loadObject(ofClass: T.self) { o, _ in c.resume(returning: o as? T) } }
    }
    private static func file(_ p: NSItemProvider, _ t: UTType) async -> URL? {
        let name = p.suggestedName
        return await withCheckedContinuation { c in
            // the file is gone when this closure returns: copied inside it, which on this disk costs no space
            _ = p.loadFileRepresentation(forTypeIdentifier: t.identifier) { u, _ in
                guard let u else { return c.resume(returning: nil) }
                let d = folder.appendingPathComponent(UUID().uuidString, isDirectory: true)
                var n = name ?? u.lastPathComponent
                if (n as NSString).pathExtension.isEmpty { let e = u.pathExtension.isEmpty ? t.preferredFilenameExtension ?? "" : u.pathExtension; if !e.isEmpty { n += "." + e } }
                let to = d.appendingPathComponent(n.replacingOccurrences(of: "/", with: "-"))
                do { try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true); try FileManager.default.copyItem(at: u, to: to); c.resume(returning: to) } catch { c.resume(returning: nil) }
            }
        }
    }
    private static func jpeg(_ u: URL) -> URL? {
        let o: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 3072]
        let to = u.deletingPathExtension().appendingPathExtension("jpg")
        guard let s = CGImageSourceCreateWithURL(u as CFURL, nil), let i = CGImageSourceCreateThumbnailAtIndex(s, 0, o as CFDictionary),
              let d = CGImageDestinationCreateWithURL(to as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(d, i, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
        return CGImageDestinationFinalize(d) ? to : nil
    }
    static func picture(_ u: URL, side: CGFloat, scale: CGFloat) async -> UIImage? {
        try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: .init(fileAt: u, size: CGSize(width: side, height: side), scale: scale, representationTypes: .thumbnail)).uiImage
    }
}

@MainActor
@Observable
final class ShareModel {
    enum Phase: Equatable { case reading, ready, unpaired, offline, nothing, sending(Double), sent, failed(String) }
    private(set) var phase: Phase = .reading
    private(set) var items: [ShareItem] = []
    /// How many of the things shared could not be read: said before Send, never left out in silence.
    private(set) var lost = 0
    private(set) var overview = Overview(hubs: [])
    private(set) var groups: [ShareTarget.Group] = []
    var target: ShareTarget? { didSet { if target?.hub != oldValue?.hub || target?.kind != oldValue?.kind { model = [:]; Task { await readModels() } } } }
    var words = ""
    /// For a new thread: what to run it with; empty is the hub's own choice.
    var model: [String: String] = [:]
    private(set) var models: [ShareModelOption] = []
    let close: (Bool) -> Void
    @ObservationIgnored private lazy var job = ShareJob(.init(
        call: { hub, m, p in try await HubWire.call(try SurfaceHubs.hub(hub).socket, m, p, seconds: 30) },
        upload: { hub, thread, item, sent in try await HubFiles.upload(try SurfaceHubs.hub(hub).socket, thread: thread, item, sent: sent) }))
    init(close: @escaping (Bool) -> Void) { self.close = close }

    var maxMb: Int { overview.hubs.first { $0.key == target?.hub }?.glance.maxMb ?? 0 }
    var tooBig: ShareItem? { ShareJob.tooBig(items, maxMb: maxMb) }
    var hidden: Bool { overview.streamer }
    var away: [String] { overview.hubs.filter { !$0.live }.map(\.name) }
    var busy: Bool { if case .sending = phase { true } else { phase == .sent } }
    var canSend: Bool { target != nil && !items.isEmpty && tooBig == nil && !busy }

    func take(_ given: [NSExtensionItem]) async {
        async let hubs: Void = look()
        var read: [ShareItem?] = []
        for p in given.flatMap({ $0.attachments ?? [] }) { read.append(await ShareInbox.item(p)) }
        var got = read.compactMap { $0 }
        lost = ShareJob.lost(read)
        // a page shared from Safari gives its address and its title: the title is the name of the link
        if got.count == 1, got[0].kind == .link, let t = given.first?.attributedContentText?.string, !t.isEmpty { got[0].name = t }
        items = got
        await hubs
        if items.isEmpty { phase = .nothing }
    }
    func look() async {
        phase = .reading
        let s = SurfaceVault.share
        guard !s.hubs.isEmpty else { phase = .unpaired; return }
        overview = await SurfaceHubs.overview(s)
        groups = ShareTarget.groups(overview)
        guard !groups.isEmpty else { phase = .offline; return }
        let all = groups.flatMap(\.rows), kept = UserDefaults.standard.string(forKey: "target")
        target = all.first { $0.id == target?.id } ?? all.first { $0.id == kept } ?? all.first { $0.hub == s.current } ?? all.first
        phase = .ready
    }
    private func readModels() async {
        models = []
        guard let t = target, t.kind == .project, let h = try? SurfaceHubs.hub(t.hub), let d = try? await HubWire.call(h.socket, "models.list") else { return }
        struct Row: Decodable { var value: String; var label: String?; var ok: Bool? }
        struct List: Decodable { var models: [String: [Row]] }
        guard target?.acceptsModels(from: t.hub) == true, let l = try? JSONDecoder().decode(List.self, from: d) else { return }
        models = l.models.sorted { $0.key < $1.key }.flatMap { p, rows in rows.filter { $0.ok != false && !$0.value.isEmpty }.map { ShareModelOption(provider: p, value: $0.value, label: $0.label ?? $0.value) } }
    }
    var second: Bool { target.map { job.differs($0, words: words, model: model) } ?? false }
    func send() async {
        guard canSend, let t = target else { return }
        phase = .sending(0)
        do {
            _ = try await job.send(t, words: words, items: items, model: t.kind == .project ? model : [:]) { p in Task { @MainActor in if case .sending(let was) = self.phase { self.phase = .sending(max(was, p)) } } }
            UserDefaults.standard.set(t.id, forKey: "target")
            phase = .sent
            UIAccessibility.post(notification: .announcement, argument: Tr.k("surface.sent"))
            try? await Task.sleep(for: .seconds(2.5))
            if phase == .sent { close(true) }
        } catch { phase = .failed(SurfaceError.text(error)) }
    }
}
