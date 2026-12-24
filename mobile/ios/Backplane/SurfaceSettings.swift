import SwiftUI

// Settings, Action Button & CarPlay: where a press goes, whether answers are read aloud, how to set the button, and a Live Activity to look at.
struct SurfaceSettingsPage: View {
    @Bindable var client: DataClient
    @State private var center = SurfaceCenter.shared
    @State private var note = ""
    @State private var shown = false

    private var choices: [(label: String, value: String)] {
        let own = center.overview.projects.prefix(12).map { (label: $0.project.title, value: "project:" + $0.project.id) }
        return [(Tr.k("surface.set.bub"), "bub"), (Tr.k("surface.set.last"), "last")] + own
    }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                DSettingsCard(Tr.k("surface.set.voice")) {
                    DSettingsRow(title: Tr.k("surface.set.talk"), subtitle: Tr.k("surface.set.talk.note")) {
                        Picker(Tr.k("surface.set.talk"), selection: Binding(get: { choices.contains { $0.value == center.talkTo.raw } ? center.talkTo.raw : "bub" }, set: { center.talkTo = TalkTarget($0) })) {
                            ForEach(choices, id: \.value) { c in Text(verbatim: streamed(c.label)).tag(c.value) }
                        }.labelsHidden().tint(BackplaneDesign.accentText).accessibilityIdentifier("surface.set.talk")
                    }
                    DLine()
                    DSettingsRow(title: Tr.k("surface.set.readback"), subtitle: Tr.k("surface.set.readback.note")) {
                        Toggle("", isOn: Binding(get: { center.readback }, set: { center.readback = $0 })).labelsHidden().tint(BackplaneDesign.accent).accessibilityIdentifier("surface.set.readback").accessibilityLabel(Tr.k("surface.set.readback"))
                    }
                }
                DSettingsCard(Tr.k("surface.set.button")) {
                    VStack(alignment: .leading, spacing: 14) {
                        step(1, Tr.k("surface.set.step1")); step(2, Tr.k("surface.set.step2")); step(3, Tr.k("surface.set.step3"))
                        Text(Tr.k("surface.set.button.note")).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                        Button { center.talk() } label: { Label(Tr.k("surface.set.try"), systemImage: "mic.fill") }.buttonStyle(DButton(lines: 2)).accessibilityIdentifier("surface.set.try")
                    }.padding(14)
                }
                DSettingsCard(Tr.k("surface.set.focus")) {
                    VStack(alignment: .leading, spacing: 14) {
                        if center.focus.on { Label(on, systemImage: "moon.fill").dui(14, weight: .medium).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.set.focus.on") }
                        Text(Tr.k("surface.set.focus.note")).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                        step(1, Tr.k("surface.set.focus.step1")); step(2, Tr.k("surface.set.focus.step2"))
                    }.padding(14)
                }
                if ShareSheet.here {
                    DSettingsCard(Tr.k("surface.set.share")) {
                        VStack(alignment: .leading, spacing: 14) {
                            Text(Tr.k("surface.set.share.note")).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                            step(1, Tr.k("surface.set.share.step1")); step(2, Tr.k("surface.set.share.step2"))
                        }.padding(14)
                    }.accessibilityIdentifier("surface.set.share")
                }
                DSettingsCard(Tr.k("surface.set.island")) {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(Tr.k("surface.set.island.note")).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 8) {
                            Button(Tr.k("surface.set.preview")) { Task { note = await IslandPreview.start() ?? Tr.k("surface.set.preview.on"); shown = true } }.buttonStyle(DButton(primary: true, lines: 2)).accessibilityIdentifier("surface.set.preview")
                            if shown { Button(Tr.t("Stop")) { Task { await IslandPreview.end(); shown = false; note = "" } }.buttonStyle(DButton()) }
                        }
                        if !note.isEmpty { Text(note).dui(13).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.set.preview.note") }
                    }.padding(14)
                }
                DSettingsCard(Tr.k("surface.set.car")) {
                    VStack(alignment: .leading, spacing: 8) {
                        Label(CarPlayScene.entitled ? Tr.k("surface.set.car.on") : Tr.k("surface.set.car.off"), systemImage: CarPlayScene.entitled ? "car.fill" : "car").dui(14, weight: .medium).foregroundStyle(BackplaneDesign.text)
                        Text(Tr.k("surface.set.car.note")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    }.fixedSize(horizontal: false, vertical: true).padding(14)
                }
            }.padding(.horizontal, 16).padding(.top, 12).padding(.bottom, 32).frame(maxWidth: .infinity, alignment: .leading)
        }.background(BackplaneDesign.background).dataBar(Tr.k("surface.set.title")).task { await center.load() }
    }
    /// What the Focus that is on now changes.
    private var on: String {
        let f = center.focus
        return Tr.k("surface.focus.now") + " " + [f.hide ? Tr.k("surface.focus.hides") : "", f.urgent ? Tr.k("surface.focus.urgent") : "", f.projects.isEmpty ? "" : Tr.surface_focus_projects(n: f.projects.count), f.voice ? Tr.k("surface.focus.voice") : ""].filter { !$0.isEmpty }.joined(separator: ", ")
    }
    private func step(_ n: Int, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(n, format: .number).dui(13, weight: .bold).foregroundStyle(BackplaneDesign.onAccent).frame(minWidth: 24, minHeight: 24).background(BackplaneDesign.accent, in: Circle())
            Text(text).dui(15).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true)
        }.accessibilityElement(children: .combine)
    }
}

/// Share to Backplane is in this build only when it could be signed (build.sh): nothing speaks of it otherwise.
enum ShareSheet {
    static let here = Bundle.main.builtInPlugInsURL.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent("BackplaneShare.appex").path) } ?? false
}

/// The two rows Settings opens these pages from.
struct SurfaceSettingsRows: View {
    var body: some View {
        VStack(spacing: 0) {
            row("surfaces", Tr.k("surface.set.title"), Tr.k("surface.set.subtitle"), "button.horizontal.top.press.fill")
            DLine().padding(.leading, 56)
            row("widgets", Tr.k("surface.studio"), Tr.k("surface.studio.subtitle"), "square.grid.2x2.fill")
        }.background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
    }
    private func row(_ page: String, _ title: String, _ sub: String, _ icon: String) -> some View {
        NavigationLink(value: DPage(name: page)) {
            HStack(spacing: 12) {
                Image(systemName: icon).font(.system(size: 15, weight: .medium)).foregroundStyle(BackplaneDesign.accent).frame(width: 30, height: 30).background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
                VStack(alignment: .leading, spacing: 3) { Text(title).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text); Text(sub).dui(12).foregroundStyle(BackplaneDesign.faint) }.multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.faint)
            }.padding(.horizontal, 14).padding(.vertical, 11).frame(minHeight: 54).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("settings." + page)
    }
}
