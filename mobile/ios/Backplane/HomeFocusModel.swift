import Foundation

// Pure Foundation models and parsers for Executive Focus (HomeFocusView.swift).
// No SwiftUI or UIKit imports: HomeFocusModelTests compiles this file alone.

struct HomeFocusPillar: Equatable, Identifiable {
    let id: String
    let index: Int
    let title: String
    let detail: String
    let openDecisions: Int
}

struct HomeFocusStagedPreview: Equatable {
    let head: String
    let prose: String
    let symbol: String

    var isEmpty: Bool { head.isEmpty && prose.isEmpty }
}

struct HomeFocusDecision: Equatable, Identifiable {
    let id: String
    let urgency: String
    let kindLabel: String
    let dueLabel: String
    let title: String
    let context: String
    let guardrailNote: String
    let staged: HomeFocusStagedPreview?

    var isUrgent: Bool { urgency == "overdue" || urgency == "urgent" }
}

struct HomeFocusRadarItem: Equatable, Identifiable {
    let id: String
    let source: String
    let title: String
    let reason: String
    let context: String

    var isIdle: Bool { reason.hasPrefix("Idle") }
    var primaryAction: String { isIdle ? "delegate" : "resume" }
    var secondaryAction: String { isIdle ? "resume" : "delegate" }
}

struct HomeFocusMover: Equatable, Identifiable {
    let id: String
    let index: Int
    let kind: String
    let detail: String
    let title: String
    let pillarTitle: String
}

struct HomeFocusMorningBrief: Equatable {
    let summary: String
    let topMovers: [HomeFocusMover]
}

struct HomeFocusShippedItem: Equatable, Identifiable {
    let id: String
    let project: String
    let title: String

    var displayLabel: String { project.isEmpty ? title : "\(project) · \(title)" }
}

struct HomeFocusOvernightProposal: Equatable, Identifiable {
    let id: String
    let launchedThreadId: String
    let title: String
    let prompt: String

    var isLaunched: Bool { !launchedThreadId.isEmpty }
}

struct HomeFocusEodSweep: Equatable {
    let id: String
    let summary: String
    let shipped: [HomeFocusShippedItem]
    let overnightProposals: [HomeFocusOvernightProposal]
}

struct HomeFocusSnapshot: Equatable {
    var enabled: Bool = false
    var soloCalendar: Bool = false
    var rhythm: String = "adaptive"
    var pendingCount: Int = 0
    var pillars: [HomeFocusPillar] = []
    var decisions: [HomeFocusDecision] = []
    var radar: [HomeFocusRadarItem] = []
    var morningBrief: HomeFocusMorningBrief? = nil
    var eodSweep: HomeFocusEodSweep? = nil

    static func parse(reply: [String: Any]) -> HomeFocusSnapshot {
        let obj = (reply["result"] as? [String: Any]) ?? reply
        let enabled = obj["enabled"] as? Bool ?? false
        let soloCalendar = obj["soloCalendar"] as? Bool ?? false
        let rhythm = (obj["rhythm"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "adaptive"
        let pendingCount = obj["pendingCount"] as? Int ?? 0

        let rawPillars = obj["pillars"] as? [[String: Any]] ?? []
        let pillars = rawPillars.enumerated().map { idx, p in
            HomeFocusPillar(
                id: (p["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "pillar-\(idx)",
                index: idx + 1,
                title: p["title"] as? String ?? "",
                detail: p["detail"] as? String ?? "",
                openDecisions: p["openDecisions"] as? Int ?? 0
            )
        }

        let rawDecisions = obj["decisions"] as? [[String: Any]] ?? []
        let decisions = rawDecisions.enumerated().map { idx, d in
            let staged = parseStagedPreview(d["stagedAction"] as? [String: Any])
            return HomeFocusDecision(
                id: (d["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "decision-\(idx)",
                urgency: d["urgency"] as? String ?? "normal",
                kindLabel: d["kindLabel"] as? String ?? "",
                dueLabel: d["dueLabel"] as? String ?? "",
                title: d["title"] as? String ?? "",
                context: d["context"] as? String ?? "",
                guardrailNote: d["guardrailNote"] as? String ?? "",
                staged: staged?.isEmpty == false ? staged : nil
            )
        }

        let rawRadar = obj["radar"] as? [[String: Any]] ?? []
        let radar = rawRadar.enumerated().map { idx, r in
            HomeFocusRadarItem(
                id: (r["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "radar-\(idx)",
                source: (r["source"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "commitment",
                title: r["title"] as? String ?? "",
                reason: r["reason"] as? String ?? "",
                context: r["context"] as? String ?? ""
            )
        }

        let morningBrief = parseMorningBrief(obj["morningBrief"] as? [String: Any])
        let eodSweep = parseEodSweep(obj["eodSweep"] as? [String: Any])

        return HomeFocusSnapshot(
            enabled: enabled,
            soloCalendar: soloCalendar,
            rhythm: rhythm,
            pendingCount: pendingCount,
            pillars: pillars,
            decisions: decisions,
            radar: radar,
            morningBrief: morningBrief,
            eodSweep: eodSweep
        )
    }

    static func parse(jsonData: Data) -> HomeFocusSnapshot? {
        guard let raw = try? JSONSerialization.jsonObject(with: jsonData) as? [String: Any] else { return nil }
        return parse(reply: raw)
    }

    /// Converts legacy ALL-CAPS catalog headings to sentence case for Latin scripts while leaving CJK/mixed-case text untouched.
    static func sectionHeading(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed == trimmed.uppercased(), trimmed != trimmed.lowercased() else { return trimmed }
        let lower = trimmed.lowercased()
        guard let first = lower.first else { return lower }
        return String(first).uppercased() + lower.dropFirst()
    }

    static func parseStagedPreview(_ staged: [String: Any]?) -> HomeFocusStagedPreview? {
        guard let staged else { return nil }
        let ty = staged["type"] as? String ?? ""
        switch ty {
        case "email_draft", "email_send":
            let toArr = (staged["to"] as? [String])?.joined(separator: ", ") ?? ""
            let to = toArr.isEmpty ? (staged["to"] as? String ?? "") : toArr
            let subj = staged["subject"] as? String ?? ""
            let body = (staged["body"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let head = (!to.isEmpty && !subj.isEmpty) ? "Draft to \(to) · \(subj)" : (subj.isEmpty ? "" : "Email draft · \(subj)")
            return HomeFocusStagedPreview(head: head, prose: String(body.prefix(180)), symbol: "envelope")
        case "calendar_invite", "calendar_create":
            let sum = staged["summary"] as? String ?? ""
            let when = (staged["when"] as? String) ?? (staged["start"] as? String ?? "")
            let att = (staged["attendees"] as? [String]) ?? []
            if sum.isEmpty { return nil }
            let head = when.isEmpty ? "Invite: \(sum) (\(att.count))" : "Invite: \(sum) · \(when)"
            let guests = att.isEmpty ? "" : "Guests: \(att.joined(separator: ", "))"
            return HomeFocusStagedPreview(head: head, prose: guests, symbol: "calendar")
        case "fab_release":
            let oid = staged["order_id"] as? String ?? ""
            let note = (staged["summary"] as? String) ?? (staged["note"] as? String ?? "")
            let head = [oid.isEmpty ? "" : "Release \(oid)", note].filter { !$0.isEmpty }.joined(separator: " · ")
            return HomeFocusStagedPreview(head: head, prose: "", symbol: "shippingbox")
        case "approve_pr":
            let head = (staged["note"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (staged["url"] as? String ?? "")
            return HomeFocusStagedPreview(head: head, prose: "", symbol: "checkmark.seal")
        default:
            return nil
        }
    }

    private static func parseMorningBrief(_ mb: [String: Any]?) -> HomeFocusMorningBrief? {
        guard let mb else { return nil }
        let summary = mb["summary"] as? String ?? ""
        let rawMovers = mb["topMovers"] as? [[String: Any]] ?? []
        let movers = rawMovers.enumerated().map { idx, m in
            HomeFocusMover(
                id: "mover-\(idx)",
                index: idx + 1,
                kind: m["kind"] as? String ?? "",
                detail: m["detail"] as? String ?? "",
                title: m["title"] as? String ?? "",
                pillarTitle: m["pillarTitle"] as? String ?? ""
            )
        }
        return HomeFocusMorningBrief(summary: summary, topMovers: movers)
    }

    private static func parseEodSweep(_ eod: [String: Any]?) -> HomeFocusEodSweep? {
        guard let eod else { return nil }
        let id = eod["id"] as? String ?? ""
        let summary = eod["summary"] as? String ?? ""
        let rawShipped = eod["shipped"] as? [[String: Any]] ?? []
        let shipped = rawShipped.enumerated().map { idx, s in
            HomeFocusShippedItem(
                id: "shipped-\(idx)",
                project: s["project"] as? String ?? "",
                title: s["title"] as? String ?? ""
            )
        }
        let rawProposals = eod["overnightProposals"] as? [[String: Any]] ?? []
        let proposals = rawProposals.enumerated().map { idx, pr in
            HomeFocusOvernightProposal(
                id: (pr["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "proposal-\(idx)",
                launchedThreadId: pr["launchedThreadId"] as? String ?? "",
                title: pr["title"] as? String ?? "",
                prompt: pr["prompt"] as? String ?? ""
            )
        }
        return HomeFocusEodSweep(id: id, summary: summary, shipped: shipped, overnightProposals: proposals)
    }
}
