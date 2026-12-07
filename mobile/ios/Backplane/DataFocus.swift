import SwiftUI

/// Executive Focus & Chief-of-Staff screen for iOS (opt-in Uberbot extension; hidden when OFF).
/// Driven 100% by the hub's `focus.*` RPCs — zero hardcoded UI data.
struct DataFocusView: View {
    @ObservedObject var client: DataClient
    @State private var loading = true
    @State private var errorMessage: String?
    @State private var enabled = false
    @State private var soloCalendar = false
    @State private var rhythm = "adaptive"
    @State private var briefTab = "morning"
    @State private var pillars: [[String: Any]] = []
    @State private var decisions: [[String: Any]] = []
    @State private var radar: [[String: Any]] = []
    @State private var morningBrief: [String: Any]?
    @State private var eodSweep: [String: Any]?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let err = errorMessage, !err.isEmpty {
                    Text(err)
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.bad)
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
                }

                // Header & Guardrail summary
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text(Tr.t("Chief of Staff"))
                            .dmono(11, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.accent)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 6))
                        Text(Tr.t(soloCalendar
                                  ? "Guardrails: emails & external invites staged · solo blocks on"
                                  : "Guardrails: emails & external invites staged"))
                            .dui(12)
                            .foregroundStyle(BackplaneDesign.dim)
                            .lineLimit(2)
                    }
                    HStack(spacing: 8) {
                        Button(Tr.t("Morning Brief")) {
                            briefTab = "morning"
                            Task { await callAndApply("focus.brief.generate", ["kind": "morning"]) }
                        }
                        .buttonStyle(.bordered)
                        Button(Tr.t("EOD Sweep")) {
                            briefTab = "eod"
                            Task { await callAndApply("focus.brief.generate", ["kind": "eod"]) }
                        }
                        .buttonStyle(.bordered)
                        Spacer()
                        Button {
                            Task { await reload() }
                        } label: {
                            Image(systemName: "arrow.clockwise")
                        }
                        .buttonStyle(.bordered)
                    }
                }

                // Brief & Overnight Handoff strip
                briefCard

                // Zone 1: North Star / Focus Pillars
                pillarsSection

                // Zone 2: Decisions Waiting on You (1-tap Decision Cards)
                decisionsSection

                // Zone 3: Drifting & Pending Radar
                radarSection
            }
            .padding(16)
        }
        .background(BackplaneDesign.bg.ignoresSafeArea())
        .navigationTitle(Tr.t("Executive Focus"))
        .task { await reload() }
    }

    @ViewBuilder private var briefCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("", selection: $briefTab) {
                Text(Tr.t("Morning Brief")).tag("morning")
                Text(Tr.t("EOD Sweep")).tag("eod")
            }
            .pickerStyle(.segmented)

            if briefTab == "morning" {
                if let mb = morningBrief {
                    Text(mb["summary"] as? String ?? "")
                        .dui(14)
                        .foregroundStyle(BackplaneDesign.text)
                    let movers = mb["topMovers"] as? [[String: Any]] ?? []
                    ForEach(Array(movers.enumerated()), id: \.offset) { idx, m in
                        VStack(alignment: .leading, spacing: 2) {
                            Text("0\(idx + 1) · \(m["kind"] as? String ?? "")")
                                .dmono(10, weight: .semibold)
                                .foregroundStyle(BackplaneDesign.accent)
                            Text(m["title"] as? String ?? "")
                                .dui(14, weight: .medium)
                                .foregroundStyle(BackplaneDesign.text)
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(BackplaneDesign.bg, in: RoundedRectangle(cornerRadius: 10))
                    }
                } else {
                    Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."))
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.dim)
                }
            } else {
                if let eod = eodSweep {
                    let briefId = eod["id"] as? String ?? ""
                    Text(eod["summary"] as? String ?? "")
                        .dui(14)
                        .foregroundStyle(BackplaneDesign.text)
                    let proposals = eod["overnightProposals"] as? [[String: Any]] ?? []
                    ForEach(Array(proposals.enumerated()), id: \.offset) { _, pr in
                        let pid = pr["id"] as? String ?? ""
                        let launched = pr["launchedThreadId"] as? String ?? ""
                        HStack(alignment: .center, spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(pr["title"] as? String ?? "")
                                    .dui(14, weight: .medium)
                                    .foregroundStyle(BackplaneDesign.text)
                                Text(pr["prompt"] as? String ?? "")
                                    .dui(12)
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .lineLimit(2)
                            }
                            Spacer()
                            if !launched.isEmpty {
                                Text(Tr.t("Running overnight"))
                                    .dmono(11, weight: .semibold)
                                    .foregroundStyle(BackplaneDesign.ok)
                            } else {
                                Button(Tr.t("Run overnight")) {
                                    Task { await callAndApply("focus.overnight.launch", ["briefId": briefId, "proposalId": pid]) }
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                            }
                        }
                        .padding(10)
                        .background(BackplaneDesign.bg, in: RoundedRectangle(cornerRadius: 10))
                    }
                } else {
                    Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."))
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.dim)
                }
            }
        }
        .padding(14)
        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder private var pillarsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Tr.t("NORTH STAR · FOCUS PILLARS"))
                    .dmono(11, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.dim)
                Spacer()
                Text("\(pillars.count)/5")
                    .dmono(11)
                    .foregroundStyle(BackplaneDesign.faint)
            }
            if pillars.isEmpty {
                Text(Tr.t("Ask your Uberbot to set your 3–5 Focus Pillars."))
                    .dui(13)
                    .foregroundStyle(BackplaneDesign.dim)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
            } else {
                ForEach(Array(pillars.enumerated()), id: \.offset) { idx, p in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("0\(idx + 1)")
                                .dmono(11, weight: .semibold)
                                .foregroundStyle(BackplaneDesign.accent)
                            Spacer()
                            let openD = p["openDecisions"] as? Int ?? 0
                            if openD > 0 {
                                Text("\(openD)")
                                    .dmono(11)
                                    .foregroundStyle(BackplaneDesign.warn)
                            }
                        }
                        Text(p["title"] as? String ?? "")
                            .dui(15, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.text)
                        Text(p["detail"] as? String ?? "")
                            .dui(13)
                            .foregroundStyle(BackplaneDesign.dim)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
                }
            }
        }
    }

    @ViewBuilder private var decisionsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Tr.t("DECISIONS WAITING ON YOU"))
                    .dmono(11, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.dim)
                Spacer()
                Text("\(decisions.count)")
                    .dmono(11)
                    .foregroundStyle(BackplaneDesign.faint)
            }
            if decisions.isEmpty {
                Text(Tr.t("Clear queue. No decisions waiting on your sign-off."))
                    .dui(13)
                    .foregroundStyle(BackplaneDesign.dim)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
            } else {
                ForEach(Array(decisions.enumerated()), id: \.offset) { _, d in
                    let did = d["id"] as? String ?? ""
                    let urgency = d["urgency"] as? String ?? "normal"
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text(d["kindLabel"] as? String ?? "")
                                .dmono(10, weight: .semibold)
                                .foregroundStyle(BackplaneDesign.accent)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 5))
                            Spacer()
                            Text(d["dueLabel"] as? String ?? "")
                                .dmono(11, weight: .semibold)
                                .foregroundStyle(urgency == "overdue" || urgency == "urgent" ? BackplaneDesign.bad : BackplaneDesign.warn)
                        }
                        Text(d["title"] as? String ?? "")
                            .dui(15, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.text)
                        Text(d["context"] as? String ?? "")
                            .dui(13)
                            .foregroundStyle(BackplaneDesign.dim)
                        Text(d["guardrailNote"] as? String ?? "")
                            .dmono(10)
                            .foregroundStyle(BackplaneDesign.faint)
                        HStack(spacing: 8) {
                            Button(Tr.t("Approve")) {
                                Task { await callAndApply("focus.decision.act", ["id": did, "action": "approve"]) }
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                            Button(Tr.t("Delegate")) {
                                Task { await callAndApply("focus.decision.act", ["id": did, "action": "delegate"]) }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            Button(Tr.t("Snooze")) {
                                Task { await callAndApply("focus.decision.act", ["id": did, "action": "snooze"]) }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            Button(Tr.t("Drop")) {
                                Task { await callAndApply("focus.decision.act", ["id": did, "action": "drop"]) }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
                }
            }
        }
    }

    @ViewBuilder private var radarSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Tr.t("DRIFTING & PENDING RADAR"))
                    .dmono(11, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.dim)
                Spacer()
                Text("\(radar.count)")
                    .dmono(11)
                    .foregroundStyle(BackplaneDesign.faint)
            }
            if radar.isEmpty {
                Text(Tr.t("Nothing drifting. Commitments and active projects are on track."))
                    .dui(13)
                    .foregroundStyle(BackplaneDesign.dim)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
            } else {
                ForEach(Array(radar.enumerated()), id: \.offset) { _, r in
                    let rid = r["id"] as? String ?? ""
                    let src = r["source"] as? String ?? "commitment"
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(r["title"] as? String ?? "")
                                .dui(14, weight: .medium)
                                .foregroundStyle(BackplaneDesign.text)
                            Spacer()
                            Text(r["reason"] as? String ?? "")
                                .dmono(11)
                                .foregroundStyle(BackplaneDesign.warn)
                        }
                        Text(r["context"] as? String ?? "")
                            .dui(12)
                            .foregroundStyle(BackplaneDesign.dim)
                        HStack(spacing: 8) {
                            Button(Tr.t("Resume")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "resume"]) }
                            }.buttonStyle(.bordered).controlSize(.small)
                            Button(Tr.t("Delegate")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "delegate"]) }
                            }.buttonStyle(.bordered).controlSize(.small)
                            Button(Tr.t("Park")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "park"]) }
                            }.buttonStyle(.bordered).controlSize(.small)
                            Button(Tr.t("Archive")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "archive"]) }
                            }.buttonStyle(.bordered).controlSize(.small)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
                }
            }
        }
    }

    private func reload() async {
        await callAndApply("focus.get", [:])
    }

    private func callAndApply(_ method: String, _ params: [String: Any]) async {
        loading = true
        defer { loading = false }
        do {
            let reply = try await client.call(method, params)
            let obj = (reply["result"] as? [String: Any]) ?? reply
            enabled = obj["enabled"] as? Bool ?? false
            soloCalendar = obj["soloCalendar"] as? Bool ?? false
            rhythm = obj["rhythm"] as? String ?? "adaptive"
            pillars = obj["pillars"] as? [[String: Any]] ?? []
            decisions = obj["decisions"] as? [[String: Any]] ?? []
            radar = obj["radar"] as? [[String: Any]] ?? []
            morningBrief = obj["morningBrief"] as? [String: Any]
            eodSweep = obj["eodSweep"] as? [String: Any]
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

/// Settings › Agents card for opting into Executive Focus (Chief of Staff). Off by default.
struct DataFocusSettingsCard: View {
    @ObservedObject var client: DataClient
    @State private var enabled = false
    @State private var soloCalendar = false
    @State private var rhythm = "adaptive"

    var body: some View {
        DSettingsCard(Tr.t("Executive Focus")) {
            VStack(alignment: .leading, spacing: 12) {
                Toggle(isOn: Binding(
                    get: { enabled },
                    set: { v in
                        enabled = v
                        Task { await setFocusEnabled(v) }
                    }
                )) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(Tr.t("Executive Focus (Chief of Staff)"))
                            .dui(15, weight: .medium)
                            .foregroundStyle(BackplaneDesign.text)
                        Text(Tr.t("Opt-in Focus & Brief view and Uberbot activity-driven briefs, commitment radar, and End-of-Day Sweep."))
                            .dui(12)
                            .foregroundStyle(BackplaneDesign.dim)
                    }
                }
                .accessibilityIdentifier("settings.focus.enabled")

                if enabled {
                    Divider()
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Tr.t("Brief & sweep rhythm"))
                                .dui(14, weight: .medium)
                                .foregroundStyle(BackplaneDesign.text)
                            Text(Tr.t("Adaptive follows your real message activity and stays silent during creative bursts."))
                                .dui(12)
                                .foregroundStyle(BackplaneDesign.dim)
                        }
                        Spacer()
                        Picker("", selection: Binding(
                            get: { rhythm },
                            set: { v in
                                rhythm = v
                                Task { await setKey("focus.rhythm", v) }
                            }
                        )) {
                            Text(Tr.t("Adaptive")).tag("adaptive")
                            Text(Tr.t("Manual")).tag("manual")
                        }
                        .pickerStyle(.segmented)
                        .frame(maxWidth: 160)
                    }
                    Divider()
                    Toggle(isOn: Binding(
                        get: { soloCalendar },
                        set: { v in
                            soloCalendar = v
                            Task { await setSoloCalendar(v) }
                        }
                    )) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Tr.t("Solo personal calendar blocks"))
                                .dui(14, weight: .medium)
                                .foregroundStyle(BackplaneDesign.text)
                            Text(Tr.t("Allow solo focus blocks with zero external attendees. Emails and external calendar invites always require 1-click approval."))
                                .dui(12)
                                .foregroundStyle(BackplaneDesign.dim)
                        }
                    }
                    .accessibilityIdentifier("settings.focus.solo_calendar")
                }
            }
            .padding(14)
        }
        .task { await load() }
    }

    private func load() async {
        if let reply = try? await client.call("focus.get", [:]) {
            let obj = (reply["result"] as? [String: Any]) ?? reply
            enabled = obj["enabled"] as? Bool ?? false
            soloCalendar = obj["soloCalendar"] as? Bool ?? false
            rhythm = obj["rhythm"] as? String ?? "adaptive"
        }
    }

    private func setFocusEnabled(_ v: Bool) async {
        await setKey("focus.enabled", v ? "on" : "off")
    }

    private func setSoloCalendar(_ v: Bool) async {
        await setKey("focus.solo_calendar", v ? "on" : "off")
    }

    private func setKey(_ key: String, _ value: String) async {
        _ = try? await client.call("setting.set", ["key": key, "value": value])
        await load()
    }
}

/// Opt-in Home toolbar button for Executive Focus (renders nothing when focus.enabled is OFF).
struct DataFocusToolbarButton: View {
    @ObservedObject var client: DataClient
    let onOpen: () -> Void
    @State private var enabled = false
    @State private var pending = 0

    var body: some View {
        Group {
            if enabled {
                Button(action: onOpen) {
                    HStack(spacing: 4) {
                        Image(systemName: "safari")
                            .foregroundStyle(BackplaneDesign.accent)
                        if pending > 0 {
                            Text("\(pending)")
                                .dmono(10, weight: .semibold)
                                .foregroundStyle(BackplaneDesign.onAccent)
                                .padding(.horizontal, 4)
                                .padding(.vertical, 1)
                                .background(BackplaneDesign.accent, in: Capsule())
                        }
                    }
                }
                .accessibilityLabel(Tr.t("Executive Focus"))
                .accessibilityIdentifier("data.home.focus")
            }
        }
        .task(id: client.conn) {
            guard client.conn == .online else { return }
            if let reply = try? await client.call("focus.get", [:]) {
                let obj = (reply["result"] as? [String: Any]) ?? reply
                enabled = obj["enabled"] as? Bool ?? false
                pending = obj["pendingCount"] as? Int ?? 0
            }
        }
    }
}
