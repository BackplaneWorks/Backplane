import SwiftUI

// Render a bounded set of native surfaces. Raw Markdown, QR canvases,
// keyboard suggestions and embedded views cannot bypass the text masker.
struct StreamerWorkspace: View {
    @Bindable var client: DataClient
    @State private var thread: String?
    @State private var settings: Bool
    @State private var mask: StreamerMask?
    @State private var draft = ""
    @Environment(\.dynamicTypeSize) private var typeSize

    init(client: DataClient) {
        self.client = client
        _thread = State(initialValue: client.streamerThread)
        _settings = State(initialValue: client.streamerSettings)
    }

    private struct Inventory: Decodable {
        struct Project: Decodable { let title, folder: String }
        let names, users, emails, labels, homes, groups: [String]
        let projects: [Project]
    }

    private func loadNames() async {
        guard client.conn == .online else { return }
        guard let ids: Inventory = try? await client.call("privacy.ids"), !Task.isCancelled else { return }
        var words = ids.names.map { ($0, "machine") }
        words += ids.users.map { ($0, "user") }
        words += ids.emails.map { ($0, "•••@•••") }
        words += ids.homes.map { ($0, "~") }
        for (i, name) in ids.labels.enumerated() { words.append((name, Tr.gpui_streamer_account(n: String(i + 1)))) }
        for (i, name) in ids.groups.enumerated() { words.append((name, Tr.gpui_streamer_group(n: String(i + 1)))) }
        for (i, p) in ids.projects.enumerated() {
            let label = Tr.gpui_streamer_project(n: String(i + 1))
            words += [(p.title, label), (p.folder, label)]
        }
        mask = StreamerMask(words)
    }

    private var badge: some View {
        Button { client.setStreamer(false) } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 5) {
                    Image(systemName: "dot.radiowaves.left.and.right")
                    Text(Tr.k("gpui.streamer.mode"))
                }.fixedSize()
                Image(systemName: "dot.radiowaves.left.and.right")
            }
            .font(.caption.weight(.semibold)).foregroundStyle(BackplaneDesign.warn)
            .padding(.horizontal, 9).padding(.vertical, 5)
            .background(BackplaneDesign.warn.opacity(0.10), in: Capsule())
            .overlay { Capsule().stroke(BackplaneDesign.warn, lineWidth: 1) }
            .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }.accessibilityLabel(Tr.k("gpui.streamer.off")).accessibilityIdentifier("streamer.off")
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                if settings || thread != nil {
                    Button {
                        if settings { settings = false }
                        else { thread = nil; draft = "" }
                    } label: { Image(systemName: "chevron.left").frame(width: 44, height: 44) }
                        .accessibilityLabel(Tr.t("Back"))
                }
                Text(settings ? Tr.t("General") : thread == nil ? Tr.t("Backplane") : Tr.k("gpui.thread"))
                    .font(.headline).lineLimit(1).minimumScaleFactor(0.75)
                Spacer(minLength: 0)
                badge.frame(maxWidth: typeSize.isAccessibilitySize ? 46 : 162).layoutPriority(1)
                if !settings {
                    Button { settings = true } label: { Image(systemName: "gearshape").frame(width: 44, height: 44) }
                        .accessibilityLabel(Tr.t("Settings"))
                }
            }.padding(.horizontal, 10)
            Divider()
            if settings {
                DataSettingsPageView(client: client, section: .general)
            } else if let thread {
                conversation(thread)
            } else {
                List(client.threads.filter { !$0.archived }) { row in
                    Button { thread = row.id } label: {
                        HStack {
                            Circle().fill(row.state == "working" ? Color.green : Color.secondary).frame(width: 7, height: 7)
                            VStack(alignment: .leading, spacing: 5) {
                                Text(verbatim: mask?.shown(row.title) ?? "•••").font(.headline).lineLimit(2)
                                if let i = client.projects.firstIndex(where: { $0.id == row.project }) {
                                    Text(Tr.gpui_streamer_project(n: String(i + 1))).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            Image(systemName: "chevron.right").foregroundStyle(.secondary)
                        }
                    }.buttonStyle(.plain)
                }.listStyle(.plain)
            }
        }
        .task(id: client.conn) { await loadNames() }
        .onChange(of: thread, initial: true) { old, new in
            if let old { client.closeThread(old) }
            if let new { client.openThread(new) }
        }
        .onDisappear { if let thread { client.closeThread(thread) } }
    }

    private func conversation(_ id: String) -> some View {
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ForEach(client.entries[id] ?? []) { entry in
                        let mine = entry.kind == "user"
                        Text(verbatim: entry.live || entry.text.isEmpty || !["user", "assistant"].contains(entry.kind) ? "•••" : mask?.shown(entry.text) ?? "•••")
                            .padding(12).background(mine ? BackplaneDesign.accent.opacity(0.14) : Color.secondary.opacity(0.09), in: RoundedRectangle(cornerRadius: 14))
                            .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
                    }
                }.padding()
            }.defaultScrollAnchor(.bottom)
            HStack {
                SecureField(Tr.k("gpui.thread"), text: $draft).textFieldStyle(.roundedBorder)
                Button {
                    client.send(id, draft)
                    draft = ""
                } label: { Image(systemName: "arrow.up.circle.fill").font(.title).frame(width: 44, height: 44) }
                    .disabled(draft.isEmpty).accessibilityLabel(Tr.k("composer.send"))
            }.padding(.horizontal)
        }
    }
}
