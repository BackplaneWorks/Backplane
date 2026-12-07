import SwiftUI

private enum FocusJSONValue: Decodable {
    case object([String: FocusJSONValue])
    case array([FocusJSONValue])
    case string(String)
    case int(Int)
    case double(Double)
    case bool(Bool)
    case null

    init(from decoder: Decoder) throws {
        if let c = try? decoder.container(keyedBy: CodingKeys.self) {
            var out: [String: FocusJSONValue] = [:]
            for k in c.allKeys { out[k.stringValue] = (try? c.decode(FocusJSONValue.self, forKey: k)) ?? .null }
            self = .object(out)
        } else if var c = try? decoder.unkeyedContainer() {
            var out: [FocusJSONValue] = []
            while !c.isAtEnd { out.append((try? c.decode(FocusJSONValue.self)) ?? .null) }
            self = .array(out)
        } else if let c = try? decoder.singleValueContainer() {
            if c.decodeNil() { self = .null }
            else if let b = try? c.decode(Bool.self) { self = .bool(b) }
            else if let i = try? c.decode(Int.self) { self = .int(i) }
            else if let d = try? c.decode(Double.self) { self = .double(d) }
            else if let s = try? c.decode(String.self) { self = .string(s) }
            else { self = .null }
        } else {
            self = .null
        }
    }

    var anyValue: Any {
        switch self {
        case .object(let d): return d.mapValues(\.anyValue)
        case .array(let a): return a.map(\.anyValue)
        case .string(let s): return s
        case .int(let i): return i
        case .double(let d): return d
        case .bool(let b): return b
        case .null: return NSNull()
        }
    }

    var dict: [String: Any] {
        (anyValue as? [String: Any]) ?? [:]
    }

    private struct CodingKeys: CodingKey {
        var stringValue: String
        init?(stringValue: String) { self.stringValue = stringValue }
        var intValue: Int? { nil }
        init?(intValue: Int) { nil }
    }
}

/// Executive Focus & Chief-of-Staff screen for iOS (opt-in Uberbot extension; hidden when OFF).
/// Driven 100% by the hub's `focus.*` RPCs — zero hardcoded UI data.
struct DataFocusView: View {
    let client: DataClient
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
        ScrollViewReader { proxy in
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

                // Header & Guardrail summary (single brief selector lives inside briefCard — no duplicate pills)
                HStack(spacing: 8) {
                    Text(Tr.t("Chief of Staff"))
                        .dmono(11, bold: true)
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
                    Spacer()
                    Button {
                        Task { await reload() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }

                // Brief & Overnight Handoff strip
                briefCard
                    .id("brief")

                // Zone 1: North Star / Focus Pillars
                pillarsSection
                    .id("pillars")

                // Zone 2: Decisions Waiting on You (1-tap Decision Cards)
                decisionsSection
                    .id("decisions")

                // Zone 3: Drifting & Pending Radar
                radarSection
                    .id("radar")
            }
            .padding(16)
        }
        .background(BackplaneDesign.background.ignoresSafeArea())
        .navigationTitle(Tr.t("Executive Focus"))
        .task {
            #if DEBUG
            let mode = ProcessInfo.processInfo.environment["BACKPLANE_FOCUS_SCROLL"] ?? ""
            if mode == "eod" { briefTab = "eod" }
            #endif
            await reload()
            #if DEBUG
            let scrollTarget = ProcessInfo.processInfo.environment["BACKPLANE_FOCUS_SCROLL"] ?? ""
            if scrollTarget == "decisions" || scrollTarget == "radar" {
                try? await Task.sleep(for: .milliseconds(350))
                proxy.scrollTo(scrollTarget, anchor: .top)
            }
            #endif
        }
        }
    }

    @ViewBuilder private var briefCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("", selection: $briefTab) {
                Text(Tr.t("Morning Brief")).tag("morning")
                Text(Tr.t("EOD Sweep")).tag("eod")
            }
            .pickerStyle(.segmented)

            if briefTab == "morning" {
                morningBriefSection
            } else {
                eodSweepSection
            }
        }
        .padding(14)
        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder private var morningBriefSection: some View {
        if let mb = morningBrief {
            let summary = mb["summary"] as? String ?? ""
            let movers = mb["topMovers"] as? [[String: Any]] ?? []
            Text(summary)
                .dui(14)
                .foregroundStyle(BackplaneDesign.text)
            ForEach(Array(movers.enumerated()), id: \.offset) { idx, m in
                let kindStr = m["kind"] as? String ?? ""
                let detailStr = m["detail"] as? String ?? ""
                let titleStr = m["title"] as? String ?? ""
                let pillarStr = m["pillarTitle"] as? String ?? ""
                VStack(alignment: .leading, spacing: 3) {
                    HStack {
                        Text("0\(idx + 1) · \(kindStr)")
                            .dmono(10, bold: true)
                            .foregroundStyle(BackplaneDesign.accent)
                        Spacer()
                        if !detailStr.isEmpty {
                            Text(detailStr)
                                .dmono(10)
                                .foregroundStyle(BackplaneDesign.dim)
                        }
                    }
                    Text(titleStr)
                        .dui(14, weight: .medium)
                        .foregroundStyle(BackplaneDesign.text)
                    if !pillarStr.isEmpty {
                        Text(pillarStr)
                            .dui(11)
                            .foregroundStyle(BackplaneDesign.dim)
                    }
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: 10))
            }
        } else {
            Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."))
                .dui(13)
                .foregroundStyle(BackplaneDesign.dim)
        }
    }

    @ViewBuilder private var eodSweepSection: some View {
        if let eod = eodSweep {
            let briefId = eod["id"] as? String ?? ""
            let summary = eod["summary"] as? String ?? ""
            let shipped = eod["shipped"] as? [[String: Any]] ?? []
            let proposals = eod["overnightProposals"] as? [[String: Any]] ?? []
            Text(summary)
                .dui(14)
                .foregroundStyle(BackplaneDesign.text)
            if !shipped.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(shipped.enumerated()), id: \.offset) { _, s in
                        let proj = s["project"] as? String ?? ""
                        let ttl = s["title"] as? String ?? ""
                        let label = proj.isEmpty ? ttl : "\(proj) · \(ttl)"
                        Text(label)
                            .dui(12, weight: .medium)
                            .foregroundStyle(BackplaneDesign.ok)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: 8))
                    }
                }
            }
            ForEach(Array(proposals.enumerated()), id: \.offset) { _, pr in
                overnightRow(briefId: briefId, pr: pr)
            }
        } else {
            Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."))
                .dui(13)
                .foregroundStyle(BackplaneDesign.dim)
        }
    }

    @ViewBuilder private func overnightRow(briefId: String, pr: [String: Any]) -> some View {
        let pid = pr["id"] as? String ?? ""
        let launched = pr["launchedThreadId"] as? String ?? ""
        let titleStr = pr["title"] as? String ?? ""
        let promptStr = pr["prompt"] as? String ?? ""
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(titleStr)
                    .dui(14, weight: .medium)
                    .foregroundStyle(BackplaneDesign.text)
                Text(promptStr)
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .lineLimit(2)
            }
            Spacer()
            if !launched.isEmpty {
                Text(Tr.t("Running overnight"))
                    .dmono(11, bold: true)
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
        .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: 10))
    }

    @ViewBuilder private var pillarsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Tr.t("NORTH STAR · FOCUS PILLARS"))
                    .dmono(11, bold: true)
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
                                .dmono(11, bold: true)
                                .foregroundStyle(BackplaneDesign.accent)
                            Spacer()
                            let openD = p["openDecisions"] as? Int ?? 0
                            if openD > 0 {
                                Text("\(openD) \(Tr.t("Waiting").lowercased())")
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

    private func mdText(_ raw: String) -> Text {
        if let attr = try? AttributedString(markdown: raw, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)) {
            return Text(attr)
        }
        return Text(raw)
    }

    private func stagedPreviewParts(_ staged: [String: Any]?) -> (head: String, prose: String) {
        guard let staged else { return ("", "") }
        let ty = staged["type"] as? String ?? ""
        switch ty {
        case "email_draft", "email_send":
            let toArr = (staged["to"] as? [String])?.joined(separator: ", ") ?? ""
            let to = toArr.isEmpty ? (staged["to"] as? String ?? "") : toArr
            let subj = staged["subject"] as? String ?? ""
            let body = (staged["body"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let head = (!to.isEmpty && !subj.isEmpty) ? "Draft to \(to) · \(subj)" : (subj.isEmpty ? "" : "Email draft · \(subj)")
            return (head, String(body.prefix(180)))
        case "calendar_invite", "calendar_create":
            let sum = staged["summary"] as? String ?? ""
            let when = (staged["when"] as? String) ?? (staged["start"] as? String ?? "")
            let att = (staged["attendees"] as? [String]) ?? []
            if sum.isEmpty { return ("", "") }
            let head = when.isEmpty ? "Invite: \(sum) (\(att.count))" : "Invite: \(sum) · \(when)"
            let guests = att.isEmpty ? "" : "Guests: \(att.joined(separator: ", "))"
            return (head, guests)
        case "fab_release":
            let oid = staged["order_id"] as? String ?? ""
            let note = (staged["summary"] as? String) ?? (staged["note"] as? String ?? "")
            return ([oid.isEmpty ? "" : "Release \(oid)", note].filter { !$0.isEmpty }.joined(separator: " · "), "")
        case "approve_pr":
            return ((staged["note"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (staged["url"] as? String ?? ""), "")
        default:
            return ("", "")
        }
    }

    @ViewBuilder private var decisionsSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(Tr.t("DECISIONS WAITING ON YOU"))
                    .dmono(11, bold: true)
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
                                .dmono(10, bold: true)
                                .foregroundStyle(BackplaneDesign.accent)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 5))
                            Spacer()
                            Text(d["dueLabel"] as? String ?? "")
                                .dmono(11, bold: true)
                                .foregroundStyle(urgency == "overdue" || urgency == "urgent" ? BackplaneDesign.bad : BackplaneDesign.warn)
                        }
                        Text(d["title"] as? String ?? "")
                            .dui(15, weight: .semibold)
                            .foregroundStyle(BackplaneDesign.text)
                        mdText(d["context"] as? String ?? "")
                            .dui(13)
                            .foregroundStyle(BackplaneDesign.dim)
                            .tint(BackplaneDesign.accent)
                            .fixedSize(horizontal: false, vertical: true)
                        let parts = stagedPreviewParts(d["stagedAction"] as? [String: Any])
                        if !parts.head.isEmpty {
                            VStack(alignment: .leading, spacing: 5) {
                                mdText(parts.head)
                                    .dmono(11)
                                    .foregroundStyle(BackplaneDesign.text)
                                    .tint(BackplaneDesign.accent)
                                if !parts.prose.isEmpty {
                                    Text(parts.prose)
                                        .dui(13)
                                        .foregroundStyle(BackplaneDesign.text)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(BackplaneDesign.background, in: RoundedRectangle(cornerRadius: 8))
                        }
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
                    .dmono(11, bold: true)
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
                        mdText(r["context"] as? String ?? "")
                            .dui(12)
                            .foregroundStyle(BackplaneDesign.dim)
                            .tint(BackplaneDesign.accent)
                            .fixedSize(horizontal: false, vertical: true)
                        let reasonStr = r["reason"] as? String ?? ""
                        let isIdle = reasonStr.hasPrefix("Idle")
                        HStack(spacing: 8) {
                            if isIdle {
                                Button(Tr.t("Delegate")) {
                                    Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "delegate"]) }
                                }.buttonStyle(.borderedProminent).controlSize(.small)
                                Button(Tr.t("Resume")) {
                                    Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "resume"]) }
                                }.buttonStyle(.borderless).controlSize(.small)
                            } else {
                                Button(Tr.t("Resume")) {
                                    Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "resume"]) }
                                }.buttonStyle(.borderedProminent).controlSize(.small)
                                Button(Tr.t("Delegate")) {
                                    Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "delegate"]) }
                                }.buttonStyle(.borderless).controlSize(.small)
                            }
                            Button(Tr.t("Park")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "park"]) }
                            }.buttonStyle(.borderless).controlSize(.small)
                            Button(Tr.t("Archive")) {
                                Task { await callAndApply("focus.radar.act", ["id": rid, "source": src, "action": "archive"]) }
                            }.buttonStyle(.borderless).controlSize(.small)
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
            let raw: FocusJSONValue = try await client.call(method, params)
            let reply = raw.dict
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
    let client: DataClient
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
        if let raw: FocusJSONValue = try? await client.call("focus.get", [:]) {
            let reply = raw.dict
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
        _ = try? await client.call("focus.setting.set", ["key": key, "value": value], as: FocusJSONValue.self)
        await load()
    }
}

/// Opt-in Home entry banner for Executive Focus (renders zero chrome when focus.enabled is OFF).
struct DataFocusHomeEntry: View {
    let client: DataClient
    let onOpen: () -> Void
    @State private var enabled = false
    @State private var pending = 0

    var body: some View {
        Group {
            if enabled {
                Button(action: onOpen) {
                    HStack(spacing: 10) {
                        Image(systemName: "safari")
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(BackplaneDesign.accent)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Tr.t("Executive Focus"))
                                .dui(14, weight: .semibold)
                                .foregroundStyle(BackplaneDesign.text)
                            Text(Tr.t("Chief of Staff"))
                                .dui(12)
                                .foregroundStyle(BackplaneDesign.dim)
                        }
                        Spacer()
                        if pending > 0 {
                            Text("\(pending) \(Tr.t("Waiting").lowercased())")
                                .dmono(11, bold: true)
                                .foregroundStyle(BackplaneDesign.onAccent)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(BackplaneDesign.accent, in: Capsule())
                        }
                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(BackplaneDesign.dim)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(BackplaneDesign.accent.opacity(0.45), lineWidth: 1))
                }
                .buttonStyle(.plain)
                .padding(.horizontal, 14)
                .padding(.top, 8)
                .accessibilityIdentifier("data.home.focus")
            } else {
                Color.clear.frame(height: 0)
            }
        }
        .task(id: client.conn) {
            await fetchStatus()
        }
        .onAppear {
            Task { await fetchStatus() }
        }
    }

    private func fetchStatus() async {
        guard client.conn == .online else { return }
        if let raw: FocusJSONValue = try? await client.call("focus.get", [:]) {
            let reply = raw.dict
            let obj = (reply["result"] as? [String: Any]) ?? reply
            enabled = obj["enabled"] as? Bool ?? false
            pending = obj["pendingCount"] as? Int ?? 0
        }
    }
}

/// Opt-in Home toolbar button for Executive Focus (renders nothing when focus.enabled is OFF).
struct DataFocusToolbarButton: View {
    let client: DataClient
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
                                .dmono(10, bold: true)
                                .foregroundStyle(BackplaneDesign.onAccent)
                                .padding(.horizontal, 4)
                                .padding(.vertical, 1)
                                .background(BackplaneDesign.accent, in: Capsule())
                        }
                    }
                }
                .accessibilityLabel(Tr.t("Executive Focus"))
                .accessibilityIdentifier("data.home.focus")
            } else {
                Color.clear.frame(width: 0, height: 0)
            }
        }
        .task(id: client.conn) {
            await fetchStatus()
        }
        .onAppear {
            Task { await fetchStatus() }
        }
    }

    private func fetchStatus() async {
        guard client.conn == .online else { return }
        if let raw: FocusJSONValue = try? await client.call("focus.get", [:]) {
            let reply = raw.dict
            let obj = (reply["result"] as? [String: Any]) ?? reply
            enabled = obj["enabled"] as? Bool ?? false
            pending = obj["pendingCount"] as? Int ?? 0
        }
    }
}
