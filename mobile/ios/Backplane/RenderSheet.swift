import SwiftUI
import UniformTypeIdentifiers

struct RenderHeader: View {
    let client: DataClient
    let thread, pcb: String
    let supported: Bool
    /// A tool of the editor bar, not a row of its own; absent where it cannot render
    var inBar = false
    @State private var open = false
    var body: some View { if inBar { tool } else { row } }
    @ViewBuilder private var tool: some View {
        if supported && !pcb.isEmpty {
            Button { open = true } label: { DuoEditorTab(tab: "Render", label: Tr.k("sexcrandr.phone.title"), active: false) }
                .buttonStyle(.plain).accessibilityIdentifier("viewer.sexcrandr")
                .sheet(isPresented: $open) { RenderSheet(client: client, thread: thread, pcb: pcb) }
        }
    }
    private var row: some View {
        HStack {
            if !supported || pcb.isEmpty {
                Text(Tr.k(pcb.isEmpty ? "android.viewer.noboard" : "sexcrandr.phone.unavailable"))
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Button { open = true } label: {
                Label(Tr.k("sexcrandr.phone.title"), systemImage: "camera.aperture")
            }
            .buttonStyle(DButton(compact: true))
            .disabled(!supported || pcb.isEmpty)
            .accessibilityIdentifier("viewer.sexcrandr")
        }
        .padding(.horizontal, 12).padding(.vertical, 4)
        .sheet(isPresented: $open) { RenderSheet(client: client, thread: thread, pcb: pcb) }
    }
}

private struct RenderPNG: FileDocument {
    static var readableContentTypes: [UTType] { [.png] }
    let data: Data
    init(_ data: Data) { self.data = data }
    init(configuration: ReadConfiguration) throws { data = configuration.file.regularFileContents ?? Data() }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: data) }
}

private struct CopyRender: View {
    let png: Data
    @State private var status = ""

    var body: some View {
        Button {
            let board = UIPasteboard.general
            let previous = board.changeCount
            board.setData(png, forPasteboardType: UTType.png.identifier)
            status = board.changeCount != previous ? Tr.k("ios.copied") : Tr.k("gpui.f.note.notcopied")
        } label: {
            Label(status.isEmpty ? Tr.k("common.copy") : status, systemImage: "doc.on.doc")
        }
        .accessibilityIdentifier("sexcrandr.copy")
        .disabled(!status.isEmpty)
        .task(id: status) {
            guard !status.isEmpty else { return }
            try? await Task.sleep(for: .milliseconds(1500))
            if !Task.isCancelled { status = "" }
        }
    }
}

private struct RenderSheet: View {
    let client: DataClient
    let thread, pcb: String
    @Environment(\.dismiss) private var dismiss
    @State private var options: RenderState?
    @State private var state = RenderState(phase: "prepare")
    @State private var mode = "pathtrace"
    @State private var shot = "hero"
    @State private var hdri = ""
    @State private var high = true
    @State private var result: (Data, DDecodedImage)?
    @State private var saving = false
    @State private var saveFailed = false
    @State private var request = 0
    @State private var revision: String?
    @State private var changedRevision: String?
    @State private var standins: RenderStandins?

    private var name: String { URL(fileURLWithPath: pcb).deletingPathExtension().lastPathComponent + "-" + shot + ".png" }

    var body: some View {
        NavigationStack {
            VStack(spacing: 10) {
                if let result {
                    DZoom(decoded: result.1, active: true, preserveZoom: true).frame(maxWidth: .infinity, maxHeight: .infinity)
                    if let note = standins?.note({ Tr.sexcrandr_standins(n: $0, parts: $1) }) {
                        Text(note)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityIdentifier("sexcrandr.standins")
                    }
                    if !client.streamer {
                        FlowRow(spacing: 12) {
                            Button(Tr.k("common.save")) { saving = true }
                            CopyRender(png: result.0)
                            ShareLink(item: DSharedFile(name: name, data: result.0), preview: SharePreview(name)) {
                                Label(Tr.k("ios.share"), systemImage: "square.and.arrow.up")
                            }
                        }
                        .fileExporter(isPresented: $saving, document: RenderPNG(result.0), contentType: .png, defaultFilename: name) {
                            if case .failure = $0 { saveFailed = true }
                        }
                        if saveFailed { Text(Tr.k("sexcrandr.phone.savefailed")).foregroundStyle(.red) }
                    }
                    Button(Tr.k("sexcrandr.phone.mode")) { revision = nil; self.result = nil; standins = nil; state = RenderState(phase: "ready") }
                        .disabled(state.phase != "done")
                } else if state.running || state.phase == "download" {
                    Spacer()
                    if let fraction = state.fraction {
                        ProgressView(value: fraction)
                        Text(fraction, format: .percent).monospacedDigit()
                    } else { ProgressView() }
                    Text(Tr.k(state.label)).accessibilityIdentifier("sexcrandr.progress")
                    Spacer()
                } else if let options {
                    Form {
                        Section(URL(fileURLWithPath: pcb).lastPathComponent) {
                            Picker(Tr.k("sexcrandr.phone.mode"), selection: $mode) {
                                ForEach(options.modes ?? [], id: \.self) { value in
                                    Text(Tr.k(RenderState.optionKey(value))).tag(value)
                                }
                            }
                            Picker(Tr.k("sexcrandr.phone.shot"), selection: $shot) {
                                ForEach(options.shots ?? [], id: \.self) { value in
                                    Text(Tr.k(RenderState.optionKey(value))).tag(value)
                                }
                            }
                            Picker(Tr.k("sexcrandr.phone.hdri"), selection: $hdri) {
                                ForEach(options.hdris ?? [], id: \.self) { value in
                                    Text(value.isEmpty ? Tr.k("sexcrandr.phone.default") : value.replacingOccurrences(of: "_", with: " ").capitalized).tag(value)
                                }
                            }
                            Toggle(Tr.k("sexcrandr.phone.high"), isOn: $high)
                        }
                        if state.phase != "ready" { Text(Tr.k(state.label)).foregroundStyle(.red) }
                        Button(Tr.k("native.image.render")) { request += 1 }.accessibilityIdentifier("sexcrandr.render")
                    }
                } else {
                    Spacer()
                    Text(Tr.k(state.label))
                    Button(Tr.k("tools.retry")) { request += 1 }
                    Spacer()
                }
            }
            .padding().navigationTitle(Tr.k("sexcrandr.phone.title")).navigationBarTitleDisplayMode(.inline)
            .toolbar { Button(Tr.k("common.close")) { dismiss() } }
        }
        .task(id: request) { await update() }
        .task(id: revision) {
            guard let revision else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(900))
                guard !Task.isCancelled else { return }
                guard let reply: RenderState = try? await client.call("sexcrandr.pane",
                    ["thread":thread, "pcb":pcb, "action":"revision", "revision":revision]) else { continue }
                guard !Task.isCancelled else { return }
                if reply.phase == "unavailable" { return }
                if reply.phase == "board" {
                    result = nil
                    standins = nil
                    state = reply
                    self.revision = ""
                } else if reply.phase == "changed" {
                    changedRevision = reply.revision
                    request += 1
                    return
                }
            }
        }
    }

    private func update() async {
        let previous = revision, attempted = changedRevision
        changedRevision = nil
        revision = nil
        var job: String?
        let params = ["thread":thread, "pcb":pcb]
        defer {
            if previous != nil && !Task.isCancelled && state.phase != "done" {
                result = nil
                standins = nil
                if let previous { revision = state.watchAfterFailure(previous: previous, attempted: attempted) }
            }
            if let job {
                Task { _ = try? await client.call("sexcrandr.pane", ["thread": thread, "action":"cancel", "job":job], as: RenderState.self) }
            }
        }
        do {
            state = RenderState(phase: "prepare")
            saveFailed = false
            if options == nil {
                let reply: RenderState = try await client.call("sexcrandr.pane", params.merging(["action":"status"]) { _, b in b })
                state = reply
                if reply.phase == "ready" { options = reply }
                return
            }
            var args: [String: Any] = params
            args["action"] = "start"; args["mode"] = mode; args["shot"] = shot; args["hdri"] = hdri; args["high"] = high
            state = try await client.call("sexcrandr.pane", args)
            job = state.job
            while state.running, let job {
                try await Task.sleep(for: .milliseconds(300))
                state = try await client.call("sexcrandr.pane", ["thread":thread, "action":"poll", "job": job])
            }
            guard state.phase == "done", let blob = state.blob else {
                if state.running { state = RenderState(phase: "failed") }
                return
            }
            let rendered = state.revision
            let renderedStandins = state.standins
            state = RenderState(phase: "download")
            guard let data = await client.blobBytes(blob),
                  let decoded = await Task.detached(priority: .userInitiated, operation: { DDecodedImage.decode(data) }).value else {
                state = RenderState(phase: "failed")
                return
            }
            revision = rendered
            standins = renderedStandins
            result = (data, decoded)
            state = RenderState(phase: "done")
        } catch {
            if !Task.isCancelled { state = RenderState(phase: "failed") }
        }
    }
}
