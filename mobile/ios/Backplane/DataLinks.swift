import SwiftUI

// A tap on a link in a message (docs/PHONE-DATA.md, "Links in messages"). Web addresses open in Safari, emails and phone numbers in the system's Mail and Phone
// (SwiftUI's openURL; a long press shows the system's Open / Copy / Share menu). A backplane:// link or a path is asked of the hub (link.resolve), which says
// what it opens: a thread (also one on a linked machine), a project, a room, a file at a line, or a short note why not. The root screen follows `linkTarget`.
struct DLinkReply: Decodable {
    var kind: String; var thread: String; var project: String; var room: String; var path: String; var absPath: String; var route: String; var line: Int; var note: String; var page: String; var name: String; var size: Int64; var swarm: Bool
    enum CodingKeys: String, CodingKey { case kind, thread, project, room, path, absPath, route, line, note, page, name, size, swarm }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        kind = c.str(.kind); thread = c.str(.thread); project = c.str(.project); room = c.str(.room); path = c.str(.path); absPath = c.str(.absPath); route = c.str(.route); line = c.int(.line); note = c.str(.note); page = c.str(.page); name = c.str(.name)
        size = (try? c.decode(Int64.self, forKey: .size)) ?? Int64(c.int(.size))
        swarm = (try? c.decode(Bool.self, forKey: .swarm)) ?? false
    }
}

extension DataClient {
    var sectionProjectRefs: [ProjectBreadcrumbRef] {
        sections.filter { $0.kind == "projects" }.flatMap(\.rows).map {
            ProjectBreadcrumbRef(id: $0.id, key: $0.key.isEmpty ? $0.nav : $0.key, title: $0.title)
        }
    }

    /// A link can name a project absent from the visible section, or use its hub-qualified id.
    func projectRoute(_ id: String, history: Bool = false) -> DProjectRoute? {
        let projs = projects.map { ProjectBreadcrumbRef(id: $0.id, key: $0.key, title: $0.title) }
        let owner = projects.first { $0.newOn.contains { $0.value == id } }
        guard let target = Home.projectBreadcrumb(projectId: owner?.id ?? id, history: history, projects: projs,
                                                  sectionProjects: sectionProjectRefs, hasSections: has("sections")) else { return nil }
        return DProjectRoute(key: target.key, title: target.title)
    }

    /// Extracts trailing `#L<n>` / `#L<n>-L?<m>` or `:<n>` / `:<n>:<m>` line suffixes preserved across `absPath` rewrites.
    private func dLinkLineAnchor(_ text: String) -> String {
        if let r = text.range(of: #"#L\d+(?:-L?\d+)?$"#, options: .regularExpression) {
            return String(text[r])
        }
        let noFrag = text.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? text
        if let r = noFrag.range(of: #"(?::\d+){1,2}$"#, options: .regularExpression) {
            return String(noFrag[r])
        }
        return ""
    }

    /// What to ask the hub for a tapped link: a backplane:// address (this build's own scheme counts as it), or the path a bppath: link carries.
    private func linkText(_ url: URL) -> String? {
        if let p = dPathFrom(url) { return p }
        let s = url.absoluteString
        if url.scheme == "backplane" { return s }
        if url.scheme == AppIdentity.scheme { return "backplane" + s.dropFirst(AppIdentity.scheme.count) }
        return nil
    }

    /// A file of the hub's machine a tapped path names, when this phone downloads it rather than asking link.resolve: a share (`/s/<token>/<name>`),
    /// or a file a reply of `thread` lists (feature fileLinks) that Backplane's viewers do not draw (`view` ones open in them, as before).
    func download(_ path: String, thread: String, viewToo: Bool = false) -> Bool {
        if let s = FileFetch.shareRoute(path) { DDownloads.shared.share(s); return true }
        guard has("fileLinks"), let f = FileFetch.find(path, in: (entries[thread] ?? []).flatMap(\.files)), viewToo || f.open != "view" else { return false }
        DDownloads.shared.file(f, thread: thread); return true
    }

    func openLink(_ url: URL, thread: String, project: String = "", basePath: String = "") {
        guard let text = linkText(url) else {
            let label = url.lastPathComponent.isEmpty ? url.absoluteString : url.lastPathComponent
            say(dLinkFailureNote(target: label, reason: Tr.t("That link does not open here.")))
            return
        }
        let tappedPath = dPathFrom(url)
        let failTarget = tappedPath ?? text
        if let p = tappedPath, let s = FileFetch.shareRoute(p) { DDownloads.shared.share(s); return }
        let listed = tappedPath.flatMap { FileFetch.find($0, in: (entries[thread] ?? []).flatMap(\.files)) }
        if has("fileLinks"), let f = listed, f.open != "view" {
            DDownloads.shared.file(f, thread: thread); return
        }
        let origin = LinkOrigin(hub: usingKey)
        Task {
            // a link tapped before the hub has said hello (a cached list, just launched) waits a moment for it: only the hub knows what `desktop~t9` is
            var waited = 0
            while !(conn == .online && has("links")) && waited < 50 {
                guard origin.accepts(usingKey) else { return }
                try? await Task.sleep(nanoseconds: 100_000_000); waited += 1
            }
            guard origin.accepts(usingKey) else { return }
            // a hub that does not know link.resolve: a thread link as before, the rest says so
            guard has("links") else {
                if let u = URL(string: text), u.host == "thread", let id = u.pathComponents.dropFirst().first, !id.isEmpty { linkTarget = DLinkTarget(kind: .thread, id: id) }
                else if let u = URL(string: text), u.host == "settings" { linkTarget = DLinkTarget(kind: .settings, id: u.pathComponents.dropFirst().first ?? "") }
                else { say(dLinkFailureNote(target: failTarget, reason: Tr.t("Update the hub to open this link."))) }
                return
            }
            do {
                let targetURL: String
                if let f = listed, !f.absPath.isEmpty {
                    let anchor = dLinkLineAnchor(text)
                    targetURL = (!anchor.isEmpty && dLinkLineAnchor(f.absPath).isEmpty) ? (f.absPath + anchor) : f.absPath
                } else {
                    targetURL = text
                }
                var params: [String: Any] = ["url": targetURL, "thread": thread]
                let proj = (listed?.project.isEmpty == false) ? listed!.project : project
                if !proj.isEmpty { params["project"] = proj }
                if !basePath.isEmpty { params["basePath"] = basePath }
                let r: DLinkReply = try await call("link.resolve", params)
                guard origin.accepts(usingKey) else { return }
                switch r.kind {
                case "thread": linkTarget = .reference(kind: r.kind, id: r.thread)
                case "project": linkTarget = .reference(kind: r.kind, id: r.project)
                case "room": linkTarget = .reference(kind: r.kind, id: r.room, swarm: r.swarm, name: r.name)
                case "file": linkTarget = DLinkTarget(kind: .file, id: r.thread, path: r.path, line: r.line)
                case "download": DDownloads.shared.file(DFileLink(path: r.path, name: r.name, size: r.size, open: "download", project: r.project), thread: thread)
                case "share":
                    if let s = FileFetch.shareRoute(r.route) { DDownloads.shared.share(s) }
                    else { say(dLinkFailureNote(target: failTarget, reason: Tr.t(r.note.isEmpty ? "That link does not open here." : r.note))) }
                case "settings": linkTarget = DLinkTarget(kind: .settings, id: r.page)
                default:
                    // a file the reply lists that no viewer here opens is downloaded instead
                    if let p = tappedPath, download(p, thread: thread, viewToo: true) { break }
                    say(dLinkFailureNote(target: failTarget, reason: Tr.t(r.note.isEmpty ? "That link does not open here." : r.note)))
                }
            } catch {
                guard origin.accepts(usingKey) else { return }
                say(dLinkFailureNote(target: failTarget, reason: conn == .online ? error.localizedDescription : Tr.t("Not connected to the hub.")))
            }
        }
    }

    /// A short note over the screen, gone by itself.
    func say(_ note: String) {
        linkNote = note
        Task { try? await Task.sleep(nanoseconds: 3_500_000_000); if linkNote == note { linkNote = "" } }
    }
}

/// The note a link that opens nothing leaves.
struct DLinkNote: View {
    let client: DataClient
    var body: some View {
        #if DEBUG
        Text(client.lastLink).font(.system(size: 1)).frame(width: 2, height: 2).opacity(0.02).accessibilityIdentifier("link.last").allowsHitTesting(false)
        #endif
        if !client.linkNote.isEmpty {
            Text(Tr.t(client.linkNote)).dui(13).foregroundStyle(BackplaneDesign.text).multilineTextAlignment(.leading).padding(.horizontal, 12).padding(.vertical, 9)
                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                .padding(.vertical, 4).padding(.horizontal, 16).allowsHitTesting(false).transition(.opacity).accessibilityIdentifier("link.note")
        }
    }
}

/// Plain text with its links tappable (a user's message, a room post, a note): not Markdown, so `*` and `_` stay as typed. Selectable.
struct DLinkText: View {
    let text: String
    var size: CGFloat = 15
    var mono = false
    var thread = ""
    var links: [DNamedLink] = []
    @ScaledMetric(relativeTo: .footnote) private var scaled: CGFloat = 15
    init(text: String, size: CGFloat = 15, mono: Bool = false, thread: String = "", links: [DNamedLink] = []) {
        self.text = text; self.size = size; self.mono = mono; self.thread = thread; self.links = links
        _scaled = ScaledMetric(wrappedValue: size, relativeTo: .footnote)
    }
    var body: some View {
        Text(dLinked(streamed(text), size: scaled, mono: mono, links: links)).textSelection(.enabled)
            .environment(\.openURL, OpenURLAction { url in dMdOpen(url, thread: thread) })
    }
}

private final class DLinkedCache { nonisolated(unsafe) static let c = NSCache<NSString, Box>(); final class Box { let v: AttributedString; init(_ v: AttributedString) { self.v = v } } }
@MainActor func dLinked(_ text: String, size: CGFloat, mono: Bool = false, links: [DNamedLink] = []) -> AttributedString {
    let key = "\(mono ? "m" : "s")|\(Int(size.rounded()))|" + links.map { $0.ref + "\u{1}" + $0.text + "\u{1}" + $0.open }.joined(separator: "\u{2}") + "|" + Tr.lang + "|" + text
    // The directory can arrive after the message, or change on switching hubs.
    let hasPercent = text.contains("%")
    if !hasPercent, let c = DLinkedCache.c.object(forKey: key as NSString) { return c.v }
    var out = AttributedString()
    for run in dNameText(text, links: links, projects: hasPercent ? DataClient.shared.projectLinks : DProjectLinks(), words: dRefWords).runs {
        var a = dLinkSpan(run.text, url: run.url)
        a.font = mono ? Font.mono(size: size, weight: .regular) : Font.system(size: size, weight: .regular)
        if let u = run.url {
            a.foregroundColor = BackplaneDesign.accent
            if dRefKind(u.absoluteString).isEmpty { a.underlineStyle = .single } else { a.backgroundColor = BackplaneDesign.accent.opacity(0.14) }
        }
        out.append(a)
    }
    if !hasPercent { DLinkedCache.c.setObject(DLinkedCache.Box(out), forKey: key as NSString) }
    return out
}
