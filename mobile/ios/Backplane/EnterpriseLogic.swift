import CryptoKit
import Foundation

// Sign in with Backplane Enterprise and the person's Cloud Hubs, the parts with no screen and no network: addresses, the PKCE pair, the callback the
// browser comes back with, and what a Cloud Hub's row says and offers. Foundation and CryptoKit only, so Tests/EnterpriseLogicTests.swift compiles it
// alone (scripts/mobile/ios-unit-tests.sh). Android's EnterpriseLogic.kt is the same, and test/mobile/enterprise_cases.json holds both to the
// same answers.
//
// The flow is the desktop's (native/host/src/net/enterprise_hub.rs), with the app's own address where the desktop has a loopback listener:
//   1. the browser opens startURL (the org's identity provider, or Google / GitHub when no org is named), carrying redirect and the S256 challenge
//   2. the server sends the browser to backplane://enterprise/callback?code=…
//   3. the app trades code + verifier at POST /v1/auth/desktop/token for an account token (bpe_u_…)
// A code alone is worth nothing: the server checks the verifier whose hash it was given in step 1.
enum EnterpriseLogic {
    // An empty preference lets the organization choose its first provider.
    enum BrowserProvider: String { case google, github, organization = "" }

    static let defaultServer = "https://enterprise.backplaneworks.com"
    /// Where the browser hands the one-time code back to the app. Always this scheme, whatever scheme the build registers: the sign-in sheet
    /// (ASWebAuthenticationSession) takes it for itself, and the server allows exactly this address.
    static let callbackScheme = "backplane"
    static let redirect = "backplane://enterprise/callback"

    /// https:// (or http:// for a loopback test server) with no trailing slash, else nil.
    static func normalize(_ s: String) -> String? {
        if s.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7f }) { return nil }
        var u = s.trimmingCharacters(in: .whitespacesAndNewlines)
        while u.hasSuffix("/") { u.removeLast() }
        guard let at = u.range(of: "://") else { return nil }
        let scheme = u[..<at.lowerBound].lowercased()
        let rest = u[at.upperBound...]
        guard !rest.isEmpty, !rest.contains(where: { "/?#@ \\".contains($0) }) else { return nil }
        var host = String(rest).lowercased()
        if host.hasPrefix("[") {
            guard let end = host.firstIndex(of: "]") else { return nil }
            host = String(host[host.index(after: host.startIndex)..<end])
        } else if let colon = host.lastIndex(of: ":") {
            let port = host[host.index(after: colon)...]
            guard !port.isEmpty, port.allSatisfy(\.isNumber) else { return nil }
            host = String(host[..<colon])
        }
        guard !host.isEmpty else { return nil }
        if scheme == "https" { return "https://" + rest }
        if scheme == "http", host == "127.0.0.1" || host == "localhost" || host == "::1" { return "http://" + rest }
        return nil
    }

    // MARK: PKCE

    static func base64url(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
    /// A fresh verifier: 32 random bytes as base64url (43 characters).
    static func newVerifier() -> String {
        var bytes = [UInt8](repeating: 0, count: 32)
        if SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) != errSecSuccess { bytes = (0..<32).map { _ in UInt8.random(in: 0...255) } }
        return base64url(Data(bytes))
    }
    /// The S256 challenge of a verifier: base64url(SHA-256(verifier)), 43 characters.
    static func challenge(_ verifier: String) -> String { base64url(Data(SHA256.hash(data: Data(verifier.utf8)))) }

    // MARK: the sign-in address

    private static func enc(_ s: String) -> String {
        var ok = CharacterSet.alphanumerics
        ok.insert(charactersIn: "-._~")
        return s.addingPercentEncoding(withAllowedCharacters: ok) ?? s
    }
    /// The org slug as the person typed it: trimmed and lowercased.
    static func org(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }

    /// The page the browser opens to sign in. With an org: its identity provider (idp, an id from /v1/auth/providers, else the named kind).
    /// Without one: Google or GitHub (GitHub unless provider is "google").
    static func startURL(base: String, org: String, provider: String, idp: String, challenge: String) -> String {
        let tail = "desktopRedirect=" + enc(redirect) + "&desktopChallenge=" + enc(challenge)
        let o = self.org(org)
        if o.isEmpty { return base + "/v1/signup/start?provider=" + (provider == "google" ? "google" : "github") + "&intent=login&" + tail }
        var q = "org=" + enc(o) + "&" + tail
        if !idp.isEmpty { q += "&idpId=" + enc(idp) } else if !provider.isEmpty { q += "&provider=" + enc(provider) }
        return base + "/v1/auth/oauth/start?" + q
    }

    /// Which provider to sign in with, from GET /v1/auth/providers?org=…: the first of the wanted kind, else the first; its id ("" when the list is empty).
    static func pickProvider(_ list: [[String: Any]], want: String) -> String {
        let hit = (want.isEmpty ? nil : list.first { $0["provider"] as? String == want }) ?? list.first
        return hit?["id"] as? String ?? ""
    }

    // MARK: the callback

    enum Callback: Equatable { case code(String), failed(String), other }

    /// What the browser came back with: the one-time code, the provider's error, or an address that is not this flow's (a pairing link, say).
    static func callback(_ text: String) -> Callback {
        let s = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard s.lowercased().hasPrefix(redirect) else { return .other }
        let rest = s.dropFirst(redirect.count)
        guard rest.isEmpty || rest.hasPrefix("?") || rest.hasPrefix("#") else { return .other }
        let query = rest.dropFirst().prefix { $0 != "#" }
        var code = "", err = ""
        for kv in query.split(separator: "&", omittingEmptySubsequences: true) {
            let parts = kv.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            guard parts.count == 2 else { continue }
            let v = parts[1].replacingOccurrences(of: "+", with: " ").removingPercentEncoding ?? String(parts[1])
            switch parts[0] {
            case "code": code = v.trimmingCharacters(in: .whitespaces)
            case "error", "error_description": if err.isEmpty { err = v }
            default: break
            }
        }
        if !err.isEmpty { return .failed(String(err.filter { !$0.isNewline }.prefix(200))) }
        if !code.isEmpty { return .code(code) }
        return .failed("")
    }

    // MARK: Cloud Hubs

    /// One of the person's Cloud Hubs, from GET /v1/vms.
    struct CloudHub: Equatable, Identifiable {
        let id, name, state, tunnel, region: String
        var assignedUserId: String = ""
        var kind: String = ""
    }
    /// What a Cloud Hub's row says.
    enum Status: String { case online, starting, stopping, stopped }

    /// The rows of GET /v1/vms that are usable: a UUID id, not terminated. In the server's order.
    static func hubs(_ json: Any?) -> [CloudHub] {
        guard let rows = json as? [[String: Any]] else { return [] }
        return rows.compactMap { r in
            guard let id = (r["id"] as? String)?.lowercased(), isUUID(id) else { return nil }
            let state = r["state"] as? String ?? ""
            guard state != "terminated" else { return nil }
            let name = (r["name"] as? String ?? "").filter { !$0.isNewline }
            let assigned = ((r["assignedUserId"] as? String) ?? (r["assigned_user_id"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let kind = (r["kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return CloudHub(id: id, name: name.isEmpty ? String(id.prefix(8)) : String(name.prefix(80)), state: state,
                            tunnel: r["tunnelState"] as? String ?? "", region: r["region"] as? String ?? "",
                            assignedUserId: assigned, kind: kind)
        }
    }
    static func isUUID(_ s: String) -> Bool {
        let parts = s.split(separator: "-", omittingEmptySubsequences: false)
        return parts.map(\.count) == [8, 4, 4, 4, 12] && s.allSatisfy { $0 == "-" || $0.isHexDigit }
    }
    /// Online once the hub's own link to the server is up; a running or provisioning machine whose link is not up yet is still starting.
    static func status(_ h: CloudHub) -> Status {
        if h.state == "running", h.tunnel.hasPrefix("connected") { return .online }
        switch h.state {
        case "running", "provisioning": return .starting
        case "stopping": return .stopping
        default: return .stopped
        }
    }
    /// Wake is offered for a stopped hub only (a stopping one cannot be started until it has stopped).
    static func canWake(_ h: CloudHub) -> Bool { status(h) == .stopped }
    /// Connect is offered once the hub is online.
    static func canConnect(_ h: CloudHub) -> Bool { status(h) == .online }

    /// The address this phone reaches a Cloud Hub at: the server carries the hub's own surface under /v1/relay/hub/<id>.
    static func hubBase(base: String, id: String) -> String { base + "/v1/relay/hub/" + id }

    // MARK: 60s Cloud Hub Onboarding Progress

    /// Canonical 5-step Cloud Hub onboarding phase shared across GPUI, Web, iOS, and Android.
    enum CloudPhase: String, Equatable, CaseIterable {
        case signingIn = "signing_in"
        case creating = "creating"
        case booting = "booting"
        case pairing = "pairing"
        case ready = "ready"
    }

    /// Single primary action the onboarding progress card offers for the current phase.
    enum CloudProgressAction: Equatable {
        case none
        case createHub
        case wakeAndOpen(String)
        case openWorkspace(String)
        case retry

        var kind: String {
            switch self {
            case .none: return "none"
            case .createHub: return "create_hub"
            case .wakeAndOpen: return "wake_and_open"
            case .openWorkspace: return "open_workspace"
            case .retry: return "retry"
            }
        }

        var hubId: String {
            switch self {
            case .wakeAndOpen(let id), .openWorkspace(let id): return id
            case .none, .createHub, .retry: return ""
            }
        }
    }

    struct CloudProgress: Equatable {
        let phase: CloudPhase
        let completed: [CloudPhase]
        let action: CloudProgressAction
        let failed: Bool
    }

    static let baseHubName = "Cloud Hub"

    /// Picks a Cloud Hub name not already in `taken` (case-insensitive, trimmed): `"Cloud Hub"`, `"Cloud Hub 2"`, …
    static func freshName(taken: [String]) -> String {
        let lower = Set(taken.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
        if !lower.contains(baseHubName.lowercased()) { return baseHubName }
        for i in 2..<1000 {
            let cand = "\(baseHubName) \(i)"
            if !lower.contains(cand.lowercased()) { return cand }
        }
        return "\(baseHubName) 1000"
    }

    /// Body for `POST /v1/vms`: always binds `assignedUserId` (UUID-validated) so a member's hub is never created unassigned.
    /// Returns nil when `userId` is missing or not a valid UUID.
    static func createBody(name: String, userId: String) -> [String: String]? {
        let uid = userId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard isUUID(uid) else { return nil }
        let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return ["name": n.isEmpty ? baseHubName : n, "assignedUserId": uid]
    }

    /// True when `/v1/me` permissions include `vm_manage`, the role's permission as the server names it. `vm:manage` is the same right as a token's
    /// scope and in older answers. It only decides whether Create shows; the server decides whether it works.
    static func mayCreate(permissions: [String]) -> Bool {
        permissions.contains { ["vm_manage", "vm:manage"].contains($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }

    enum CreateConflictResolution: Equatable {
        case adopt(String)
        case fail

        var kind: String {
            switch self {
            case .adopt: return "adopt"
            case .fail: return "fail"
            }
        }
        var value: String {
            switch self {
            case .adopt(let id): return id
            case .fail: return ""
            }
        }
    }

    /// Resolves HTTP 409 on `POST /v1/vms` after re-fetching `GET /v1/vms`:
    /// if a non-terminated Cloud Hub assigned to `meUserId` already has `triedName`, adopt it; otherwise fail (never POST a duplicate).
    static func resolveCreateConflict(triedName: String, meUserId: String, afterHubs: [CloudHub]) -> CreateConflictResolution {
        let want = triedName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let me = meUserId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if !me.isEmpty, let mine = afterHubs.first(where: {
            $0.kind != "desktop"
                && $0.state != "terminated"
                && $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == want
                && $0.assignedUserId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == me
        }) {
            return .adopt(mine.id)
        }
        return .fail
    }

    /// Pure derivation of the live 5-step Cloud Hub onboarding progress (`Signing in` → `Creating Cloud Hub` →
    /// `Booting` → `Pairing this device` → `Ready`) with wake-on-open and actionable recovery/retry.
    static func cloudProgress(
        signedIn: Bool,
        signingIn: Bool,
        hubsLoaded: Bool,
        hubs: [CloudHub],
        creating: Bool = false,
        waking: Bool = false,
        pairing: Bool = false,
        connected: Bool = false,
        error: String = "",
        mayCreate: Bool = true
    ) -> CloudProgress {
        let hasErr = !error.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if !signedIn {
            return CloudProgress(phase: .signingIn, completed: [], action: hasErr ? .retry : .none, failed: hasErr)
        }
        if connected {
            return CloudProgress(phase: .ready, completed: CloudPhase.allCases, action: .none, failed: false)
        }
        if pairing {
            return CloudProgress(
                phase: .pairing,
                completed: [.signingIn, .creating, .booting],
                action: hasErr ? .retry : .none,
                failed: hasErr
            )
        }
        if let online = hubs.first(where: { canConnect($0) }) {
            return CloudProgress(
                phase: .ready,
                completed: [.signingIn, .creating, .booting, .pairing],
                action: hasErr ? .retry : .openWorkspace(online.id),
                failed: hasErr
            )
        }
        if creating || (!hubsLoaded && !hasErr) {
            return CloudProgress(phase: .creating, completed: [.signingIn], action: hasErr ? .retry : .none, failed: hasErr)
        }
        if waking || hubs.contains(where: { status($0) == .starting || status($0) == .stopping }) {
            return CloudProgress(
                phase: .booting,
                completed: [.signingIn, .creating],
                action: hasErr ? .retry : .none,
                failed: hasErr
            )
        }
        if let stopped = hubs.first(where: { canWake($0) }) {
            return CloudProgress(
                phase: .booting,
                completed: [.signingIn, .creating],
                action: hasErr ? .retry : .wakeAndOpen(stopped.id),
                failed: hasErr
            )
        }
        if !mayCreate {
            return CloudProgress(
                phase: .creating,
                completed: [.signingIn],
                action: .none,
                failed: true
            )
        }
        return CloudProgress(
            phase: .creating,
            completed: [.signingIn],
            action: hasErr ? .retry : .createHub,
            failed: hasErr
        )
    }

    // MARK: Account Profile & Org Policy

    struct AccountProfile: Equatable {
        let email: String
        let orgName: String
        let orgSlug: String
        let policyState: String
        let seatTier: String
        let pricingEnabled: Bool
        let userId: String
        let mayCreate: Bool
    }

    /// Parses GET /v1/me (or /v1/auth/me) JSON into account, org, policy state, seat tier, userId, and the vm_manage permission.
    static func parseProfile(_ json: Any?) -> AccountProfile? {
        guard let o = json as? [String: Any] else { return nil }
        let email = (o["email"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let orgName = ((o["tenantName"] as? String) ?? (o["orgName"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let orgSlug = ((o["tenantSlug"] as? String) ?? (o["orgSlug"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let policyObj = o["policy"] as? [String: Any]
        let policyState = ((o["policyState"] as? String) ?? (o["policy_state"] as? String) ?? (policyObj?["state"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let seatTier = ((o["seatTier"] as? String) ?? (o["seat_tier"] as? String) ?? (policyObj?["seatTier"] as? String) ?? (o["plan"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let pricingEnabled = (o["pricingEnabled"] as? Bool) ?? (o["pricing_enabled"] as? Bool) ?? (o["showPricing"] as? Bool) ?? (policyObj?["pricingEnabled"] as? Bool) ?? false
        let rawUid = ((o["userId"] as? String) ?? (o["user_id"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let userId = isUUID(rawUid) ? rawUid : ""
        let perms = (o["permissions"] as? [String]) ?? []
        let canCreate = mayCreate(permissions: perms)
        if email.isEmpty && orgName.isEmpty && orgSlug.isEmpty && policyState.isEmpty && userId.isEmpty { return nil }
        return AccountProfile(
            email: email,
            orgName: orgName,
            orgSlug: orgSlug,
            policyState: policyState,
            seatTier: seatTier,
            pricingEnabled: pricingEnabled,
            userId: userId,
            mayCreate: canCreate
        )
    }
}
