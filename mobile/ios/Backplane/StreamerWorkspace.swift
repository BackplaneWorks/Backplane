import SwiftUI

// Inventory is scoped to the paired hub. A cached inventory is available before
// the first redraw. Never carry the previous hub's identifiers across a switch.
@MainActor
extension DataClient {
    private struct Inventory: Codable {
        struct Project: Codable { let title, folder: String }
        let names, users, emails, labels, homes, groups: [String]
        let projects: [Project]
    }


    func loadStreamerNames() async {
        let key = usingKey
        guard streamer, conn == .online, !key.isEmpty,
              let ids: Inventory = try? await call("privacy.ids"),
              !Task.isCancelled, usingKey == key else { return }
        UserDefaults.standard.set(try? JSONEncoder().encode(ids), forKey: "streamer.ids." + key)
        streamerMasks[key] = makeMask(ids)
    }

    func restoreStreamerNames() {
        guard streamer, streamerMasks[usingKey] == nil,
              let data = UserDefaults.standard.data(forKey: "streamer.ids." + usingKey),
              let ids = try? JSONDecoder().decode(Inventory.self, from: data) else { return }
        streamerMasks[usingKey] = makeMask(ids)
    }

    private func makeMask(_ ids: Inventory) -> StreamerMask {
        var slots = [String: String]()
        var words = ids.names.filter { $0.count >= 3 && !StreamerCommon.hosts.contains($0.lowercased()) }
            .map { ($0, $0.contains(" ") ? "•••" : "machine") }
        for email in ids.emails + ids.labels where email.contains("@") {
            if let user = email.split(separator: "@").first.map(String.init), user.count >= 4,
               !StreamerCommon.locals.contains(user.lowercased()) { words.append((user, "user")) }
        }
        words += ids.users.filter { $0.count >= 4 }.map { ($0, "user") }
        words += ids.emails.map { ($0, "•••@•••") }
        words += ids.homes.map { ($0, "~") }
        for (i, name) in ids.labels.enumerated() { words.append((name, Tr.gpui_streamer_account(n: String(i + 1)))) }
        func alias(_ name: String, _ label: String, group: Bool = false) {
            let key = name.lowercased()
            guard !key.isEmpty else { return }
            slots[key] = label
            if key.count >= 3 && !StreamerCommon.projects.contains(key) && !(group && StreamerCommon.groups.contains(key)) {
                words.append((name, label))
            }
        }
        for (i, name) in ids.groups.enumerated() { alias(name, Tr.gpui_streamer_group(n: String(i + 1)), group: true) }
        for (i, p) in ids.projects.enumerated() {
            let label = Tr.gpui_streamer_project(n: String(i + 1))
            alias(p.title, label)
            alias(p.folder, label)
        }
        return StreamerMask(words, slots: slots, accounts: Set(ids.labels))
    }
}

@MainActor func streamed(_ text: String) -> String {
    let c = DataClient.shared
    guard c.streamer, !text.isEmpty else { return text }
    guard let mask = c.streamerMasks[c.usingKey] else { return "•••" }
    var result = mask.shown(text)
    for asks in c.secretAsks.values {
        for ask in asks where !ask.name.isEmpty {
            result = result.replacingOccurrences(of: ask.name, with: "•••", options: .caseInsensitive)
        }
    }
    return result
}

@MainActor func streamed(_ text: AttributedString) -> AttributedString {
    guard DataClient.shared.streamer else { return text }
    let raw = String(text.characters)
    let shown = streamed(raw)
    return shown == raw ? text : AttributedString(shown)
}

struct StreamerBadge: View {
    var compact = false
    @Environment(\.dynamicTypeSize) private var typeSize
    private var focus: Bool { DataClient.shared.focusHides && !DataClient.shared.streamerOwn }
    var body: some View {
        Button { DataClient.shared.setStreamer(false) } label: { // while a Focus hides names, only the Focus can stop it
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 5) {
                    Image(systemName: focus ? "moon.fill" : "dot.radiowaves.left.and.right")
                    Text(Tr.k(focus ? "surface.focus.hides" : "gpui.streamer.mode"))
                }.fixedSize()
                Image(systemName: focus ? "moon.fill" : "dot.radiowaves.left.and.right")
            }
            .frame(maxWidth: compact || typeSize.isAccessibilitySize ? 20 : 142)
            .font(.caption.weight(.semibold)).foregroundStyle(BackplaneDesign.warn)
            .padding(.horizontal, 9).padding(.vertical, 5)
            .background(BackplaneDesign.warn.opacity(0.10), in: Capsule())
            .overlay { Capsule().stroke(BackplaneDesign.warn, lineWidth: 1) }
            .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }.disabled(focus).accessibilityLabel(Tr.k(focus ? "surface.focus.hides" : "gpui.streamer.off")).accessibilityIdentifier("streamer.off")
    }

}

// Route String-valued SwiftUI labels through one presentation boundary. The
// native LocalizedStringKey, date, image and attributed overloads stay intact.
// Explicit verbatim and attributed sites call streamed at the point of use.
extension Text {
    @MainActor init(_ display: String) {
        self.init(verbatim: streamed(display))
    }
}

struct StreamerCover<Content: View>: View {
    var code = false
    @ViewBuilder let content: () -> Content
    @State private var revealed = false

    var body: some View {
        if !DataClient.shared.streamer { content() }
        else {
            VStack(alignment: code ? .leading : .center, spacing: 4) {
                if revealed { content() }
                else if code { Text(verbatim: Tr.k("gpui.streamer.qr")).font(.footnote) }
                else { Image(systemName: "lock.fill").foregroundStyle(BackplaneDesign.warn) }
                Button(Tr.k(revealed ? "gpui.streamer.conceal" : "gpui.streamer.reveal")) { revealed.toggle() }
                    .font(.subheadline.weight(.medium)).frame(minHeight: 44)
            }
            .onDisappear { revealed = false }
        }
    }
}
