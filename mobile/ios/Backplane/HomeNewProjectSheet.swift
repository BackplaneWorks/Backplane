import SwiftUI

/// Redesigned New Project sheet built on DesignKit:
/// - Native sheet presentation (Kit.ground, Kit.Corner.sheet) and system-font toolbar actions.
/// - Native segmented mode picker (Open folder / Clone from git) replacing the 34 pt dbox tabs.
/// - Mono reserved strictly for the filesystem path field (>= 44 pt) and directory entries (>= 44 pt).
/// - Full parity with FolderRead, pendingClone, DataCloneView, and data.project.* / data.clone.go IDs.
struct HomeNewProjectSheet: View {
    let client: DataClient

    @Environment(\.dismiss) private var dismiss
    @State private var folderRead = FolderRead()
    @State private var dirs: DDirs?
    @State private var path = ""
    @State private var error = ""
    @State private var busy = false
    @State private var cloning = false
    @State private var clone = CloneForm()
    @State private var addedTick = 0
    @State private var errorTick = 0

    private var canAdd: Bool {
        !busy && !path.trimmingCharacters(in: .whitespaces).isEmpty
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 0) {
                if client.has("clone") {
                    KitSwitch(
                        label: Tr.t("New project"),
                        items: [
                            (id: "folder", title: Tr.t("Open folder")),
                            (id: "clone", title: Tr.t("Clone from git")),
                        ],
                        chosen: Binding(
                            get: { cloning ? "clone" : "folder" },
                            set: { cloning = ($0 == "clone") }
                        ),
                        id: "data.project.mode"
                    )
                    .padding(.horizontal, Kit.Space.gutter)
                    .padding(.top, Kit.Space.medium)
                    .padding(.bottom, Kit.Space.small)
                }

                if cloning && client.has("clone") {
                    DataCloneView(client: client, form: clone, finish: finish)
                } else {
                    folderPicker
                }
            }
            .background(Kit.ground)
            .navigationTitle(Tr.t("New project"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(Tr.t("Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if cloning && client.has("clone") {
                        if clone.job == nil {
                            Button(Tr.t("Clone")) {
                                Task { await clone.start(client) }
                            }
                            .fontWeight(.semibold)
                            .disabled(!clone.canStart)
                            .accessibilityIdentifier("data.clone.go")
                        }
                    } else {
                        Button(Tr.t("Add")) {
                            Task { await add() }
                        }
                        .fontWeight(.semibold)
                        .disabled(!canAdd)
                        .accessibilityIdentifier("data.project.add.confirm")
                    }
                }
            }
            .kitHaptic(.sent, trigger: addedTick)
            .kitHaptic(.failed, trigger: errorTick)
            .task {
                if dirs == nil && path.isEmpty { await go(nil) }
            }
            .onAppear {
                if let c = client.pendingClone {
                    client.pendingClone = nil
                    cloning = true
                    clone.repoText = c.repo
                    clone.text = c.text
                }
            }
        }
        .presentationBackground(Kit.ground)
        .presentationCornerRadius(Kit.Corner.sheet)
    }

    private func finish(_ a: Clone.After) {
        switch a {
        case .thread(let t): client.pendingThread = t
        case .project(let p): client.focusProject = p
        case .stay, .dismiss: break
        }
        addedTick += 1
        dismiss()
    }

    private var folderPicker: some View {
        List {
            Section {
                TextField(
                    Tr.t("Folder on the hub's computer"),
                    text: Binding(
                        get: { path },
                        set: { path = $0; folderRead.edited = true }
                    )
                )
                .font(.body.monospaced())
                .foregroundStyle(Kit.ink)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .frame(minHeight: Kit.touch)
                .accessibilityIdentifier("data.project.path")
                .kitListRow()

                if !error.isEmpty {
                    HStack(alignment: .top, spacing: Kit.Space.small) {
                        Image(systemName: KitStatus.failed.symbol)
                            .foregroundStyle(Kit.bad)
                            .accessibilityHidden(true)
                        Text(Tr.t(error))
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.bad)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.vertical, Kit.Space.small)
                    .kitListRow()
                }
            }

            if let d = dirs {
                Section {
                    if d.parent != d.path {
                        dirRow(name: "..", icon: "arrow.up.left", tint: Kit.secondary) {
                            Task { await go(d.parent) }
                        }
                    }
                    ForEach(d.dirs, id: \.self) { name in
                        let nextPath = d.path.hasSuffix("/") ? d.path + name : d.path + "/" + name
                        dirRow(name: name, icon: "folder.fill", tint: Kit.accent) {
                            Task { await go(nextPath) }
                        }
                    }
                }
            }
        }
        .kitList()
    }

    private func dirRow(name: String, icon: String, tint: Color, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: Kit.Space.medium) {
                Image(systemName: icon)
                    .font(.body.weight(.medium))
                    .foregroundStyle(tint)
                    .frame(width: 22)
                    .accessibilityHidden(true)
                Text(verbatim: streamed(name))
                    .font(name == ".." ? Kit.TypeRole.row.monospaced() : Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Kit.tertiary)
                    .accessibilityHidden(true)
            }
            .padding(.vertical, Kit.Space.small)
            .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(KitRowPress())
        .kitListRow()
    }

    private func go(_ p: String?) async {
        let request = folderRead.begin()
        do {
            let d = try await client.dirs(p)
            guard !Task.isCancelled, folderRead.accepts(request) else { return }
            dirs = d
            error = ""
            if folderRead.fillsPath(request) { path = d.path }
        } catch {
            guard !Task.isCancelled, folderRead.accepts(request) else { return }
            self.error = error.localizedDescription
            errorTick += 1
        }
    }

    private func add() async {
        busy = true
        defer { busy = false }
        do {
            _ = try await client.addProject(path: path.trimmingCharacters(in: .whitespaces))
            addedTick += 1
            dismiss()
        } catch {
            self.error = error.localizedDescription
            errorTick += 1
        }
    }
}
