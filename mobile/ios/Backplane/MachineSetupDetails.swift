import SwiftUI

typealias MachineRowButton = (label: String, action: String, value: String, on: Bool)

struct MachineSetupDetails {
    struct Check {
        let label: String
        let done: Bool?
        let buttons: [MachineRowButton]
    }

    let phase: String
    let scope: String
    let provider: String
    let vm: String
    let code: String
    let checks: [Check]
    let moves: [String]
    let stays: [String]
    let machineNames: [String: String]

    init(_ row: [String: Any]) {
        phase = row["phase"] as? String ?? ""
        scope = row["scope"] as? String ?? ""
        provider = row["provider"] as? String ?? ""
        vm = row["vmId"] as? String ?? ""
        code = row["deviceCode"] as? String ?? ""
        let ready = row["readiness"] as? [String: Any]
        checks = (ready?["checks"] as? [[String: Any]] ?? []).map { item in
            Check(label: item["label"] as? String ?? "", done: item["done"] as? Bool,
                  buttons: (item["buttons"] as? [[String: Any]] ?? []).map {
                ($0["label"] as? String ?? "", $0["action"] as? String ?? "", $0["value"] as? String ?? "", $0["on"] as? Bool ?? false)
            })
        }
        moves = ready?["moves"] as? [String] ?? []
        stays = ready?["stays"] as? [String] ?? []
        var names: [String: String] = [:]
        for b in row["buttons"] as? [[String: Any]] ?? [] where b["action"] as? String == "machine-terminal-open" {
            if let link = b["value"] as? String, let name = b["machineName"] as? String { names[link] = name }
        }
        machineNames = names
    }

    var badge: String? {
        guard !vm.isEmpty || !provider.isEmpty else { return nil }
        return ["available": "Available", "connecting": "Connecting", "failed": "Failed", "paired": "Connected",
                "absent": "Not installed", "installing": "Installing", "installed": "Installed", "signing-in": "Signing in",
                "device-code": "Waiting for browser", "oauth": "Waiting for browser", "verifying": "Verifying", "signed-in": "Signed in"][phase]
    }
}

struct MachineSetupDetailView: View {
    let details: MachineSetupDetails
    var pendingLabel: (String, String) -> String? = { _, _ in nil }
    let press: (MachineRowButton) -> Void
    var body: some View {
        if let badge = details.badge {
            let color = details.phase == "failed" ? BackplaneDesign.bad : ["paired", "signed-in"].contains(details.phase) ? BackplaneDesign.ok : BackplaneDesign.accent
            Text(Tr.t(badge)).dmono(11, bold: true).foregroundStyle(color)
                .padding(.horizontal, 8).padding(.vertical, 4).background(color.opacity(0.12), in: Capsule())
        }
        if !details.code.isEmpty {
            HStack {
                Text(verbatim: streamed(details.code)).dmono(22, bold: true).textSelection(.enabled)
                Spacer()
                DCopyButton(text: details.code, label: Tr.t("Copy"))
            }.padding(10).dbox()
        }
        ForEach(Array(details.checks.enumerated()), id: \.offset) { _, check in
            VStack(alignment: .leading, spacing: 4) {
                Label(streamed(Tr.t(check.label)), systemImage: check.done == true ? "checkmark.circle.fill" : check.done == false ? "xmark.circle" : "questionmark.circle")
                    .accessibilityValue(Tr.k(check.done == true ? "machines.setup.ui.ready" : check.done == false ? "machines.setup.ui.attention" : "machines.setup.ui.unknown"))
                    .dui(13).foregroundStyle(check.done == true ? BackplaneDesign.ok : check.done == false ? BackplaneDesign.warn : BackplaneDesign.dim)
                ForEach(Array(check.buttons.enumerated()), id: \.offset) { _, b in
                    if let pending = pendingLabel(b.action, b.value) {
                        Button {} label: {
                            HStack(spacing: 6) {
                                ProgressView().controlSize(.mini)
                                Text(Tr.t(pending))
                            }
                        }
                        .buttonStyle(DButton(primary: false, compact: true))
                        .disabled(true)
                        .opacity(0.72)
                    } else {
                        Button(streamed(Tr.t(b.label))) { press(b) }.buttonStyle(DButton(primary: false, compact: true))
                    }
                }
            }
        }
        group("machines.setup.ui.moves", details.moves)
        group("machines.setup.ui.stays", details.stays)
    }
    @ViewBuilder private func group(_ label: String, _ values: [String]) -> some View {
        if !values.isEmpty {
            Text(Tr.k(label)).dui(13, weight: .semibold)
            Text(values.map { Tr.t($0) }.joined(separator: " · ")).dui(13).foregroundStyle(BackplaneDesign.dim)
        }
    }
}
