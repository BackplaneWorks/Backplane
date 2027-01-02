import PhotosUI
import SwiftUI
import UIKit

/// Redesigned New Thread sheet built on DesignKit: native sheet presentation, in-sheet project switcher,
/// clean card composer surface, and thumb-reachable action bar with >= 44 pt targets.
struct HomeNewThreadSheet: View {
    let client: DataClient
    let initialProject: String
    let started: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize

    @State private var activeProject: String
    @State private var text = ""
    @State private var box = ""
    @State private var error = ""
    @State private var busy = false
    @State private var choice = DNewThreadChoice()
    @State private var chip = ""
    @State private var approval = ""
    private struct Picking: Identifiable { let id: String }
    @State private var picking: Picking?

    @State private var pending: [Data] = []
    @State private var pendingVideos: [URL] = []
    @State private var picked: [PhotosPickerItem] = []
    @State private var photoLibrary = false
    @State private var camera = false
    @State private var drawing = false

    @State private var target = ""
    @FocusState private var typing: Bool
    @State private var minute = 0
    @State private var sentTick = 0
    @State private var errorTick = 0

    init(client: DataClient, project: String, started: @escaping (String) -> Void) {
        self.client = client
        self.initialProject = project
        self.started = started
        _activeProject = State(initialValue: project)
    }

    private var owner: DProject? {
        client.projects.first { $0.id == activeProject || $0.newOn.contains { $0.value == activeProject } }
    }
    private var runTo: String { target.isEmpty ? activeProject : target }
    private var wait: StartWait? { box.isEmpty ? nil : client.waiting(box) }
    private var starting: Bool { busy || client.starting.contains(box) }
    private var goes: Bool { _ = minute; return !box.isEmpty && client.goesByItself(box) }
    private var startAction: HomeNewThreadStartAction { HomeNewThreadModel.startAction(starting: starting, goesByItself: goes) }
    private var canAttach: Bool {
        HomeNewThreadModel.canAttach(canSendImages: client.canSendImages, images: pending.count, videos: pendingVideos.count)
    }
    private var remainingSlots: Int {
        HomeNewThreadModel.remainingAttachmentSlots(images: pending.count, videos: pendingVideos.count)
    }
    private var destinationOptions: [HomeNewThreadOption] {
        let projectOptions = client.projects.map { p in
            HomeNewThreadOption(id: p.id, title: p.title, isChat: false, machineLine: p.runsOn, icon: p.icon, css: p.css)
        }
        return HomeNewThreadModel.options(projects: projectOptions, chatTitle: Tr.t("New chat (no project)"))
    }
    private var canSwitchDestination: Bool {
        HomeNewThreadModel.canSwitchDestination(projectCount: client.projects.filter { $0.id != Home.chats }.count)
    }
    private var sheetTitle: String {
        if activeProject == Home.chats { return Tr.t("New chat") }
        return owner?.title ?? Tr.t("New thread")
    }
    private var whereLine: String {
        guard let o = owner else { return "" }
        let chosen = o.newOn.first(where: { $0.value == runTo })
        if !o.runsOn.isEmpty && (chosen == nil || chosen == o.newOn.first) {
            return SidebarText.machineLine(o.runsOn, local: !(o.newOn.first?.value ?? o.id).contains("~"))
        }
        if let w = chosen, o.newOn.count > 1 || o.mark != nil { return w.line }
        return ""
    }

    var body: some View {
        presentationLayer
            .onChange(of: picked) { _, items in loadPickedItems(items) }
            .onChange(of: choice) { if let w = wait, DNewThreadChoice(kept: w.choice) != choice { client.takeBack(box) } }
            .onChange(of: runTo) { if let w = wait, w.project != runTo { client.takeBack(box) } }
            .onChange(of: pending) { if wait != nil, pending != client.waitPictures(box) { client.takeBack(box) } }
            .onChange(of: pendingVideos) { if !pendingVideos.isEmpty { client.takeBack(box) } }
            .onChange(of: client.startEnd) { ended() }
            .onChange(of: client.conn) { _, c in error = BoxDraft.still(error, online: c == .online) }
            .task(id: choice) { await refreshPickerChip() }
            .task(id: wait) { while wait != nil, !Task.isCancelled { try? await Task.sleep(for: .seconds(60)); minute += 1 } }
            .kitHaptic(.pick, trigger: activeProject)
            .kitHaptic(.sent, trigger: sentTick)
            .kitHaptic(.failed, trigger: errorTick)
    }

    private var presentationLayer: some View {
        NavigationStack {
            sheetBody
                .background(Kit.ground.ignoresSafeArea())
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(Tr.t("Cancel")) { dismiss() }
                            .foregroundStyle(Kit.secondary)
                            .accessibilityIdentifier("data.thread.new.cancel")
                    }
                    ToolbarItem(placement: .principal) {
                        destinationHeader
                    }
                }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Kit.ground)
        .presentationCornerRadius(Kit.Corner.sheet)
        .sheet(item: $picking) { DataPickerSheet(client: client, thread: nil, choice: $choice, start: $0.id) }
        .fullScreenCover(isPresented: $drawing) { DataPadView { add([$0]) } }
        .photosPicker(isPresented: $photoLibrary, selection: $picked, maxSelectionCount: max(1, remainingSlots), matching: .any(of: [.images, .videos]))
        .fullScreenCover(isPresented: $camera) { DCamera { d in camera = false; if let d { add([d]) } }.ignoresSafeArea() }
    }

    private var sheetBody: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.Space.medium) {
                    machineRow
                    composerCard
                    statusBanner
                    attachmentsStrip
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.top, Kit.Space.small)
                .padding(.bottom, Kit.Space.medium)
            }
            .scrollDismissesKeyboard(.interactively)

            actionFooter
        }
    }

    @ViewBuilder private var destinationHeader: some View {
        if canSwitchDestination {
            Menu {
                ForEach(destinationOptions) { opt in
                    Button {
                        switchDestination(to: opt.id)
                    } label: {
                        if opt.id == activeProject {
                            Label(streamed(opt.title), systemImage: "checkmark")
                        } else if opt.isChat {
                            Label(streamed(opt.title), systemImage: "bubble.left")
                        } else {
                            Label(streamed(opt.title), systemImage: dataBadgeSymbol(opt.icon))
                        }
                    }
                }
            } label: {
                HStack(spacing: Kit.Space.tight + Kit.Space.hair) {
                    destinationBadge
                    Text(verbatim: streamed(sheetTitle))
                        .font(Kit.TypeRole.section)
                        .foregroundStyle(Kit.ink)
                        .lineLimit(1)
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(Kit.tertiary)
                }
                .frame(minHeight: Kit.touch)
                .contentShape(Rectangle())
            }
            .accessibilityIdentifier("data.thread.new.destination")
        } else {
            HStack(spacing: Kit.Space.tight + Kit.Space.hair) {
                destinationBadge
                Text(verbatim: streamed(sheetTitle))
                    .font(Kit.TypeRole.section)
                    .foregroundStyle(Kit.ink)
                    .lineLimit(1)
            }
        }
    }

    @ViewBuilder private var destinationBadge: some View {
        if activeProject == Home.chats {
            Image(systemName: "bubble.left")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Kit.secondary)
        } else if let o = owner {
            if o.icon == "backplane" {
                BrandMark(size: 16)
            } else {
                Image(systemName: dataBadgeSymbol(o.icon))
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Color(css: o.css) ?? Kit.good)
            }
        }
    }

    @ViewBuilder private var machineRow: some View {
        if !whereLine.isEmpty {
            let choices = owner?.newOn ?? []
            if choices.count > 1 {
                Menu {
                    ForEach(choices, id: \.value) { n in
                        Button {
                            target = n.value
                        } label: {
                            if runTo == n.value {
                                Label(streamed(n.displayLabel), systemImage: "checkmark")
                            } else {
                                Text(verbatim: streamed(n.displayLabel))
                            }
                        }
                    }
                } label: {
                    HStack(spacing: Kit.Space.tight) {
                        Image(systemName: "desktopcomputer")
                            .imageScale(.small)
                        Text(verbatim: whereLine)
                        Image(systemName: "chevron.down")
                            .font(.caption2.weight(.semibold))
                    }
                    .font(Kit.TypeRole.meta.weight(.medium))
                    .foregroundStyle(Kit.secondary)
                    .frame(minHeight: Kit.touch, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .accessibilityIdentifier("data.thread.new.where")
            } else {
                HStack(spacing: Kit.Space.tight) {
                    Image(systemName: "desktopcomputer")
                        .imageScale(.small)
                    Text(verbatim: whereLine)
                }
                .font(Kit.TypeRole.meta)
                .foregroundStyle(Kit.secondary)
                .padding(.horizontal, Kit.Space.tight)
                .accessibilityIdentifier("data.thread.new.where")
            }
        }
    }

    private var composerCard: some View {
        ZStack(alignment: .topLeading) {
            TextEditor(text: $text)
                .font(Kit.TypeRole.row)
                .foregroundStyle(Kit.ink)
                .scrollContentBackground(.hidden)
                .focused($typing)
                .frame(minHeight: 132)
                .onAppear {
                    if box.isEmpty { open(projectId: activeProject) }
                    typing = true
                }
                .onChange(of: text) { old, next in
                    client.typedNew(box, old, next, busy: starting)
                }
                .accessibilityIdentifier("data.thread.new.text")

            if text.isEmpty {
                Text(Tr.t("What should it do?"))
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.tertiary)
                    .padding(.top, Kit.Space.small)
                    .padding(.leading, Kit.Space.tight + 1)
                    .allowsHitTesting(false)
            }
        }
        .kitCard(padding: Kit.Space.medium, corner: Kit.Corner.card)
    }

    @ViewBuilder private var statusBanner: some View {
        if !error.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Image(systemName: KitStatus.failed.symbol)
                    .foregroundStyle(Kit.bad)
                Text(Tr.t(error))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.bad)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, Kit.Space.tight)
            .accessibilityIdentifier("data.thread.new.error")
        } else if wait != nil, !starting {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Image(systemName: goes ? KitStatus.waiting.symbol : KitStatus.failed.symbol)
                    .foregroundStyle(goes ? Kit.secondary : Kit.bad)
                Text(Tr.k(goes ? "action.state.reserved" : "surface.not.sent"))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(goes ? Kit.secondary : Kit.bad)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, Kit.Space.tight)
            .accessibilityIdentifier("data.thread.new.wait")
        }
    }

    @ViewBuilder private var attachmentsStrip: some View {
        if !pending.isEmpty || !pendingVideos.isEmpty {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                if !pending.isEmpty {
                    DataPendingPics(pending: $pending)
                }
                if !pendingVideos.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: Kit.Space.medium) {
                            ForEach(pendingVideos, id: \.self) { u in
                                DataPendingVideoThumb(url: u) {
                                    pendingVideos.removeAll { $0 == u }
                                    try? FileManager.default.removeItem(at: u)
                                }
                            }
                        }
                    }
                    .accessibilityIdentifier("data.thread.new.videos")
                }
            }
            .kitAnimation(Kit.Motion.quick, value: pending.count + pendingVideos.count)
        }
    }

    private var actionFooter: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if !approval.isEmpty {
                Button { picking = Picking(id: DataPickerSheet.more) } label: {
                    Text(Tr.native_thread_permissions_current(mode: Tr.t(approval)))
                        .font(Kit.TypeRole.meta)
                        .foregroundStyle(Kit.secondary)
                        .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .frame(minHeight: Kit.touch)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("data.thread.new.approval")
            }

            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    modelButton
                    HStack(spacing: Kit.Space.small) {
                        attachMenu
                        drawButton
                        Spacer(minLength: Kit.Space.small)
                        primaryActionButton
                    }
                }
            } else {
                HStack(spacing: Kit.Space.small) {
                    modelButton
                    attachMenu
                    drawButton
                    primaryActionButton
                }
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.small + Kit.Space.hair)
        .background(Kit.ground)
        .overlay(alignment: .top) {
            Rectangle().fill(Kit.hairline).frame(height: 0.5)
        }
    }

    @ViewBuilder private var modelButton: some View {
        if client.has("picker") {
            let pv = choice.provider.flatMap { $0.isEmpty ? nil : $0 } ?? ProviderMarks.providerOfChip(chip)
            let label = HomeNewThreadModel.compactModelLabel(chip: chip, hasProviderMark: !pv.isEmpty)
            Button { picking = Picking(id: "") } label: {
                HStack(spacing: Kit.Space.small - Kit.Space.hair) {
                    if !pv.isEmpty { ProviderMark(provider: pv, size: 15) }
                    Text(verbatim: label.isEmpty ? " " : label)
                        .font(Kit.TypeRole.detail.weight(.medium))
                        .foregroundStyle(Kit.ink)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .padding(.horizontal, Kit.Space.medium)
                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(streamed(Tr.ios_model_label(model: chip)))
            .accessibilityIdentifier("data.thread.new.model")
        } else {
            Spacer(minLength: 0)
        }
    }

    private var attachMenu: some View {
        Menu {
            Button(Tr.t("Choose a photo"), systemImage: "photo") { photoLibrary = true }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button(Tr.t("Take a photo"), systemImage: "camera") { camera = true }
            }
        } label: {
            Image(systemName: "paperclip")
                .font(.body.weight(.medium))
                .foregroundStyle(canAttach ? Kit.ink : Kit.tertiary)
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                .contentShape(Rectangle())
        }
        .disabled(!canAttach)
        .accessibilityLabel(Tr.t("Attach pictures"))
        .accessibilityIdentifier("data.thread.new.attach")
    }

    private var drawButton: some View {
        KitIconButton(symbol: "pencil.tip", label: Tr.t("Draw"), tint: canAttach ? Kit.ink : Kit.tertiary) {
            drawing = true
        }
        .disabled(!canAttach)
        .accessibilityIdentifier("data.thread.new.draw")
    }

    @ViewBuilder private var primaryActionButton: some View {
        switch startAction {
        case .editQueued:
            Button(Tr.k("queue.edit")) {
                client.takeBack(box)
                typing = true
            }
            .buttonStyle(.kitTinted)
            .accessibilityIdentifier("data.thread.new.edit")
        case .start, .starting:
            Button(streamed(Tr.t(starting ? "Starting…" : "Start"))) {
                Task { await start() }
            }
            .buttonStyle(.kitFilled)
            .disabled(starting)
            .accessibilityIdentifier("data.thread.new.start")
        }
    }

    // MARK: state & hub actions

    private func open(projectId: String) {
        box = client.box("new/" + projectId)
        text = client.drafts[box] ?? ""
        if let w = wait {
            choice = DNewThreadChoice(kept: w.choice)
            target = w.project
            pending = client.waitPictures(box)
        }
        if let e = client.startSeen(box) { error = e.refusal }
    }

    private func switchDestination(to nextProject: String) {
        guard nextProject != activeProject else { return }
        let oldBox = box
        let nextBox = client.box("new/" + nextProject)
        let plan = HomeNewThreadModel.planDraftSwitch(currentText: text, targetDraft: client.drafts[nextBox] ?? "")
        if plan.clearSourceDraft && !oldBox.isEmpty {
            client.typedNew(oldBox, text, "", busy: false)
        }
        activeProject = nextProject
        target = ""
        box = nextBox
        text = plan.nextText
        if plan.carryDraftToTarget {
            client.typedNew(nextBox, "", plan.nextText, busy: false)
        }
        if let w = wait {
            choice = DNewThreadChoice(kept: w.choice)
            target = w.project
            pending = client.waitPictures(box)
        }
        error = client.startSeen(box)?.refusal ?? ""
    }

    private func refreshPickerChip() async {
        guard client.has("picker") else { return }
        if let p = try? await client.picker(thread: nil, choice) {
            chip = p.chip
            approval = p.approval
        }
    }

    private func ended() {
        guard let e = client.startSeen(box) else { return }
        if e.thread.isEmpty {
            error = e.refusal
            errorTick += 1
        } else {
            sentTick += 1
            dismiss()
            started(e.thread)
        }
    }

    private func start() async {
        error = ""
        guard !starting else { return }
        if pendingVideos.isEmpty {
            sentTick += 1
            return client.start(box, project: runTo, choice: choice, images: pending)
        }
        client.takeBack(box)
        busy = true
        defer { busy = false }
        let promptText = text
        let hub = client.usingKey
        let movies = pendingVideos
        do {
            let t = try await client.createThread(project: runTo, text: "", choice: choice, images: [], box: box)
            let uploaded = try await BoxDraft.uploadVideos(movies) { u in
                guard hub == client.usingKey, movies == pendingVideos else { throw DError(code: "upload", message: Tr.k("upload.failed")) }
                let file = try await client.attachFile(t.id, url: u)
                guard hub == client.usingKey, movies == pendingVideos else { throw DError(code: "upload", message: Tr.k("upload.failed")) }
                return file
            } remove: { try? FileManager.default.removeItem(at: $0) }
            pendingVideos = []
            client.send(t.id, promptText, images: pending, files: uploaded)
            client.boxSent(box, promptText)
            sentTick += 1
            dismiss()
            started(t.id)
        } catch {
            self.error = error.localizedDescription
            errorTick += 1
        }
    }

    private func loadPickedItems(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        Task {
            var raw: [Data] = []
            for it in items {
                if VideoMedia.isVideoItem(it) {
                    if let movie = try? await it.loadTransferable(type: PickedMovie.self) {
                        if pending.count + pendingVideos.count < HomeNewThreadModel.maxAttachments {
                            pendingVideos.append(movie.url)
                        }
                    }
                } else if let d = try? await it.loadTransferable(type: Data.self) {
                    raw.append(d)
                }
            }
            picked = []
            if !raw.isEmpty { add(raw) }
        }
    }

    private func add(_ raw: [Data]) {
        Task {
            let small = await Task.detached { raw.compactMap { DataClient.prepared($0) } }.value
            pending = Array((pending + small).prefix(HomeNewThreadModel.maxAttachments))
        }
    }
}
