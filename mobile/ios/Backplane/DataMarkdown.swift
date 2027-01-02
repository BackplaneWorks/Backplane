import SwiftUI
import UIKit

// A message's Markdown for the data app, as the desktop draws it (native/gpui/src/screens/md.rs): headings, bold, italic, strike, inline code,
// fenced code with Copy, bullet, numbered and to-do lists, quotes, tables that scroll sideways, links (backplane://thread/<id> opens the thread),
// images, rules. The same grammar as the Android app's DataMarkdown.kt.
// A reply that is still arriving is parsed again as it grows: whatever is not closed yet (a fence, a **, a table's separator) shows as it stands.
// Parsed blocks and styled text are cached by their source text, so a message that did not change costs nothing to draw again.
private final class DMdCache {
    nonisolated(unsafe) static let blocks: NSCache<NSString, Box<[DMdBlock]>> = {
        let c = NSCache<NSString, Box<[DMdBlock]>>()
        c.countLimit = 512
        c.totalCostLimit = 4 << 20
        return c
    }()
    nonisolated(unsafe) static let inline: NSCache<NSString, Box<AttributedString>> = {
        let c = NSCache<NSString, Box<AttributedString>>()
        c.countLimit = 1024
        return c
    }()
}
private final class Box<T> { let v: T; init(_ v: T) { self.v = v } }

func dMdBlocks(_ src: String) -> [DMdBlock] {
    if let c = DMdCache.blocks.object(forKey: src as NSString) { return c.v }
    let b = parseBlocks(src.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n"))
    DMdCache.blocks.setObject(Box(b), forKey: src as NSString, cost: src.utf8.count); return b
}

// MARK: inline

/// `ui`: prose in the system face (code spans stay mono); else every run is mono (a tool's or the hub's note).
private struct Fmt { var bold = false, italic = false, strike = false, link: URL? = nil, showLink = true, ui = false, allowRelativePaths = true }

private func find(_ s: [Character], _ tok: [Character], from: Int) -> Int? {
    guard from >= 0, !tok.isEmpty, s.count >= tok.count else { return nil }
    var i = from
    while i + tok.count <= s.count { if Array(s[i..<i + tok.count]) == tok { return i }; i += 1 }
    return nil
}

private func inl(_ s: [Character], _ f: Fmt, _ size: CGFloat, _ out: inout AttributedString, _ depth: Int, _ textColor: Color) {
    func put(_ t: String, _ f: Fmt, code: Bool = false) {
        var a = dLinkSpan(t, url: f.link)
        let sz = code ? size - 0.5 : size
        if f.ui && !code {
            let base = Font.system(size: sz, weight: f.bold ? .bold : .regular)
            a.font = f.italic ? base.italic() : base
        } else if f.italic {
            // the bundled mono face has no italic: slant it (about 12 degrees)
            let ui = Mono.uiFont(size: sz, weight: f.bold ? .bold : .regular)
            a.font = Font(UIFont(descriptor: ui.fontDescriptor.withMatrix(CGAffineTransform(a: 1, b: 0, c: 0.21, d: 1, tx: 0, ty: 0)), size: sz))
        } else { a.font = Font.mono(size: sz, weight: f.bold ? .bold : .regular) }
        if f.strike { a.strikethroughStyle = .single }
        var run: DRunStyle = []   // the same again for Select text (SelectText.swift)
        if f.bold { run.insert(.bold) }; if f.italic { run.insert(.italic) }; if code { run.insert(.code) }; if f.strike { run.insert(.strike) }; if f.link != nil, f.showLink { run.insert(.link) }
        a[DRunStyleKey.self] = run
        if code { a.backgroundColor = BackplaneDesign.raised }
        if let u = f.link {
            if f.showLink, !dRefKind(u.absoluteString).isEmpty { a.foregroundColor = Kit.accent; a.backgroundColor = Kit.well } // a thread, project, room or bot is a pill
            else if f.showLink { a.foregroundColor = Kit.accent; a.underlineStyle = .single }
            else { a.foregroundColor = textColor }
        }
        out.append(a)
    }
    var i = 0; var plain = ""
    func flush() { if !plain.isEmpty { put(plain, f); plain = "" } }
    while i < s.count {
        let c = s[i]
        if depth > 8 { plain += String(s[i...]); break }
        if c == "\\", i + 1 < s.count, "\\`*_{}[]()#+-.!|~<>".contains(s[i + 1]) { plain.append(s[i + 1]); i += 2; continue }
        if c == "`" {
            var n = 0; while i + n < s.count, s[i + n] == "`" { n += 1 }
            let tick = [Character](repeating: "`", count: n)
            if let e = find(s, tick, from: i + n) {
                flush(); var inner = String(s[(i + n)..<e]); if inner.hasPrefix(" "), inner.hasSuffix(" "), !inner.trimmingCharacters(in: .whitespaces).isEmpty { inner = inner.trimmingCharacters(in: .whitespaces) }
                var g = f
                if f.link == nil {
                    let innerChars = Array(inner)
                    if let (we, wu) = dWebLink(innerChars, 0), we == innerChars.count,
                       !(wu.scheme == "http" || wu.scheme == "https") || !(wu.host ?? "").isEmpty {
                        g.link = wu; g.showLink = true
                    } else if let p = dFileURLPath(inner) ?? dSandboxURLPath(inner), let u = dPathURL(p) {
                        g.link = u; g.showLink = true
                    } else if dIsPathText(inner), (f.allowRelativePaths || dIsAbsoluteOrSelfRootedPath(inner)), let u = dPathURL(inner) {
                        g.link = u; g.showLink = true
                    } else if let u = Copyable.copyURL(inner) {
                        g.link = u; g.showLink = false
                    }
                }
                put(inner, g, code: true)
                i = e + n; continue
            }
            plain += String(tick); i += n; continue
        }
        if c == "[" || (c == "!" && i + 1 < s.count && s[i + 1] == "[") {
            let st = c == "!" ? i + 1 : i
            var d = 0, j = st, close = -1
            while j < s.count { if s[j] == "\\" { j += 2; continue }; if s[j] == "[" { d += 1 } else if s[j] == "]" { d -= 1; if d == 0 { close = j; break } }; j += 1 }
            if close > 0, close + 1 < s.count, s[close + 1] == "(" {
                var pd = 0, k = close + 1, end = -1
                while k < s.count { if s[k] == "(" { pd += 1 } else if s[k] == ")" { pd -= 1; if pd == 0 { end = k; break } }; k += 1 }
                if end > 0 {
                    let rawDest = String(s[(close + 2)..<end])
                    let label = Array(s[(st + 1)..<close])
                    flush(); var g = f; g.link = dLinkURL(rawDest, allowRelativePaths: f.allowRelativePaths); g.showLink = g.link != nil
                    if c == "!" { let u = rawDest.trimmingCharacters(in: .whitespaces); put(label.isEmpty ? u : String(label), g) } else { inl(label, g, size, &out, depth + 1, textColor) }
                    i = end + 1; continue
                }
            }
        }
        if f.link == nil, let (e, u) = dWebLink(s, i) { flush(); var g = f; g.link = u; g.showLink = true; put(String(s[i..<e]), g); i = e; continue }
        if c == "*" || c == "_", i + 2 < s.count, s[i + 1] == c, !s[i + 2].isWhitespace, c == "*" || i == 0 || !(s[i - 1].isLetter || s[i - 1].isNumber) {
            let tok = [c, c]; var e = find(s, tok, from: i + 2)
            while let x = e, x > 0, s[x - 1].isWhitespace { e = find(s, tok, from: x + 2) }
            while let x = e, x + 2 < s.count, s[x + 2] == c { e = x + 1 }
            if let x = e, x > i + 2 { flush(); var g = f; g.bold = true; inl(Array(s[(i + 2)..<x]), g, size, &out, depth + 1, textColor); i = x + 2; continue }
        }
        if c == "~", i + 2 < s.count, s[i + 1] == "~", !s[i + 2].isWhitespace, let x = find(s, ["~", "~"], from: i + 2), x > i + 2 {
            flush(); var g = f; g.strike = true; inl(Array(s[(i + 2)..<x]), g, size, &out, depth + 1, textColor); i = x + 2; continue
        }
        if c == "*" || c == "_", i + 1 < s.count, !s[i + 1].isWhitespace, s[i + 1] != c, c == "*" || i == 0 || !(s[i - 1].isLetter || s[i - 1].isNumber) {
            var j = i + 1; var e = -1
            while j < s.count {
                if s[j] == "\\" { j += 2; continue }
                if s[j] == "`", let q = find(s, ["`"], from: j + 1) { j = q + 1; continue }
                if s[j] == c {
                    if j + 1 < s.count, s[j + 1] == c { j += 2; continue }
                    if !s[j - 1].isWhitespace, c == "*" || j + 1 == s.count || !(s[j + 1].isLetter || s[j + 1].isNumber) { e = j; break }
                }
                j += 1
            }
            if e > i + 1 { flush(); var g = f; g.italic = true; inl(Array(s[(i + 1)..<e]), g, size, &out, depth + 1, textColor); i = e + 1; continue }
        }
        // emails, phone numbers and file paths in running text
        if f.link == nil, let (e, u) = dAutoLink(s, i, allowRelativePaths: f.allowRelativePaths) { flush(); var g = f; g.link = u; g.showLink = true; put(String(s[i..<e]), g); i = e; continue }
        plain.append(c); i += 1
    }
    flush()
}

func dMdInline(_ text: String, size: CGFloat, bold: Bool = false, textColor: Color = BackplaneDesign.text, toneKey: String = "text", ui: Bool = false, allowRelativePaths: Bool = true) -> AttributedString {
    let key = "\(size)|\(bold)|\(toneKey)|\(ui)|\(allowRelativePaths)|" + text
    if let c = DMdCache.inline.object(forKey: key as NSString) { return c.v }
    var out = AttributedString(); inl(Array(text), Fmt(bold: bold, ui: ui, allowRelativePaths: allowRelativePaths), size, &out, 0, textColor)
    DMdCache.inline.setObject(Box(out), forKey: key as NSString); return out
}

// MARK: pictures

final class DMdPics {
    nonisolated(unsafe) static let cache: NSCache<NSString, DDecodedImage> = {
        let cache = NSCache<NSString, DDecodedImage>()
        cache.countLimit = 48
        cache.totalCostLimit = 32 << 20
        return cache
    }()
    static func load(_ url: String) async -> DDecodedImage? {
        if let i = cache.object(forKey: url as NSString) { return i }
        let data: Data?
        if let route = dInlineImageRoute(url) {
            let link = await MainActor.run { DataClient.shared.link }
            guard let link, let u = Pairing.http(link, path: route, token: false) else { return nil }
            var req = URLRequest(url: u)
            if route.hasPrefix("/blob/"),
               let w = Pairing.socket(link),
               let tok = URLComponents(url: w, resolvingAgainstBaseURL: false)?.queryItems?.first(where: { $0.name == "token" })?.value,
               !tok.isEmpty {
                req.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization")
            }
            guard let (d, r) = try? await URLSession.shared.data(for: req),
                  (r as? HTTPURLResponse)?.statusCode == 200 else { return nil }
            data = d
        } else {
            guard let u = URL(string: url), u.scheme == "https" || u.scheme == "http",
                  let (d, r) = try? await URLSession.shared.data(from: u),
                  (r as? HTTPURLResponse)?.statusCode == 200 else { return nil }
            data = d
        }
        guard let d = data,
              let dec = await Task.detached(priority: .userInitiated, operation: { DDecodedImage.decode(d, maxPixelSize: 1400) }).value else { return nil }
        let bytes = (dec.animated?.frames ?? [dec.image]).reduce(0) { total, frame in
            guard let cg = frame.cgImage else { return total }
            return total + cg.bytesPerRow * cg.height
        }
        cache.setObject(dec, forKey: url as NSString, cost: bytes)
        return dec
    }
}

/// The app's own words for a reference the hub has no name for.
func dRefWords(_ kind: String, _ missing: Bool, _ away: Bool) -> String {
    switch (kind, missing) {
    case ("project", false): return Tr.k("pill.kind.project")
    case ("room", false): return Tr.k("pill.kind.room")
    case ("bot", false): return Tr.k("pill.kind.bot")
    case (_, false): return Tr.k("pill.kind.thread")
    case ("project", true): return Tr.k("ref.project.unknown")
    case ("room", true): return Tr.k("ref.room.unknown")
    case ("bot", true): return Tr.k("ref.bot.unknown")
    default: return Tr.k(away ? "ref.thread.away" : "ref.thread.unknown")
    }
}

// MARK: views

struct DataMarkdown: View {
    let text: String
    /// the thread the message is in: a file path in it is looked for in that thread's project
    var thread = ""
    /// a reply's images (the hub's list, data/1 `images`) and its entry: a line of pictures is drawn as them (one inline, several as a
    /// carousel: ReplyImages), a picture named in a sentence under that block; a tap on one, or on its path, opens them all full screen
    var entry = ""
    var images: [String] = []
    /// what to copy, as the hub listed it (`copy: [{text, cmd}]`); nil: the same rules decide here (Copyable)
    var copy: [DCopyPiece]? = nil
    var textColor: Color = BackplaneDesign.text
    var toneKey = "text"
    var baseSize: CGFloat = 13
    /// the whole of it mono at baseSize (a tool's or the hub's note); else prose is the system face a size up, code staying mono
    var mono = false
    /// whether bare relative file paths (`src/main.rs`) auto-linkify; false in bots and unbound chats (mirrors web/GPUI)
    var allowRelativePaths = true
    /// whether blocks expand to fill the available width; false for snug right-aligned user bubbles
    var fillWidth = true
    /// optional project id when rendering outside a thread (e.g. project README, Goal & notes, or a swarm post without a thread)
    var project = ""
    /// optional project-relative path of the Markdown file being viewed, so document-relative links resolve against its directory
    var basePath = ""
    /// what the hub calls the Backplane references of the text (data/1 `links`): shown in the id's place
    var links: [DNamedLink] = []
    /// Select text (SelectText.swift): while true the words stand as one selectable text
    var selecting: Binding<Bool> = .constant(false)
    @ScaledMetric(relativeTo: .footnote) private var body13: CGFloat = 13
    @State private var viewer: DReplyOpen?
    @Environment(\.runInTerminal) private var runInTerminal
    var body: some View {
        let layout = dMdLayout(streamed(text), images: images)
        // a file of the project (basePath) keeps its bytes; a message names what it links
        let blocks = dMdBlocks(basePath.isEmpty ? dNameLinks(layout.text, links: links, images: layout.loose, projects: layout.text.contains("%") ? DataClient.shared.projectLinks : DProjectLinks(), words: dRefWords) : layout.text)
        let (entry, all) = (entry, images)
        let show: (String) -> Void = { viewer = DReplyOpen(entry: entry, all: all, start: ReplyImages.start($0, in: all)) }
        let pics = images.isEmpty ? nil : DMdPicPlan(blocks: blocks, entry: entry, layout: layout, open: show)
        let resolvedThread = thread.isEmpty && !project.isEmpty ? "project-home-\(project)" : thread
        Group {
            if selecting.wrappedValue {
                DSelectText(text: DSelectable.markdown(blocks, slots: layout.slots.count, size: body13 * baseSize / 13 + (mono ? 0 : 1), color: textColor, mono: mono, paths: allowRelativePaths), on: selecting, fill: fillWidth)
            } else {
                DMdBlocks(blocks: blocks, pics: pics, copy: copy, textColor: textColor, toneKey: toneKey, baseSize: baseSize, mono: mono, allowRelativePaths: allowRelativePaths, fillWidth: fillWidth)
            }
        }
            .environment(\.openURL, OpenURLAction { url in
                if let copyText = Copyable.copyFrom(url) {
                    UIPasteboard.general.string = Copyable.exact(copyText)
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    UIAccessibility.post(notification: .announcement, argument: Tr.t("Copied"))
                    DataClient.shared.say(Tr.t("Copied"))
                    return .handled
                }
                if let cmd = Copyable.runFrom(url) {
                    runInTerminal?(cmd)
                    return .handled
                }
                if let p = dPathFrom(url), images.contains(p) { show(p); return .handled }
                return dMdOpen(url, thread: resolvedThread, project: project, basePath: basePath)
            })
            .fullScreenCover(item: $viewer) { DReplyViewer(open: $0) { viewer = nil } }
    }
}

/// Where a reply's pictures go (ReplyImages.layout): `slots` stand where their lines were; a `loose` picture (named inside a sentence, a
/// quote or a table) goes under the first block that names it, the rest at the end. `open` shows them all, full screen, from the one tapped.
struct DMdPicPlan {
    let entry: String
    let slots: [[String]]
    let open: (String) -> Void
    var at: [Int: [String]] = [:]
    var rest: [String] = []
    init(blocks: [DMdBlock], entry: String, layout: ReplyImages.Layout, open: @escaping (String) -> Void) {
        self.entry = entry; self.slots = layout.slots; self.open = open
        for p in layout.loose {
            if let i = blocks.firstIndex(where: { dMdNames($0, p) }) { at[i, default: []].append(p) } else { rest.append(p) }
        }
    }
    func slot(_ paragraph: String) -> [String]? { ReplyImages.slot(paragraph, count: slots.count).map { slots[$0] } }
}
private func dMdNames(_ b: DMdBlock, _ path: String) -> Bool {
    switch b {
    case .p(let s), .h(_, let s), .li(_, _, _, let s): return s.contains(path)
    case .image(_, let u): return u == path
    case .quote(let inner): return inner.contains { dMdNames($0, path) }
    case .table(let head, _, let rows): return head.contains { $0.contains(path) } || rows.contains { row in row.contains { $0.contains(path) } }
    default: return false
    }
}
private final class DMdLayouts {
    nonisolated(unsafe) static let cache: NSCache<NSString, Box<ReplyImages.Layout>> = {
        let cache = NSCache<NSString, Box<ReplyImages.Layout>>()
        cache.countLimit = 512
        return cache
    }()
}
func dMdLayout(_ text: String, images: [String]) -> ReplyImages.Layout {
    if images.isEmpty { return ReplyImages.Layout(text: text, slots: [], loose: []) }
    let key = images.joined(separator: "\n") + "\u{0}" + text
    if let c = DMdLayouts.cache.object(forKey: key as NSString) { return c.v }
    let l = ReplyImages.layout(text, images: images); DMdLayouts.cache.setObject(Box(l), forKey: key as NSString); return l
}

/// What a tap on a link does (DataLinks.swift): web addresses, emails and phone numbers go to the system (Safari, Mail, Phone); a backplane:// link or a path is
/// asked of the hub and opens its screen here, or says why it cannot.
@MainActor func dMdOpen(_ url: URL, thread: String = "", project: String = "", basePath: String = "") -> OpenURLAction.Result {
    #if DEBUG
    DataClient.shared.lastLink = url.absoluteString
    #endif
    switch url.scheme?.lowercased() {
    case "http", "https", "mailto", "tel":
        #if DEBUG && targetEnvironment(simulator)
        if let gate = LinkGate.active { gate.record(url); return .handled }
        #endif
        return .systemAction
    case "backplane", AppIdentity.scheme.lowercased(), dPathScheme, "file", "sandbox": DataClient.shared.openLink(url, thread: thread, project: project, basePath: basePath); return .handled
    default: return .discarded
    }
}

private struct DMdBlocks: View {
    @Environment(\.dataSubThread) private var editorThread
    let blocks: [DMdBlock]
    var pics: DMdPicPlan? = nil
    var copy: [DCopyPiece]? = nil
    var textColor: Color = BackplaneDesign.text
    var toneKey = "text"
    var baseSize: CGFloat = 13
    var mono = false
    var allowRelativePaths = true
    var fillWidth = true
    @ScaledMetric(relativeTo: .footnote) private var body13: CGFloat = 13
    private var fontSize: CGFloat { body13 * baseSize / 13 }
    /// prose a size up in the system face
    private var up: CGFloat { mono ? 0 : 1 }
    private func head(_ n: Int) -> CGFloat { n <= 1 ? 18 : n == 2 ? 16 : n == 3 ? 14 : 13 }
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { i, b in
                if let pics, case .p(let s) = b, let paths = pics.slot(s) { DReplySlot(entry: pics.entry, paths: paths, open: pics.open) }
                else { block(b) }
                if let pics, let loose = pics.at[i] { DReplySlot(entry: pics.entry, paths: loose, open: pics.open) }
            }
            if let pics { DReplySlot(entry: pics.entry, paths: pics.rest, open: pics.open) }
        }.frame(maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
    }
    @ViewBuilder private func block(_ b: DMdBlock) -> some View {
        switch b {
        case .p(let s):
            let bodyText = dMdInline(s, size: fontSize + up, textColor: textColor, toneKey: toneKey, ui: !mono, allowRelativePaths: allowRelativePaths)
            Text(bodyText).foregroundStyle(textColor).lineSpacing(3).textSelection(.enabled).frame(maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
            if !editorThread.isEmpty && s.localizedCaseInsensitiveContains("file://") {
                let paths = bodyText.runs.compactMap { $0.link.flatMap(dPathFrom) }
                ForEach(Array(paths.enumerated()), id: \.offset) { _, path in
                    EditorMenu(client: DataClient.shared, thread: editorThread, path: path, link: true,
                               caption: String(path.split(separator: "/").last ?? ""))
                }
            }
        case .h(let n, let s): Text(dMdInline(s, size: head(n) * fontSize / 13 + up, bold: true, textColor: textColor, toneKey: toneKey, ui: !mono, allowRelativePaths: allowRelativePaths)).foregroundStyle(textColor).padding(.top, 4).textSelection(.enabled).frame(maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
        case .li(let depth, let marker, let task, let s):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                if task >= 0 {
                    ZStack { Rectangle().fill(task == 1 ? BackplaneDesign.accent : Color.clear); Rectangle().strokeBorder(task == 1 ? BackplaneDesign.accent : BackplaneDesign.dim, lineWidth: 1)
                        if task == 1 { Text("✓").font(.system(size: 9, weight: .bold)).foregroundStyle(BackplaneDesign.onAccent) } }
                        .frame(width: 13, height: 13).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
                } else { Text(marker).dmono(baseSize).foregroundStyle(BackplaneDesign.dim).frame(minWidth: 16, alignment: .leading) }
                Text(dMdInline(s, size: fontSize + up, textColor: textColor, toneKey: toneKey, ui: !mono, allowRelativePaths: allowRelativePaths)).foregroundStyle(task == 1 ? BackplaneDesign.dim : textColor).strikethrough(task == 1).lineSpacing(3).textSelection(.enabled)
            }.padding(.leading, CGFloat(depth) * 14).frame(maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
        case .code(let lang, let s): DMdCode(lang: lang, text: s, baseSize: baseSize, cmd: Copyable.blockCmd(s, lang: lang, hub: copy))
        case .quote(let inner): HStack(alignment: .top, spacing: 10) { Rectangle().fill(BackplaneDesign.dim).frame(width: 2); DMdBlocks(blocks: inner, copy: copy, textColor: textColor, toneKey: toneKey, baseSize: baseSize, mono: mono, allowRelativePaths: allowRelativePaths) }.fixedSize(horizontal: false, vertical: true)
        case .table(let head, let aligns, let rows): DMdTable(head: head, aligns: aligns, rows: rows, size: fontSize, ui: !mono, allowRelativePaths: allowRelativePaths)
        // a local path's image is the reply's own (drawn by the plan, through the hub); web addresses and hub /s/ & /blob/ routes load here
        case .image(let alt, let url): if pics != nil && !url.hasPrefix("http") && dInlineImageRoute(url) == nil { EmptyView() } else { DMdImage(alt: alt, url: url) }
        case .rule: DLine()
        }
    }
}

/// A fenced block: always copyable, whole (the copy button with its word), and Run in terminal when it holds a command.
private struct DMdCode: View {
    let lang: String, text: String, baseSize: CGFloat
    let cmd: Bool
    @State private var wrapped: Bool

    init(lang: String, text: String, baseSize: CGFloat, cmd: Bool) {
        self.lang = lang
        self.text = text
        self.baseSize = baseSize
        self.cmd = cmd
        // Preserve the reader's choice as more tokens arrive.
        _wrapped = State(initialValue: ConversationMarkdown.wrapInitially(text))
    }

    private var wrapButton: some View {
        Button { wrapped.toggle() } label: {
            Image(systemName: wrapped ? "arrow.left.and.right" : "return")
                .foregroundStyle(Kit.accent)
                .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(wrapped ? Tr.k("conversation.code.scroll") : Tr.k("conversation.code.wrap"))
        .accessibilityIdentifier("md.code.wrap")
    }

    private var source: some View {
        Text(verbatim: text).dmono(baseSize).lineSpacing(2)
            .fixedSize(horizontal: !wrapped, vertical: true)
            .textSelection(.enabled)
            .padding(.horizontal, 10).padding(.bottom, 10)
    }

    private var language: some View {
        Text(lang).dmono(12).foregroundStyle(Kit.secondary)
    }
    @ViewBuilder private var actions: some View {
        if cmd { DRunButton(cmd: text, word: true) }
        DCopyButton(text: text, word: true)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 4) { language; Spacer(minLength: 0); wrapButton; actions }
                VStack(alignment: .leading, spacing: 0) {
                    HStack { language; Spacer(minLength: 0); wrapButton }
                    actions
                }
            }
            .padding(.horizontal, 8)
            if wrapped {
                source
            } else {
                ScrollView(.horizontal) { source }
                    .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            }
        }
        .kitCard(padding: 0)
    }
}

private struct DMdTable: View {
    @Environment(\.horizontalSizeClass) private var widthClass
    let head: [String], aligns: [Int], rows: [[String]], size: CGFloat
    var ui = false
    var allowRelativePaths = true

    var body: some View {
        let cols = rows.reduce(head.count) { max($0, $1.count) }
        ScrollView(.horizontal) {
            // Group by row so wrapped cells share a baseline and VoiceOver reads across.
            Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
                row(head, columns: cols, header: true)
                    .background(Kit.card)
                ForEach(rows.indices, id: \.self) { i in
                    Divider().gridCellUnsizedAxes(.horizontal)
                    row(rows[i], columns: cols, header: false)
                }
            }
            .padding(.bottom, 4)
        }
        .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        .accessibilityIdentifier("md.table")
    }

    private func row(_ values: [String], columns: Int, header: Bool) -> some View {
        let compact = widthClass == .compact
        let limit = ConversationMarkdown.columnWidth(columns: columns, compact: compact, size: size)
        return GridRow(alignment: .firstTextBaseline) {
            ForEach(0..<columns, id: \.self) { c in
                let value = c < values.count ? values[c] : ""
                let a = c < aligns.count ? aligns[c] : 0
                let line: TextAlignment = a == 1 ? .center : a == 2 ? .trailing : .leading
                let alignment: Alignment = a == 1 ? .center : a == 2 ? .trailing : .leading
                Text(dMdInline(value, size: size, bold: header, ui: ui, allowRelativePaths: allowRelativePaths))
                    .foregroundStyle(BackplaneDesign.text)
                    .textSelection(.enabled)
                    .multilineTextAlignment(line)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: limit, alignment: alignment)
                    .padding(.horizontal, compact && columns >= 4 ? 6 : 9).padding(.vertical, 6)
                    .accessibilityAddTraits(header ? .isHeader : [])
            }
        }
    }
}

private struct DMdImage: View {
    let alt: String, url: String
    @State private var img: DDecodedImage?
    @State private var failed = false
    @State private var full = false
    @State private var nearby = false
    @State private var reservedHeight: CGFloat = 96
    var body: some View {
        VStack(spacing: 0) {
            if (nearby || full), let i = img ?? DMdPics.cache.object(forKey: url as NSString) {
                // tap for the full size; a long press saves it to Photos or shares it
                Button { full = true } label: {
                    DPictureView(image: i.image, animated: i.animated, contentMode: .fit)
                        .frame(maxWidth: i.image.size.width, maxHeight: 360).dbox(radius: 8)
                        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(alt.isEmpty ? Tr.k("native.image.plain") : streamed(alt))
                .accessibilityIdentifier("md.image")
                .dImageMenu(i.image)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    if height > 0 { reservedHeight = height }
                }
                .fullScreenCover(isPresented: $full) { DImageFull(image: i.image, animated: i.animated) { full = false } }
            }
            else if failed { Text(alt.isEmpty ? url : alt).dmono(12).foregroundStyle(BackplaneDesign.dim) }
            else { Rectangle().fill(BackplaneDesign.panel).frame(height: reservedHeight) }
        }.frame(maxWidth: .infinity, alignment: .leading)
        .background(DImageHeightProbe())
        // VStack mounts the entire history. Decode only within a viewport
        // of the screen and retain measured height after dropping the bitmap.
        .onGeometryChange(for: Bool.self) { geometry in
            guard let viewport = geometry.bounds(of: .scrollView) else { return true }
            return viewport.insetBy(dx: 0, dy: -viewport.height)
                .intersects(CGRect(origin: .zero, size: geometry.size))
        } action: { nearby = $0 }
        .task(id: nearby || full ? url : nil) {
            guard nearby || full else { img = nil; return }
            let loaded = await DMdPics.load(url)
            guard !Task.isCancelled else { return }
            img = loaded
            failed = loaded == nil
        }
    }
}

#if DEBUG
/// A check without a hub: BACKPLANE_MDPREVIEW=<file> draws it as a message; BACKPLANE_MDSTREAM=1 lets it arrive 7 characters every 60 ms.
struct DMdPreview: View {
    let full: String, stream: Bool
    @State private var n = 0
    init(full: String, stream: Bool) {
        self.full = full; self.stream = stream
        // the check's picture stands in for any image address
        if let f = ProcessInfo.processInfo.environment["BACKPLANE_MDPREVIEW"], let img = UIImage(contentsOfFile: (f as NSString).deletingLastPathComponent + "/pic.png") {
            let dec = DDecodedImage(image: img)
            for b in dMdBlocks(full) { if case .image(_, let u) = b { DMdPics.cache.setObject(dec, forKey: u as NSString) } }
        }
    }
    /// BACKPLANE_MDPREVIEW_PICS=<folder>: the reply's absolute image paths are its pictures, each read from that folder by its file name
    /// (DReplyStore), one not there showing as unavailable
    private var pics: [String] {
        guard ProcessInfo.processInfo.environment["BACKPLANE_MDPREVIEW_PICS"] != nil else { return [] }
        var out: [String] = []
        for w in full.split(whereSeparator: { " \n\t`()*".contains($0) }).map(String.init) where w.hasPrefix("/") && [".png", ".jpg", ".jpeg", ".gif"].contains(where: { w.lowercased().hasSuffix($0) }) && !out.contains(w) { out.append(w) }
        return out
    }
    var body: some View {
        ScrollView {
            // BACKPLANE_MDPREVIEW_ROWS=1: as a conversation's rows, the person's message (its first line) over the reply
            if ProcessInfo.processInfo.environment["BACKPLANE_MDPREVIEW_ROWS"] == "1" {
                VStack(alignment: .leading, spacing: 8) {
                    DataEntryRow(client: DataClient.shared, thread: "preview", entry: DEntry(id: "u1", kind: "user", text: full.components(separatedBy: "\n").first ?? "", at: 0))
                    DataEntryRow(client: DataClient.shared, thread: "preview", entry: DEntry(id: "a1", kind: "assistant", text: full.components(separatedBy: "\n").dropFirst().joined(separator: "\n"), at: 0))
                }.padding(14)
            } else {
                DataMarkdown(text: String(full.prefix(stream ? n : full.count)), entry: "preview", images: pics).padding(14)
            }
        }
            .background(BackplaneDesign.view)
            .task { while stream, n < full.count { try? await Task.sleep(nanoseconds: 60_000_000); n += 7 } }
    }
}
#endif
