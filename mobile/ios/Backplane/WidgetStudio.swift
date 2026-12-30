import SwiftUI
import WidgetKit

// The person's widgets, on every hub: seen at each size with their live data, made and changed by saying what is wanted, refreshed and removed.
struct WidgetStudio: View {
    struct Item: Identifiable, Hashable { var hub: SurfaceHub; var widget: HubWidget; var id: String { hub.key + "|" + widget.id } }
    @Bindable var client: DataClient
    @State private var center = SurfaceCenter.shared
    @State private var items: [Item] = []
    @State private var loaded = false
    @State private var asked = ""
    @State private var problem = ""
    @State private var sending = false
    @State private var editing: Item?
    @State private var removing: Item?
    @State private var note = ""
    @State private var size: WidgetSize = {
        #if DEBUG
        WidgetSize(rawValue: ProcessInfo.processInfo.environment["BACKPLANE_WIDGET_SIZE"] ?? "") ?? .medium
        #else
        .medium
        #endif
    }()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                maker
                DChoices(options: [(Tr.k("surface.size.small"), WidgetSize.small), (Tr.k("surface.size.medium"), .medium), (Tr.k("surface.size.large"), .large), (Tr.k("surface.size.lock"), .rectangular)], value: $size).accessibilityIdentifier("studio.size")
                if center.overview.offline { Label(Tr.k("surface.offline"), systemImage: "wifi.exclamationmark").dui(14).foregroundStyle(BackplaneDesign.warn) }
                DHeading(text: Tr.k("surface.studio.yours"))
                if items.isEmpty {
                    if !loaded { ProgressView().frame(maxWidth: .infinity, minHeight: 80) } else { Text(Tr.k("surface.studio.empty")).dui(14).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true) }
                }
                ForEach(items) { card($0) }
                Text(Tr.k("surface.studio.add")).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
            }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(BackplaneDesign.background).dataBar(Tr.k("surface.studio"))
        .refreshable { await load() }
        .task { while !Task.isCancelled { await load(); try? await Task.sleep(for: .seconds(8)) } }
        .sheet(item: $editing) { i in EditSheet(item: i) { text in await tell(i, WidgetAsk.edit(i.widget, text)) } }
        .confirmationDialog(Tr.surface_studio_remove_ask(title: streamed(removing?.widget.title ?? "")), isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Delete"), role: .destructive) { if let r = removing { Task { await remove(r) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
    }
    private var maker: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(Tr.k("surface.studio.make")).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text)
            TextField(Tr.k("surface.studio.hint"), text: $asked, axis: .vertical).dui(15).lineLimit(2...6).padding(10).dbox().accessibilityIdentifier("studio.prompt")
            Button { let request = WidgetRequest(words: asked), hub = client.usingKey; Task { await make(request, hub: hub) } } label: { HStack(spacing: 8) { if sending { ProgressView().controlSize(.small) } else { Image(systemName: "wand.and.stars") }; Text(Tr.k("surface.studio.make.go")) } }
                .buttonStyle(DButton(primary: true, lines: 2)).disabled(sending || asked.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty).accessibilityIdentifier("studio.make")
            if !note.isEmpty { Label(note, systemImage: "checkmark.circle.fill").dui(13).foregroundStyle(BackplaneDesign.ok) }
            if !problem.isEmpty { Label(problem, systemImage: "exclamationmark.triangle.fill").dui(13).foregroundStyle(BackplaneDesign.bad) }
        }.padding(14).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
    }
    private func card(_ i: Item) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(verbatim: i.widget.isPrivate ? Tr.k("surface.widget.hidden") : i.widget.title).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                if center.overview.several { Text(verbatim: streamed(center.overview.hubs.first { $0.key == i.hub.key }?.name ?? i.hub.name)).dui(12).foregroundStyle(BackplaneDesign.dim) }
                Spacer()
                if i.widget.updated > 0 { Text(Date(timeIntervalSince1970: Double(i.widget.updated)), style: .relative).dui(12).foregroundStyle(BackplaneDesign.faint).lineLimit(1) }
            }
            if i.widget.isPrivate { Label(Tr.k("surface.hidden.note"), systemImage: "eye.slash.fill").dui(13).foregroundStyle(BackplaneDesign.dim) } else {
                WidgetPreview(hub: i.hub.key, widget: i.widget, glance: center.overview.hubs.first { $0.key == i.hub.key }?.glance, size: size).frame(maxWidth: .infinity)
                FlowRow(spacing: 8) {
                    Button(Tr.t("Edit")) { editing = i }.buttonStyle(DButton())
                    if !i.widget.how.isEmpty { Button(Tr.t("Refresh")) { Task { await tell(i, WidgetAsk.refresh(i.widget)) } }.buttonStyle(DButton()) }
                    Button(Tr.t("Delete")) { removing = i }.buttonStyle(DButton(danger: true))
                }
            }
        }.accessibilityElement(children: .contain).accessibilityIdentifier("studio.widget." + i.widget.id)
    }

    private func load() async {
        let s = SurfaceVault.share
        center.refresh()
        var out: [Item] = []
        for h in s.hubs { out += await WidgetStore.list(h, hidden: s.hidden.contains(h.key)).map { Item(hub: h, widget: $0) } }
        items = out.sorted { ($0.widget.title, $0.id) < ($1.widget.title, $1.id) }; loaded = true
    }
    private func make(_ request: WidgetRequest, hub: String) async {
        guard !sending else { return }
        sending = true; problem = ""; note = ""
        defer { sending = false }
        if !center.loaded { await center.load() }
        guard let t = TalkTarget.bub.resolve(center.overview, preferred: hub) else { problem = Tr.k("surface.talk.nobody"); return }
        do { try await SurfaceHubs.send(t.hub, thread: t.thread, WidgetAsk.make(request.words)); note = Tr.k("surface.studio.asked"); asked = request.remaining(asked) } catch { problem = SurfaceError.text(error) }
    }
    /// Its maker changes it, or Bub when it has none.
    @discardableResult private func tell(_ i: Item, _ text: String) async -> String? {
        problem = ""; note = ""
        let to = i.widget.by.isEmpty ? center.overview.hubs.first { $0.key == i.hub.key }?.glance.bub?.thread ?? "" : i.widget.by
        guard !to.isEmpty else { problem = Tr.k("surface.talk.nobody"); return problem }
        do { try await SurfaceHubs.send(i.hub.key, thread: to, text); note = Tr.k("surface.studio.asked"); return nil } catch { problem = SurfaceError.text(error); return problem }
    }
    private func remove(_ i: Item) async {
        do { _ = try await HubWire.call(i.hub.socket, "widgets.delete", ["id": i.widget.id]); await load(); WidgetCenter.shared.reloadAllTimelines() } catch { problem = SurfaceError.text(error) }
    }
}
/// A widget at its true size, drawn by the code that draws it on the Home Screen.
struct WidgetPreview: View {
    let hub: String, widget: HubWidget
    var glance: Glance?
    let size: WidgetSize
    @Environment(\.colorScheme) private var scheme
    private var box: CGSize { switch size { case .small: CGSize(width: 158, height: 158); case .medium: CGSize(width: 338, height: 158); case .large: CGSize(width: 338, height: 354); case .rectangular: CGSize(width: 172, height: 76); case .circular: CGSize(width: 76, height: 76) } }
    var body: some View {
        BlueprintView(hub: hub, widget: widget, glance: glance, size: size)
            .environment(\.colorScheme, widget.blueprint["gradient"].list.count >= 2 ? .dark : scheme)
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            .padding(size == .rectangular || size == .circular ? 8 : 16).frame(width: box.width, height: box.height)
            .background { BlueprintBackground(widget: widget) }.clipShape(RoundedRectangle(cornerRadius: size == .rectangular ? 14 : 24)).overlay(RoundedRectangle(cornerRadius: size == .rectangular ? 14 : 24).strokeBorder(BackplaneDesign.line, lineWidth: 1))
            .allowsHitTesting(false)
    }
}
private struct EditSheet: View {
    let item: WidgetStudio.Item
    let send: @MainActor (String) async -> String?
    @State private var draft = WidgetEditDraft()
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text(Tr.k("surface.studio.change")).dui(15).foregroundStyle(BackplaneDesign.dim)
                TextField(Tr.k("surface.studio.change.hint"), text: $draft.text, axis: .vertical).disabled(draft.busy).dui(16).lineLimit(3...8).padding(10).dbox()
                if !draft.error.isEmpty { Text(draft.error).dui(13).foregroundStyle(BackplaneDesign.bad) }
                Spacer()
            }.padding(16).background(BackplaneDesign.panel).navigationTitle(streamed(item.widget.title)).navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Cancel")) { dismiss() } }
                    ToolbarItem(placement: .confirmationAction) {
                        Button(Tr.t("Send")) {
                            guard !draft.busy else { return }
                            draft.busy = true
                            let words = draft.text
                            Task {
                                let refusal = await send(words)
                                if draft.finish(refusal) { dismiss() }
                            }
                        }.disabled(draft.busy || draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
        }.dataSheet().presentationDetents([.medium, .large])
    }
}
