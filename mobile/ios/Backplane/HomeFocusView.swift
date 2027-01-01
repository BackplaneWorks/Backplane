import SwiftUI

/// Redesigned Executive Focus (Chief of Staff) screen built on DesignKit:
/// - No grey outlined boxes-in-boxes: Kit.ground + .kitCard() + Kit.well for staged previews.
/// - All touch targets >= 44 pt (fixes the 30 pt DButton(compact: true) buttons in DataFocusView).
/// - What needs action (Decisions) sits immediately under the Brief; secondary actions stay discoverable
///   with clean hierarchy and full accessibility identifiers.
struct HomeFocusView: View {
    let client: DataClient

    @Environment(\.dynamicTypeSize) private var typeSize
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
    @State private var actionTick = 0
    @State private var errorTick = 0

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Kit.Space.large) {
                    if let err = errorMessage, !err.isEmpty {
                        errorBanner(err)
                    }

                    guardrailLine

                    briefCard
                        .id("brief")

                    decisionsSection
                        .id("decisions")

                    pillarsSection
                        .id("pillars")

                    radarSection
                        .id("radar")
                }
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.medium)
            }
            .background(Kit.ground)
            .navigationTitle(Tr.t("Executive Focus"))
            .navigationBarTitleDisplayMode(.large)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    KitIconButton(symbol: "arrow.clockwise", label: Tr.t("Refresh"), tint: Kit.ink) {
                        Task { await reload() }
                    }
                    .accessibilityIdentifier("focus.refresh")
                }
            }
            .kitHaptic(.sent, trigger: actionTick)
            .kitHaptic(.failed, trigger: errorTick)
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

    private func errorBanner(_ message: String) -> some View {
        HStack(alignment: .top, spacing: Kit.Space.small) {
            Image(systemName: KitStatus.failed.symbol)
                .foregroundStyle(Kit.bad)
                .accessibilityHidden(true)
            Text(verbatim: message)
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.bad)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .kitCard(padding: Kit.Space.medium, corner: Kit.Corner.inner)
        .accessibilityIdentifier("focus.error")
    }

    private var guardrailLine: some View {
        VStack(alignment: .leading, spacing: Kit.Space.tight) {
            Text(Tr.t("Chief of Staff"))
                .font(Kit.TypeRole.meta.weight(.semibold))
                .foregroundStyle(Kit.accent)
            Text(Tr.t(soloCalendar
                      ? "Guardrails: emails & external invites staged · solo blocks on"
                      : "Guardrails: emails & external invites staged"))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var briefCard: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            Picker("", selection: $briefTab) {
                Text(Tr.t("Morning Brief")).tag("morning")
                Text(Tr.t("EOD Sweep")).tag("eod")
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("focus.brief.picker")

            if briefTab == "morning" {
                morningBriefSection
            } else {
                eodSweepSection
            }
        }
        .kitCard()
    }

    @ViewBuilder
    private var morningBriefSection: some View {
        if let mb = morningBrief {
            let summary = mb["summary"] as? String ?? ""
            let movers = mb["topMovers"] as? [[String: Any]] ?? []
            if !summary.isEmpty {
                Text(verbatim: summary)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(movers.enumerated()), id: \.offset) { idx, m in
                let kindStr = m["kind"] as? String ?? ""
                let detailStr = m["detail"] as? String ?? ""
                let titleStr = m["title"] as? String ?? ""
                let pillarStr = m["pillarTitle"] as? String ?? ""
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    if typeSize.isAccessibilitySize {
                        Text(verbatim: String(format: "%02d · %@", idx + 1, kindStr))
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .monospacedDigit()
                            .foregroundStyle(Kit.accent)
                        if !detailStr.isEmpty {
                            Text(verbatim: detailStr)
                                .font(Kit.TypeRole.meta)
                                .foregroundStyle(Kit.secondary)
                        }
                    } else {
                        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                            Text(verbatim: String(format: "%02d · %@", idx + 1, kindStr))
                                .font(Kit.TypeRole.meta.weight(.semibold))
                                .monospacedDigit()
                                .foregroundStyle(Kit.accent)
                            Spacer(minLength: Kit.Space.small)
                            if !detailStr.isEmpty {
                                Text(verbatim: detailStr)
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.secondary)
                                    .lineLimit(1)
                            }
                        }
                    }
                    Text(verbatim: titleStr)
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    if !pillarStr.isEmpty {
                        Text(verbatim: pillarStr)
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                    }
                }
                .padding(Kit.Space.medium)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            }
        } else {
            Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
        }
    }

    @ViewBuilder
    private var eodSweepSection: some View {
        if let eod = eodSweep {
            let briefId = eod["id"] as? String ?? ""
            let summary = eod["summary"] as? String ?? ""
            let shipped = eod["shipped"] as? [[String: Any]] ?? []
            let proposals = eod["overnightProposals"] as? [[String: Any]] ?? []
            if !summary.isEmpty {
                Text(verbatim: summary)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !shipped.isEmpty {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    ForEach(Array(shipped.enumerated()), id: \.offset) { _, s in
                        let proj = s["project"] as? String ?? ""
                        let ttl = s["title"] as? String ?? ""
                        let line = proj.isEmpty ? ttl : "\(proj) · \(ttl)"
                        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                            Image(systemName: KitStatus.done.symbol)
                                .font(Kit.TypeRole.meta)
                                .foregroundStyle(Kit.good)
                                .accessibilityHidden(true)
                            Text(verbatim: line)
                                .font(Kit.TypeRole.detail.weight(.medium))
                                .foregroundStyle(Kit.ink)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(Kit.Space.small + Kit.Space.hair)
                        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                    }
                }
            }
            ForEach(Array(proposals.enumerated()), id: \.offset) { _, pr in
                overnightCard(briefId: briefId, pr: pr)
            }
        } else {
            Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."))
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.secondary)
        }
    }

    private func overnightCard(briefId: String, pr: [String: Any]) -> some View {
        let pid = pr["id"] as? String ?? ""
        let launched = pr["launchedThreadId"] as? String ?? ""
        let titleStr = pr["title"] as? String ?? ""
        let promptStr = pr["prompt"] as? String ?? ""
        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                Text(verbatim: titleStr)
                    .font(Kit.TypeRole.rowStrong)
                    .foregroundStyle(Kit.ink)
                    .fixedSize(horizontal: false, vertical: true)
                if !promptStr.isEmpty {
                    Text(verbatim: promptStr)
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !launched.isEmpty {
                KitStatusLabel(status: .done, word: Tr.t("Running overnight"))
            } else {
                Button(Tr.t("Run overnight")) {
                    Task { await runAction("focus.overnight.launch", ["briefId": briefId, "proposalId": pid]) }
                }
                .buttonStyle(KitButton(kind: .filled, wide: true))
                .accessibilityIdentifier("focus.overnight." + pid + ".launch")
            }
        }
        .padding(Kit.Space.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
    }

    private var decisionsSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t("DECISIONS WAITING ON YOU").capitalized, count: decisions.count)

            if decisions.isEmpty {
                Text(Tr.t("Clear queue. No decisions waiting on your sign-off."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                ForEach(Array(decisions.enumerated()), id: \.offset) { _, d in
                    decisionCard(d)
                }
            }
        }
    }

    private func decisionCard(_ d: [String: Any]) -> some View {
        let did = d["id"] as? String ?? ""
        let urgency = d["urgency"] as? String ?? "normal"
        let kindStr = d["kindLabel"] as? String ?? ""
        let dueStr = d["dueLabel"] as? String ?? ""
        let titleStr = d["title"] as? String ?? ""
        let contextStr = d["context"] as? String ?? ""
        let guardrail = d["guardrailNote"] as? String ?? ""
        let parts = stagedPreviewParts(d["stagedAction"] as? [String: Any])
        let urgent = urgency == "overdue" || urgency == "urgent"

        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    if !kindStr.isEmpty {
                        Text(verbatim: kindStr)
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .foregroundStyle(Kit.accent)
                    }
                    if !dueStr.isEmpty {
                        KitStatusLabel(status: urgent ? .needs : .waiting, word: dueStr)
                    }
                }
            } else {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    if !kindStr.isEmpty {
                        Text(verbatim: kindStr)
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .foregroundStyle(Kit.accent)
                    }
                    Spacer(minLength: Kit.Space.small)
                    if !dueStr.isEmpty {
                        KitStatusLabel(status: urgent ? .needs : .waiting, word: dueStr)
                    }
                }
            }

            Text(verbatim: titleStr)
                .font(Kit.TypeRole.title)
                .foregroundStyle(Kit.ink)
                .fixedSize(horizontal: false, vertical: true)

            if !contextStr.isEmpty {
                mdText(contextStr)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .tint(Kit.accent)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if !parts.head.isEmpty {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    mdText(parts.head)
                        .font(Kit.TypeRole.meta.weight(.semibold))
                        .foregroundStyle(Kit.ink)
                        .tint(Kit.accent)
                    if !parts.prose.isEmpty {
                        Text(verbatim: parts.prose)
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(Kit.Space.medium)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            }

            if !guardrail.isEmpty {
                Text(verbatim: guardrail)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            McpFlow(spacing: Kit.Space.small, align: .leading) {
                Button(Tr.t("Approve")) {
                    Task { await runAction("focus.decision.act", ["id": did, "action": "approve"]) }
                }
                .buttonStyle(.kitFilled)
                .accessibilityIdentifier("focus.decision." + did + ".approve")

                Button(Tr.t("Delegate")) {
                    Task { await runAction("focus.decision.act", ["id": did, "action": "delegate"]) }
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier("focus.decision." + did + ".delegate")

                Button(Tr.t("Snooze")) {
                    Task { await runAction("focus.decision.act", ["id": did, "action": "snooze"]) }
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier("focus.decision." + did + ".snooze")

                Button(Tr.t("Drop")) {
                    Task { await runAction("focus.decision.act", ["id": did, "action": "drop"]) }
                }
                .buttonStyle(KitButton(kind: .tinted, destructive: true))
                .accessibilityIdentifier("focus.decision." + did + ".drop")
            }
        }
        .kitCard()
    }

    private var pillarsSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t("NORTH STAR · FOCUS PILLARS").capitalized, count: pillars.count)

            if pillars.isEmpty {
                Text(Tr.t("Ask your Uberbot to set your 3–5 Focus Pillars."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(pillars.enumerated()), id: \.offset) { idx, p in
                        let openD = p["openDecisions"] as? Int ?? 0
                        VStack(alignment: .leading, spacing: Kit.Space.tight) {
                            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                                Text(verbatim: String(format: "%02d", idx + 1))
                                    .font(Kit.TypeRole.meta.weight(.semibold))
                                    .monospacedDigit()
                                    .foregroundStyle(Kit.accent)
                                Spacer(minLength: Kit.Space.small)
                                if openD > 0 {
                                    KitStatusLabel(status: .waiting, word: "\(openD) \(Tr.t("Waiting"))")
                                }
                            }
                            Text(verbatim: p["title"] as? String ?? "")
                                .font(Kit.TypeRole.rowStrong)
                                .foregroundStyle(Kit.ink)
                                .fixedSize(horizontal: false, vertical: true)
                            let detailStr = p["detail"] as? String ?? ""
                            if !detailStr.isEmpty {
                                Text(verbatim: detailStr)
                                    .font(Kit.TypeRole.detail)
                                    .foregroundStyle(Kit.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(.vertical, Kit.Space.medium)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if idx + 1 < pillars.count {
                            Rectangle().fill(Kit.hairline).frame(height: 0.5)
                        }
                    }
                }
                .kitCard(padding: Kit.Space.gutter)
            }
        }
    }

    private var radarSection: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t("DRIFTING & PENDING RADAR").capitalized, count: radar.count)

            if radar.isEmpty {
                Text(Tr.t("Nothing drifting. Commitments and active projects are on track."))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .kitCard()
            } else {
                ForEach(Array(radar.enumerated()), id: \.offset) { _, r in
                    radarCard(r)
                }
            }
        }
    }

    private func radarCard(_ r: [String: Any]) -> some View {
        let rid = r["id"] as? String ?? ""
        let src = r["source"] as? String ?? "commitment"
        let titleStr = r["title"] as? String ?? ""
        let reasonStr = r["reason"] as? String ?? ""
        let contextStr = r["context"] as? String ?? ""
        let isIdle = reasonStr.hasPrefix("Idle")

        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    Text(verbatim: titleStr)
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                    if !reasonStr.isEmpty {
                        KitStatusLabel(status: .waiting, word: reasonStr)
                    }
                }
            } else {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    Text(verbatim: titleStr)
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if !reasonStr.isEmpty {
                        KitStatusLabel(status: .waiting, word: reasonStr)
                    }
                }
            }

            if !contextStr.isEmpty {
                mdText(contextStr)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .tint(Kit.accent)
                    .fixedSize(horizontal: false, vertical: true)
            }

            McpFlow(spacing: Kit.Space.small, align: .leading) {
                if isIdle {
                    Button(Tr.t("Delegate")) {
                        Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "delegate"]) }
                    }
                    .buttonStyle(.kitFilled)
                    .accessibilityIdentifier("focus.radar." + rid + ".delegate")

                    Button(Tr.t("Resume")) {
                        Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "resume"]) }
                    }
                    .buttonStyle(.kitTinted)
                    .accessibilityIdentifier("focus.radar." + rid + ".resume")
                } else {
                    Button(Tr.t("Resume")) {
                        Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "resume"]) }
                    }
                    .buttonStyle(.kitFilled)
                    .accessibilityIdentifier("focus.radar." + rid + ".resume")

                    Button(Tr.t("Delegate")) {
                        Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "delegate"]) }
                    }
                    .buttonStyle(.kitTinted)
                    .accessibilityIdentifier("focus.radar." + rid + ".delegate")
                }

                Button(Tr.t("Park")) {
                    Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "park"]) }
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier("focus.radar." + rid + ".park")

                Button(Tr.t("Archive")) {
                    Task { await runAction("focus.radar.act", ["id": rid, "source": src, "action": "archive"]) }
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier("focus.radar." + rid + ".archive")
            }
        }
        .kitCard()
    }

    private func mdText(_ raw: String) -> Text {
        if let attr = try? AttributedString(markdown: raw, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)) {
            return Text(attr)
        }
        return Text(verbatim: raw)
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

    private func reload() async {
        await callAndApply("focus.get", [:])
    }

    private func runAction(_ method: String, _ params: [String: Any]) async {
        let ok = await callAndApply(method, params)
        if ok { actionTick += 1 } else { errorTick += 1 }
    }

    @discardableResult
    private func callAndApply(_ method: String, _ params: [String: Any]) async -> Bool {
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
            return true
        } catch {
            errorMessage = error.localizedDescription
            return false
        }
    }
}
