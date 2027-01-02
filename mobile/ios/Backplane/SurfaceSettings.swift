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
        SettingsPage {
                DSettingsCard(Tr.k("surface.set.voice")) {
                    DSettingsRow(title: Tr.k("surface.set.talk"), subtitle: Tr.k("surface.set.talk.note")) {
                        Picker(Tr.k("surface.set.talk"), selection: Binding(get: { choices.contains { $0.value == center.talkTo.raw } ? center.talkTo.raw : "bub" }, set: { center.talkTo = TalkTarget($0) })) {
                            ForEach(choices, id: \.value) { c in Text(verbatim: streamed(c.label)).tag(c.value) }
                        }.labelsHidden().tint(Kit.accent).accessibilityIdentifier("surface.set.talk")
                    }
                    SettingsLine()
                    SettingsToggle(title: Tr.k("surface.set.readback"), subtitle: Tr.k("surface.set.readback.note"), id: "surface.set.readback", on: Binding(get: { center.readback }, set: { center.readback = $0 }))
                }
                DSettingsCard(Tr.k("surface.set.button")) {
                    VStack(alignment: .leading, spacing: 14) {
                        step(1, Tr.k("surface.set.step1")); step(2, Tr.k("surface.set.step2")); step(3, Tr.k("surface.set.step3"))
                        Text(Tr.k("surface.set.button.note")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        Button { center.talk() } label: { Label(Tr.k("surface.set.try"), systemImage: "mic.fill") }.buttonStyle(.kitTinted).accessibilityIdentifier("surface.set.try")
                    }.padding(SettingsMetric.side)
                }
                DSettingsCard(Tr.k("surface.set.focus")) {
                    VStack(alignment: .leading, spacing: 14) {
                        if center.focus.on { Label(on, systemImage: "moon.fill").font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.set.focus.on") }
                        Text(Tr.k("surface.set.focus.note")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        step(1, Tr.k("surface.set.focus.step1")); step(2, Tr.k("surface.set.focus.step2"))
                    }.padding(SettingsMetric.side)
                }
                if ShareSheet.here {
                    DSettingsCard(Tr.k("surface.set.share")) {
                        VStack(alignment: .leading, spacing: 14) {
                            Text(Tr.k("surface.set.share.note")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                            step(1, Tr.k("surface.set.share.step1")); step(2, Tr.k("surface.set.share.step2"))
                        }.padding(SettingsMetric.side)
                    }.accessibilityIdentifier("surface.set.share")
                }
                DSettingsCard(Tr.k("surface.set.island")) {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(Tr.k("surface.set.island.note")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 8) {
                            Button(Tr.k("surface.set.preview")) { Task { note = await IslandPreview.start() ?? Tr.k("surface.set.preview.on"); shown = true } }.buttonStyle(.kitFilled).accessibilityIdentifier("surface.set.preview")
                            if shown { Button(Tr.t("Stop")) { Task { await IslandPreview.end(); shown = false; note = "" } }.buttonStyle(.kitTinted) }
                        }
                        if !note.isEmpty { Text(note).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.set.preview.note") }
                    }.padding(SettingsMetric.side)
                }
                DSettingsCard(Tr.k("surface.set.car")) {
                    VStack(alignment: .leading, spacing: 8) {
                        Label(CarPlayScene.entitled ? Tr.k("surface.set.car.on") : Tr.k("surface.set.car.off"), systemImage: CarPlayScene.entitled ? "car.fill" : "car").font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.ink)
                        Text(Tr.k("surface.set.car.note")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                    }.fixedSize(horizontal: false, vertical: true).padding(SettingsMetric.side)
                }
        }.settingsBar(Tr.k("surface.set.title")).task { await center.load() }
    }
    /// What the Focus that is on now changes.
    private var on: String {
        let f = center.focus
        return Tr.k("surface.focus.now") + " " + [f.hide ? Tr.k("surface.focus.hides") : "", f.urgent ? Tr.k("surface.focus.urgent") : "", f.projects.isEmpty ? "" : Tr.surface_focus_projects(n: f.projects.count), f.voice ? Tr.k("surface.focus.voice") : ""].filter { !$0.isEmpty }.joined(separator: ", ")
    }
    private func step(_ n: Int, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(n, format: .number).font(Kit.TypeRole.meta.weight(.bold)).foregroundStyle(Kit.onAccent).frame(minWidth: 24, minHeight: 24).background(Kit.accentFill, in: Circle())
            Text(text).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
        }.accessibilityElement(children: .combine)
    }
}

/// Share to Backplane is in this build only when it could be signed (build.sh): nothing speaks of it otherwise.
enum ShareSheet {
    static let here = Bundle.main.builtInPlugInsURL.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent("BackplaneShare.appex").path) } ?? false
}
