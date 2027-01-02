import Foundation

// Canonical Enterprise area state, `"Not allowed by <org>"` copy, and Team / Libraries / Orders /
// Agent Home data models for iOS, driven by the hub's `enterprise` RPC (`<area>.<verb>`).
//
// Foundation-only types live in `EnterpriseTeamModel` so `Tests/EnterpriseTeamTests.swift` can
// compile and verify them standalone with `-DENTERPRISE_TEAM_MODEL_ONLY`, matching desktop's
// `native/gpui/src/screens/enterprise_state.rs` word for word.
enum EnterpriseTeamModel {
    enum AreaState: String, Equatable {
        case ok
        case signedOut = "signed_out"
        case offline
        case notAllowed = "not_allowed"
        case notOffered = "not_offered"
        case error

        static func parse(_ raw: String?) -> AreaState {
            switch raw {
            case "ok": .ok
            case "signed_out": .signedOut
            case "offline": .offline
            case "not_allowed": .notAllowed
            case "not_offered": .notOffered
            default: .error
            }
        }
    }

    /// Arbitrary JSON value decoded via `JSONDecoder` (used by `DataClient.call`) and bridged to Foundation.
    enum JSONValue: Decodable, Equatable {
        case object([String: JSONValue])
        case array([JSONValue])
        case string(String)
        case int(Int64)
        case double(Double)
        case bool(Bool)
        case null

        init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if c.decodeNil() { self = .null }
            else if let b = try? c.decode(Bool.self) { self = .bool(b) }
            else if let i = try? c.decode(Int64.self) { self = .int(i) }
            else if let d = try? c.decode(Double.self) { self = .double(d) }
            else if let s = try? c.decode(String.self) { self = .string(s) }
            else if let a = try? c.decode([JSONValue].self) { self = .array(a) }
            else if let o = try? c.decode([String: JSONValue].self) { self = .object(o) }
            else { self = .null }
        }

        var foundationValue: Any {
            switch self {
            case .object(let o): o.mapValues(\.foundationValue)
            case .array(let a): a.map(\.foundationValue)
            case .string(let s): s
            case .int(let i): NSNumber(value: i)
            case .double(let d): NSNumber(value: d)
            case .bool(let b): b
            case .null: NSNull()
            }
        }
    }

    struct RawAreaReply: Decodable {
        let op: String?
        let org: String?
        let state: String?
        let message: String?
        let fetched_at: UInt64?
        let http: Int?
        let data: JSONValue?

        func toAnswer() -> AreaAnswer {
            let rawData = data?.foundationValue
            let payload: Any? = (rawData is NSNull) ? nil : rawData
            return AreaAnswer(
                op: op ?? "",
                org: cleanNoBoat(org ?? ""),
                state: AreaState.parse(state),
                message: cleanNoBoat(message ?? ""),
                fetchedAt: fetched_at ?? 0,
                http: http ?? 0,
                data: payload
            )
        }
    }

    struct AreaAnswer {
        let op: String
        let org: String
        let state: AreaState
        let message: String
        let fetchedAt: UInt64
        let http: Int
        let data: Any?

        init(op: String = "", org: String = "", state: AreaState, message: String, fetchedAt: UInt64, http: Int, data: Any?) {
            self.op = op
            self.org = org
            self.state = state
            self.message = message
            self.fetchedAt = fetchedAt
            self.http = http
            self.data = data
        }

        var hasData: Bool {
            guard let data else { return false }
            return !(data is NSNull)
        }

        static func parse(_ dict: [String: Any]) -> AreaAnswer {
            let op = dict["op"] as? String ?? ""
            let org = cleanNoBoat(dict["org"] as? String ?? "")
            let state = AreaState.parse(dict["state"] as? String)
            let msg = cleanNoBoat(dict["message"] as? String ?? "")
            let fetchedAt = (dict["fetched_at"] as? NSNumber)?.uint64Value ?? 0
            let http = (dict["http"] as? NSNumber)?.intValue ?? 0
            let rawData = dict["data"]
            let data: Any? = (rawData is NSNull) ? nil : rawData
            return AreaAnswer(op: op, org: org, state: state, message: msg, fetchedAt: fetchedAt, http: http, data: data)
        }

        static func parseJSON(_ jsonData: Data) -> AreaAnswer {
            guard let obj = (try? JSONSerialization.jsonObject(with: jsonData)) as? [String: Any] else {
                return AreaAnswer(state: .error, message: "The Enterprise server sent an answer that could not be read.", fetchedAt: 0, http: 0, data: nil)
            }
            return parse(obj)
        }
    }

    struct StateNotice: Equatable {
        let headline: String
        let detail: String
        /// Semantic tone: `"bad"`, `"warn"`, or `"dim"`.
        let tone: String
        let showCached: Bool
        let showSignIn: Bool
        let showRetry: Bool
    }

    static func cleanNoBoat(_ s: String) -> String {
        if s.lowercased().contains("boat") { return "" }
        return s.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func orgLabel(from view: [String: Any]) -> String? {
        let orgObj = view["organization"] as? [String: Any]
        let policyObj = view["policy"] as? [String: Any]
        let candidates: [String?] = [
            view["org_name"] as? String,
            orgObj?["name"] as? String,
            policyObj?["orgName"] as? String,
            view["org"] as? String,
            policyObj?["org"] as? String,
        ]
        for c in candidates {
            if let c {
                let cleaned = cleanNoBoat(c)
                if !cleaned.isEmpty { return cleaned }
            }
        }
        return nil
    }

    /// Canonical `"Not allowed by <org>"` copy matching desktop `enterprise_state.rs`.
    static func notAllowedLine(org: String?, detail: String = "") -> String {
        let orgClean = org.map(cleanNoBoat).flatMap { $0.isEmpty ? nil : $0 }
        let base = orgClean.map { "Not allowed by \($0)" } ?? "Not allowed by your organization"
        let extra = cleanNoBoat(detail)
        let lower = extra.lowercased()
        let isGeneric = lower == "your organization does not allow this for your account."
            || lower == "not allowed by your organization"
            || lower == base.lowercased()
        if extra.isEmpty || isGeneric { return base }
        return "\(base): \(extra)"
    }

    static func formatAge(fetchedAtMs: UInt64, nowMs: UInt64) -> String {
        if fetchedAtMs == 0 || nowMs <= fetchedAtMs { return "just now" }
        let secs = (nowMs - fetchedAtMs) / 1000
        if secs < 60 { return "just now" }
        if secs < 3600 { return "\(secs / 60)m ago" }
        if secs < 86_400 { return "\(secs / 3600)h ago" }
        return "\(secs / 86_400)d ago"
    }

    static func notice(for answer: AreaAnswer, org: String?, nowMs: UInt64) -> StateNotice? {
        switch answer.state {
        case .ok:
            if answer.http == 202 {
                let detail = answer.message.isEmpty
                    ? "This request was accepted and is waiting for organization approval."
                    : answer.message
                return StateNotice(
                    headline: "Waiting for approval",
                    detail: detail,
                    tone: "warn",
                    showCached: answer.hasData,
                    showSignIn: false,
                    showRetry: false
                )
            }
            return nil

        case .signedOut:
            let lower = answer.message.lowercased()
            let expired = answer.http == 401 || lower.contains("ended") || lower.contains("expired")
            let headline = expired ? "Sign-in expired" : "Not signed in"
            let detail: String
            if !answer.message.isEmpty {
                detail = answer.message
            } else if expired {
                detail = "Your Enterprise sign-in has ended. Sign in again."
            } else {
                detail = "Sign in to Backplane Enterprise to see this."
            }
            return StateNotice(
                headline: headline,
                detail: detail,
                tone: expired ? "bad" : "dim",
                showCached: false,
                showSignIn: true,
                showRetry: false
            )

        case .offline:
            let base = answer.message.isEmpty ? "The Enterprise server did not answer." : answer.message
            let detail: String
            if answer.hasData, answer.fetchedAt > 0 {
                detail = "\(base) Showing saved data from \(formatAge(fetchedAtMs: answer.fetchedAt, nowMs: nowMs))."
            } else {
                detail = base
            }
            return StateNotice(
                headline: "Offline",
                detail: detail,
                tone: "warn",
                showCached: answer.hasData,
                showSignIn: false,
                showRetry: true
            )

        case .notAllowed:
            let effectiveOrg = answer.org.isEmpty ? org : answer.org
            return StateNotice(
                headline: notAllowedLine(org: effectiveOrg),
                detail: notAllowedLine(org: effectiveOrg, detail: answer.message),
                tone: "bad",
                showCached: false,
                showSignIn: false,
                showRetry: false
            )

        case .notOffered:
            let detail = answer.message.isEmpty ? "This Enterprise server does not offer this yet." : answer.message
            return StateNotice(
                headline: "Not available on this server",
                detail: detail,
                tone: "dim",
                showCached: false,
                showSignIn: false,
                showRetry: false
            )

        case .error:
            let detail = answer.message.isEmpty ? "The Enterprise server could not complete this request." : answer.message
            return StateNotice(
                headline: "Connection error",
                detail: detail,
                tone: "bad",
                showCached: answer.hasData,
                showSignIn: false,
                showRetry: true
            )
        }
    }

    static func notice(forConnectionStatus status: String, connected: Bool, org: String?, message: String = "") -> StateNotice? {
        let effective = status.isEmpty ? (connected ? "connected" : "disconnected") : status
        let msg = cleanNoBoat(message)
        switch effective {
        case "connected", "checking":
            return nil
        case "disconnected":
            return StateNotice(
                headline: "Not signed in",
                detail: msg.isEmpty ? "Sign in to Backplane Enterprise to see this." : msg,
                tone: "dim",
                showCached: false,
                showSignIn: true,
                showRetry: false
            )
        case "expired":
            return StateNotice(
                headline: "Sign-in expired",
                detail: msg.isEmpty ? "Your Enterprise sign-in has ended. Sign in again." : msg,
                tone: "bad",
                showCached: false,
                showSignIn: true,
                showRetry: false
            )
        case "not_allowed":
            return StateNotice(
                headline: notAllowedLine(org: org),
                detail: notAllowedLine(org: org, detail: msg),
                tone: "bad",
                showCached: false,
                showSignIn: false,
                showRetry: false
            )
        case "offline":
            return StateNotice(
                headline: "Offline",
                detail: msg.isEmpty ? "The Enterprise server did not answer." : msg,
                tone: "warn",
                showCached: true,
                showSignIn: false,
                showRetry: true
            )
        default:
            return StateNotice(
                headline: "Connection error",
                detail: msg.isEmpty ? "The Enterprise server could not complete this request." : msg,
                tone: "bad",
                showCached: false,
                showSignIn: false,
                showRetry: true
            )
        }
    }

    // MARK: Area models

    struct TeamMember: Identifiable, Equatable {
        let id: String
        let name: String
        let role: String
        let seatTier: String
    }

    struct TeamSummary: Equatable {
        let orgName: String
        let seatsUsed: Int
        let seatsLimit: Int
        let members: [TeamMember]
        let pendingInvitations: Int
        let membersState: AreaState
        let portalMembersURL: String

        static func parse(_ data: Any?) -> TeamSummary {
            let d = data as? [String: Any] ?? [:]
            let orgObj = d["org"] as? [String: Any]
            let billing = d["billing"] as? [String: Any] ?? [:]
            let billingSummary = billing["summary"] as? [String: Any] ?? [:]
            let seats = d["seats"] as? [String: Any] ?? billingSummary
            let portal = d["portal"] as? [String: Any] ?? [:]
            let orgName = cleanNoBoat(
                (d["org_name"] as? String)
                    ?? (orgObj?["name"] as? String)
                    ?? (d["name"] as? String)
                    ?? ""
            )
            let used = (seats["used"] as? NSNumber)?.intValue
                ?? (seats["active"] as? NSNumber)?.intValue
                ?? (d["seats_used"] as? NSNumber)?.intValue
                ?? 0
            let limit = (seats["limit"] as? NSNumber)?.intValue
                ?? (seats["total"] as? NSNumber)?.intValue
                ?? (d["seats_limit"] as? NSNumber)?.intValue
                ?? 0
            let membersWrap = d["members"] as? [String: Any]
            let membersState = membersWrap.map { AreaState.parse($0["state"] as? String) } ?? .ok
            let rawMembers = (membersWrap?["items"] as? [[String: Any]])
                ?? (d["members"] as? [[String: Any]])
                ?? (d["users"] as? [[String: Any]])
                ?? []
            let members: [TeamMember] = rawMembers.enumerated().map { idx, m in
                let id = (m["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "m-\(idx)"
                let name = cleanNoBoat((m["display_name"] as? String) ?? (m["name"] as? String) ?? (m["email"] as? String) ?? id)
                let role = cleanNoBoat((m["role"] as? String) ?? "")
                let tier = cleanNoBoat((m["seat_tier"] as? String) ?? (m["seatTier"] as? String) ?? "")
                return TeamMember(id: id, name: name, role: role, seatTier: tier)
            }
            let invitesWrap = d["invitations"] as? [String: Any]
            let invites = (invitesWrap?["items"] as? [[String: Any]])?.count
                ?? (d["invitations"] as? [[String: Any]])?.count
                ?? (d["pending_invitations"] as? NSNumber)?.intValue
                ?? 0
            let portalURL = cleanNoBoat((portal["members_url"] as? String) ?? (portal["base_url"] as? String) ?? "")
            return TeamSummary(
                orgName: orgName,
                seatsUsed: used,
                seatsLimit: limit,
                members: members,
                pendingInvitations: invites,
                membersState: membersState,
                portalMembersURL: portalURL
            )
        }
    }

    struct SharedLibraryPart: Identifiable, Equatable {
        let id: String
        let name: String
        let subtitle: String
        let category: String
        let hasModel: Bool

        static func parseList(_ data: Any?) -> [SharedLibraryPart] {
            let list: [[String: Any]]
            if let d = data as? [String: Any], let parts = d["parts"] as? [[String: Any]] {
                list = parts
            } else if let d = data as? [String: Any], let arr = d["libraries"] as? [[String: Any]] {
                list = arr
            } else if let arr = data as? [[String: Any]] {
                list = arr
            } else {
                list = []
            }
            return list.enumerated().map { idx, item in
                let id = (item["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "part-\(idx)"
                let partNum = cleanNoBoat((item["part_number"] as? String) ?? "")
                let mpn = cleanNoBoat((item["mpn"] as? String) ?? "")
                let name = cleanNoBoat((item["name"] as? String) ?? (mpn.isEmpty ? partNum : mpn))
                let fallbackName = name.isEmpty ? id : name
                let val = cleanNoBoat((item["value"] as? String) ?? "")
                let pkg = cleanNoBoat((item["package"] as? String) ?? "")
                let mfg = cleanNoBoat((item["manufacturer"] as? String) ?? "")
                let desc = cleanNoBoat((item["description"] as? String) ?? "")
                let pieces = [val, pkg, mfg].filter { !$0.isEmpty }
                let subtitle = pieces.isEmpty ? desc : pieces.joined(separator: " · ")
                let category = cleanNoBoat((item["category"] as? String) ?? (item["kind"] as? String) ?? "")
                let hasModel = (item["has_model"] as? Bool) ?? false
                return SharedLibraryPart(id: id, name: fallbackName, subtitle: subtitle, category: category, hasModel: hasModel)
            }
        }
    }

    struct TeamOrder: Identifiable, Equatable {
        let id: String
        let title: String
        let status: String
        let approvalState: String
        let totalDisplay: String
        let portalURL: String

        static func parseList(_ data: Any?) -> [TeamOrder] {
            let list: [[String: Any]]
            if let arr = data as? [[String: Any]] {
                list = arr
            } else if let d = data as? [String: Any], let arr = d["orders"] as? [[String: Any]] {
                list = arr
            } else {
                list = []
            }
            return list.enumerated().map { idx, item in
                let id = (item["id"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "ord-\(idx)"
                let title = cleanNoBoat((item["title"] as? String) ?? (item["project"] as? String) ?? (item["reference"] as? String) ?? id)
                let status = cleanNoBoat((item["stateLabel"] as? String) ?? (item["status"] as? String) ?? (item["state"] as? String) ?? "")
                let approval = cleanNoBoat((item["approvalState"] as? String) ?? (item["approval_state"] as? String) ?? "")
                let total = cleanNoBoat((item["total_display"] as? String) ?? (item["total"] as? String) ?? "")
                let portalURL = cleanNoBoat((item["portalUrl"] as? String) ?? (item["portal_url"] as? String) ?? "")
                return TeamOrder(id: id, title: title, status: status, approvalState: approval, totalDisplay: total, portalURL: portalURL)
            }
        }
    }

    struct AgentHome: Equatable {
        let name: String
        let status: String
        let region: String
        let whereRunning: String
        let billing: String
        let refusalMessage: String
        let canStart: Bool
        let canStop: Bool
        let canCreate: Bool
        let canRequest: Bool
        let requested: Bool

        static func parse(_ data: Any?) -> AgentHome? {
            guard let d = data as? [String: Any], !d.isEmpty else { return nil }
            let machine = d["home"] as? [String: Any]
            let src = machine ?? d
            let name = cleanNoBoat((src["name"] as? String) ?? (src["machine_name"] as? String) ?? "")
            let status = cleanNoBoat((src["state"] as? String) ?? (src["status"] as? String) ?? "")
            let region = cleanNoBoat((src["region"] as? String) ?? (src["vmTier"] as? String) ?? "")
            let whereRunning = cleanNoBoat((src["message"] as? String) ?? (src["where"] as? String) ?? (src["location"] as? String) ?? "")
            let billing = cleanNoBoat((d["billing"] as? String) ?? "")
            let refusal = d["refusal"] as? [String: Any]
            let refusalMessage = cleanNoBoat((refusal?["message"] as? String) ?? "")
            let canStart = (machine?["canStart"] as? Bool) ?? (src["can_start"] as? Bool) ?? false
            let canStop = (machine?["canStop"] as? Bool) ?? (src["can_stop"] as? Bool) ?? false
            let canCreate = (d["canCreate"] as? Bool) ?? false
            let canRequest = (d["canRequest"] as? Bool) ?? (src["can_request"] as? Bool) ?? false
            let requested = (d["requested"] as? Bool) ?? false
            return AgentHome(
                name: name,
                status: status,
                region: region,
                whereRunning: whereRunning,
                billing: billing,
                refusalMessage: refusalMessage,
                canStart: canStart,
                canStop: canStop,
                canCreate: canCreate,
                canRequest: canRequest,
                requested: requested
            )
        }
    }
}

#if canImport(SwiftUI) && !ENTERPRISE_TEAM_MODEL_ONLY
import SwiftUI

/// Shared Enterprise state banner for iOS (signed out, offline, not allowed by org, not offered, error, 202 approval).
struct EnterpriseStateBanner: View {
    let notice: EnterpriseTeamModel.StateNotice
    var onSignIn: (() -> Void)? = nil
    var onRetry: (() -> Void)? = nil

    private var accentColor: Color {
        switch notice.tone {
        case "bad": BackplaneDesign.bad
        case "warn": BackplaneDesign.warn
        default: BackplaneDesign.dim
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(notice.headline)
                .dmono(12, weight: .semibold)
                .foregroundStyle(accentColor)
                .accessibilityIdentifier("enterprise.state.headline")
            if !notice.detail.isEmpty, notice.detail != notice.headline {
                Text(notice.detail)
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("enterprise.state.detail")
            }
            if notice.showSignIn, let onSignIn {
                Button(Tr.k("mobile.enterprise.signin"), action: onSignIn)
                    .buttonStyle(DButton(primary: true))
                    .accessibilityIdentifier("enterprise.state.signin")
            } else if notice.showRetry, let onRetry {
                Button(Tr.k("mobile.enterprise.refresh"), action: onRetry)
                    .buttonStyle(DButton())
                    .accessibilityIdentifier("enterprise.state.retry")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .background(BackplaneDesign.panel)
        .overlay(
            RoundedRectangle(cornerRadius: BackplaneDesign.radiusSm)
                .stroke(accentColor.opacity(0.45), lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: BackplaneDesign.radiusSm))
    }
}

/// iOS Enterprise Team surface (Members, Libraries, Orders, Home) driven by the hub's `enterprise` RPC.
struct EnterpriseTeamView: View {
    @Bindable var client: DataClient
    var orgName: String? = nil
    var onSignIn: (() -> Void)? = nil

    enum Tab: String, CaseIterable, Identifiable {
        case members, libraries, orders, home
        var id: String { rawValue }
    }

    /// Fixed list of enabled tabs (mirrors desktop `team.rs` `TABS`).
    /// Members and Libraries stay hidden until their server & two-hub proofs pass.
    static let shownTabs: [Tab] = [.orders, .home]

    @State private var tab: Tab = .orders
    @State private var loading = false
    @State private var answer: EnterpriseTeamModel.AreaAnswer?

    private func label(for t: Tab) -> String {
        switch t {
        case .members: Tr.k("team.tab.members")
        case .libraries: t.rawValue.capitalized
        case .orders: Tr.k("team.tab.orders")
        case .home: Tr.k("team.tab.home")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                ForEach(Self.shownTabs) { t in
                    let active = tab == t
                    Button(label(for: t)) {
                        tab = t
                        Task { await loadCurrent() }
                    }
                    .buttonStyle(DButton(primary: active))
                    .accessibilityIdentifier("enterprise.team.tab.\(t.rawValue)")
                }
            }

            if loading {
                ProgressView()
                    .accessibilityIdentifier("enterprise.team.loading")
            }

            if let answer {
                let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
                if let notice = EnterpriseTeamModel.notice(for: answer, org: orgName, nowMs: nowMs) {
                    EnterpriseStateBanner(
                        notice: notice,
                        onSignIn: onSignIn,
                        onRetry: { Task { await loadCurrent() } }
                    )
                }

                if answer.state == .ok || (answer.state == .offline && answer.hasData) {
                    content(for: answer)
                }
            }
        }
        .task(id: tab) { await loadCurrent() }
    }

    @ViewBuilder private func content(for answer: EnterpriseTeamModel.AreaAnswer) -> some View {
        switch tab {
        case .members:
            let summary = EnterpriseTeamModel.TeamSummary.parse(answer.data)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(summary.members) { m in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(m.name).dmono(13).foregroundStyle(BackplaneDesign.text)
                            if !m.role.isEmpty {
                                Text(m.role).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            }
                        }
                        Spacer()
                        if !m.seatTier.isEmpty {
                            Text(m.seatTier).dmono(11).foregroundStyle(BackplaneDesign.accent)
                        }
                    }
                    DLine()
                }
            }
        case .libraries:
            let parts = EnterpriseTeamModel.SharedLibraryPart.parseList(answer.data)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(parts) { part in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(part.name).dmono(13).foregroundStyle(BackplaneDesign.text)
                            if !part.subtitle.isEmpty {
                                Text(part.subtitle).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            }
                        }
                        Spacer()
                        if !part.category.isEmpty {
                            Text(part.category).dmono(11).foregroundStyle(BackplaneDesign.faint)
                        }
                    }
                    DLine()
                }
            }
        case .orders:
            let orders = EnterpriseTeamModel.TeamOrder.parseList(answer.data)
            if orders.isEmpty {
                Text(Tr.k("team.orders.none")).dui(12).foregroundStyle(BackplaneDesign.dim)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(orders) { ord in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(ord.title).dmono(13).foregroundStyle(BackplaneDesign.text)
                                if !ord.approvalState.isEmpty {
                                    Text(ord.approvalState).dmono(11).foregroundStyle(BackplaneDesign.warn)
                                }
                            }
                            Spacer()
                            if !ord.status.isEmpty {
                                Text(ord.status).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            }
                        }
                        DLine()
                    }
                }
            }
        case .home:
            if let home = EnterpriseTeamModel.AgentHome.parse(answer.data), !home.name.isEmpty || !home.status.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    if !home.name.isEmpty {
                        Text(home.name).dmono(13, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                    }
                    HStack(spacing: 8) {
                        if !home.status.isEmpty {
                            Text(home.status).dmono(11).foregroundStyle(home.status == "online" ? BackplaneDesign.ok : BackplaneDesign.dim)
                        }
                        if !home.region.isEmpty {
                            Text(home.region).dmono(11).foregroundStyle(BackplaneDesign.faint)
                        }
                    }
                    if !home.whereRunning.isEmpty {
                        Text(home.whereRunning).dui(12).foregroundStyle(BackplaneDesign.dim)
                    }
                }
            } else if let home = EnterpriseTeamModel.AgentHome.parse(answer.data), home.requested {
                Text(Tr.k("team.home.asked")).dui(12).foregroundStyle(BackplaneDesign.dim)
            } else {
                Text(Tr.k("team.home.none")).dui(12).foregroundStyle(BackplaneDesign.dim)
            }
        }
    }

    private func opForTab(_ t: Tab) -> String {
        switch t {
        case .members: "teams.overview"
        case .libraries: "libraries.get"
        case .orders: "orders.list"
        case .home: "home.get"
        }
    }

    private func loadCurrent() async {
        loading = true
        defer { loading = false }
        let op = opForTab(tab)
        do {
            let reply: EnterpriseTeamModel.RawAreaReply = try await client.call("enterprise", ["op": op])
            answer = reply.toAnswer()
        } catch {
            answer = EnterpriseTeamModel.AreaAnswer(
                state: .offline,
                message: Tr.k("mobile.enterprise.err.unreachable"),
                fetchedAt: 0,
                http: 0,
                data: nil
            )
        }
    }
}
#endif
