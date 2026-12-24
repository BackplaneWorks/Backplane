import SwiftUI

/// The composer over another app: what is shared, where it goes, and a line to the agent.
struct ShareView: View {
    @Bindable var m: ShareModel
    @FocusState private var typing: Bool
    private let accent = Color(uiColor: UIColor { $0.userInterfaceStyle == .dark ? UIColor(red: 0.373, green: 0.702, blue: 1, alpha: 1) : UIColor(red: 0.122, green: 0.435, blue: 0.82, alpha: 1) })

    var body: some View {
        NavigationStack {
            Group {
                switch m.phase {
                case .reading: ProgressView(Tr.k("surface.share.reading")).frame(maxWidth: .infinity, maxHeight: .infinity)
                case .unpaired: trouble("link", Tr.k("surface.car.unpaired"), Tr.k("surface.share.unpaired"))
                case .offline: trouble("wifi.exclamationmark", Tr.k("surface.car.offline"), Tr.k("surface.offline"), retry: true)
                case .nothing: trouble("questionmark.folder", Tr.k("surface.share.nothing"), (m.lost > 0 ? Tr.surface_share_lost(n: m.lost) + " " : "") + Tr.k("surface.share.nothing.note"))
                case .sent: sent
                default: form
                }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle(Tr.k("surface.share.title")).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if m.phase != .sent { ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Cancel")) { m.close(false) }.accessibilityIdentifier("share.cancel") } }
            }
        }.tint(accent)
    }

    private var form: some View { ScrollViewReader { list in fields(list) } }
    private func fields(_ list: ScrollViewProxy) -> some View {
        Form {
            Section {
                ForEach(m.items) { ShareRow(item: $0) }
                if m.lost > 0 { Label { Text(Tr.surface_share_lost(n: m.lost)) } icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange) }.accessibilityIdentifier("share.lost") }
            } footer: {
                if let b = m.tooBig { Label(b.name + ": " + Tr.upload_cap(mb: String(m.maxMb)), systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).accessibilityIdentifier("share.toobig") }
                else if m.maxMb > 0, m.items.contains(where: { $0.file != nil }) { Text(Tr.surface_share_limit(mb: m.maxMb)) }
            }
            Section {
                NavigationLink { ShareTargets(m: m) } label: {
                    HStack(spacing: 12) {
                        if let t = m.target { TargetIcon(kind: t.kind); TargetText(t: t) }
                    }
                }.disabled(m.busy).accessibilityIdentifier("share.target")
                if m.target?.kind == .project, !m.models.isEmpty {
                    Picker(Tr.k("surface.share.model"), selection: Binding(get: { m.model["model"].map { (m.model["provider"] ?? "") + "|" + $0 } ?? "" }, set: { v in
                        let p = v.split(separator: "|", maxSplits: 1).map(String.init); m.model = p.count == 2 ? ["provider": p[0], "model": p[1]] : [:]
                    })) {
                        Text(Tr.k("surface.share.model.own")).tag("")
                        ForEach(m.models, id: \.value) { x in Text(verbatim: x.label).tag(x.provider + "|" + x.value) }
                    }.accessibilityIdentifier("share.model")
                }
            } header: { Text(Tr.k("surface.share.to")) } footer: {
                if !m.away.isEmpty { Label(Tr.surface_share_away(names: m.away.joined(separator: ", ")), systemImage: "wifi.exclamationmark") }
            }
            Section(Tr.k("surface.share.words")) {
                TextField(Tr.k("surface.share.words.hint"), text: $m.words, axis: .vertical).lineLimit(3...8).focused($typing).disabled(m.busy).accessibilityIdentifier("share.words")
            }
            if case .failed(let why) = m.phase {
                Section {
                    Label { VStack(alignment: .leading, spacing: 4) { Text(Tr.k("surface.not.sent")).font(.headline); Text(why); Text(Tr.k(m.second ? "surface.share.second" : "surface.share.kept")).foregroundStyle(.secondary) } } icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red) }
                        .accessibilityElement(children: .combine).accessibilityIdentifier("share.failed")
                }.id("failed")
            }
        }
        .safeAreaInset(edge: .bottom) { bar }
        .onChange(of: failed) { _, now in if now { withAnimation { list.scrollTo("failed", anchor: .bottom) } } }
    }
    private var bar: some View {
        VStack(spacing: 10) {
            if case .sending(let p) = m.phase {
                ProgressView(value: p) { HStack { Text(Tr.k("surface.sending")); Spacer(); Text(p, format: .percent.precision(.fractionLength(0))).monospacedDigit() }.font(.subheadline) }.accessibilityIdentifier("share.progress")
            } else {
                Button { typing = false; Task { await m.send() } } label: { Text(failed ? Tr.k("surface.car.retry") : Tr.t("Send")).font(.headline).frame(maxWidth: .infinity, minHeight: 34) }
                    .buttonStyle(.borderedProminent).disabled(!m.canSend).accessibilityIdentifier("share.send")
            }
        }.padding(.horizontal, 20).padding(.vertical, 12).background(.bar)
    }
    private var failed: Bool { if case .failed = m.phase { true } else { false } }
    private var sent: some View {
        VStack(spacing: 14) {
            Image(systemName: "checkmark.circle.fill").font(.system(size: 60)).foregroundStyle(.green).symbolEffect(.bounce, value: m.phase)
            Text(Tr.k("surface.sent")).font(.title2.bold())
            if let t = m.target { Text(verbatim: t.title + " · " + t.hubName).foregroundStyle(.secondary).multilineTextAlignment(.center) }
            Button(Tr.t("Done")) { m.close(true) }.buttonStyle(.bordered).controlSize(.large).padding(.top, 8).accessibilityIdentifier("share.done")
        }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity).accessibilityElement(children: .contain).accessibilityIdentifier("share.sent")
    }
    private func trouble(_ symbol: String, _ title: String, _ text: String, retry: Bool = false) -> some View {
        ContentUnavailableView { Label(title, systemImage: symbol) } description: { Text(text) } actions: { if retry { Button(Tr.k("surface.car.retry")) { Task { await m.look() } }.buttonStyle(.borderedProminent) } }
    }
}

private struct ShareRow: View {
    let item: ShareItem
    @State private var picture: UIImage?
    @Environment(\.displayScale) private var scale
    var body: some View {
        HStack(spacing: 12) {
            Group {
                if let picture { Image(uiImage: picture).resizable().scaledToFit() } else {
                    Image(systemName: item.kind == .link ? "link" : item.kind == .text ? "text.alignleft" : item.kind == .image ? "photo" : "doc.fill").font(.title3).foregroundStyle(.tint)
                }
            }.frame(width: 52, height: 52).background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 8)).clipShape(RoundedRectangle(cornerRadius: 8)).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: item.kind == .text ? item.text : item.name).lineLimit(item.kind == .text ? 4 : 2)
                if item.kind == .link { Text(verbatim: item.text).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
                else if item.file != nil { Text(item.bytes, format: .byteCount(style: .file)).font(.footnote).foregroundStyle(.secondary) }
            }
        }.accessibilityElement(children: .combine).accessibilityIdentifier("share.item")
            .task { if let f = item.file { picture = await ShareInbox.picture(f, side: 52, scale: scale) } }
    }
}
private struct TargetIcon: View {
    let kind: ShareTarget.Kind
    var body: some View { Image(systemName: kind == .bub ? "sparkles" : kind == .thread ? "bubble.left.fill" : "folder.fill").foregroundStyle(.tint).frame(width: 26).accessibilityHidden(true) }
}
/// The name, and always the computer it is on: two hubs may have a project of the same name.
private struct TargetText: View {
    let t: ShareTarget
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: t.title).lineLimit(2).foregroundStyle(Color(uiColor: .label)).multilineTextAlignment(.leading)
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Image(systemName: "desktopcomputer").imageScale(.small).accessibilityHidden(true)
                Text(verbatim: [t.hubName, t.detail, t.kind == .project ? Tr.k("surface.share.new") : ""].filter { !$0.isEmpty }.joined(separator: " · "))
            }.font(.footnote).foregroundStyle(Color(uiColor: .secondaryLabel))
        }
    }
}
private struct ShareTargets: View {
    @Bindable var m: ShareModel
    @Environment(\.dismiss) private var dismiss
    @State private var find = ""
    var body: some View {
        List {
            if m.hidden { Label(Tr.k("surface.share.hidden"), systemImage: "eye.slash.fill").font(.footnote).foregroundStyle(.secondary) }
            ForEach(m.groups) { g in
                let rows = g.rows.filter { find.isEmpty || ($0.title + " " + $0.detail + " " + $0.hubName).localizedCaseInsensitiveContains(find) }
                if !rows.isEmpty {
                    Section(g.title) {
                        ForEach(rows) { t in
                            Button { m.target = t; dismiss() } label: {
                                HStack(spacing: 12) { TargetIcon(kind: t.kind); TargetText(t: t); Spacer(); if t.id == m.target?.id { Image(systemName: "checkmark").foregroundStyle(.tint) } }.contentShape(Rectangle())
                            }.buttonStyle(.plain).accessibilityAddTraits(t.id == m.target?.id ? .isSelected : []).accessibilityIdentifier("share.to." + t.kind.rawValue)
                        }
                    }
                }
            }
        }.searchable(text: $find, placement: .navigationBarDrawer(displayMode: .always)).navigationTitle(Tr.k("surface.share.to")).navigationBarTitleDisplayMode(.inline)
    }
}
