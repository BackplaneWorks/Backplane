// EnterpriseTeamModel unit tests. Compiled standalone with Backplane/EnterpriseTeamView.swift
// using `-DENTERPRISE_TEAM_MODEL_ONLY` (no SwiftUI/app required).
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) {
    if ok { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

let now: UInt64 = 1_700_000_600_000

// 1. Canonical "Not allowed by <org>" wording
check(
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware") == "Not allowed by Acme Hardware",
    "not_allowed org only",
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware")
)
check(
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware", detail: "Your organization does not allow this for your account.") == "Not allowed by Acme Hardware",
    "not_allowed deduplicates generic refusal",
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware", detail: "Your organization does not allow this for your account.")
)
check(
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware", detail: "AdminManage required") == "Not allowed by Acme Hardware: AdminManage required",
    "not_allowed appends specific detail",
    EnterpriseTeamModel.notAllowedLine(org: "Acme Hardware", detail: "AdminManage required")
)
check(
    EnterpriseTeamModel.notAllowedLine(org: nil) == "Not allowed by your organization",
    "not_allowed fallback without org",
    EnterpriseTeamModel.notAllowedLine(org: nil)
)
check(
    EnterpriseTeamModel.notAllowedLine(org: "Boatworks", detail: "Boat controller") == "Not allowed by Boatworks: Boat controller",
    "not_allowed preserves names containing boat",
    EnterpriseTeamModel.notAllowedLine(org: "Boatworks", detail: "Boat controller")
)

// 2. orgLabel extraction
check(
    EnterpriseTeamModel.orgLabel(from: ["org_name": "Acme Corp", "org": "acme"]) == "Acme Corp",
    "orgLabel prefers org_name",
    EnterpriseTeamModel.orgLabel(from: ["org_name": "Acme Corp", "org": "acme"]) ?? "nil"
)
check(
    EnterpriseTeamModel.orgLabel(from: ["policy": ["orgName": "Lab 7"]]) == "Lab 7",
    "orgLabel reads policy.orgName",
    EnterpriseTeamModel.orgLabel(from: ["policy": ["orgName": "Lab 7"]]) ?? "nil"
)

// 3. AreaAnswer + StateNotice for all 6 states + HTTP 202
let okAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "ok", "http": 200, "data": [["id": "1"]]])
check(EnterpriseTeamModel.notice(for: okAns, org: "Acme", nowMs: now) == nil, "ok 200 has no notice", "non-nil")

let waitAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "ok", "http": 202, "data": ["id": "o1"]])
let waitNotice = EnterpriseTeamModel.notice(for: waitAns, org: "Acme", nowMs: now)
check(waitNotice?.headline == "Waiting for approval" && waitNotice?.tone == "warn", "ok 202 approval notice", waitNotice as Any)

let outAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "signed_out", "http": 0])
let outNotice = EnterpriseTeamModel.notice(for: outAns, org: "Acme", nowMs: now)
check(outNotice?.tone == "dim" && outNotice?.showSignIn == true, "signed_out dim + signin", outNotice as Any)

let expAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "signed_out", "http": 401, "message": "Your Enterprise sign-in has ended. Sign in again."])
let expNotice = EnterpriseTeamModel.notice(for: expAns, org: "Acme", nowMs: now)
check(expNotice?.tone == "bad" && expNotice?.showSignIn == true, "expired 401 bad + signin", expNotice as Any)

let offAns = EnterpriseTeamModel.AreaAnswer.parse([
    "state": "offline",
    "http": 503,
    "fetched_at": now - 180_000,
    "message": "The Enterprise server did not answer.",
    "data": [["id": "m1"]],
])
let offNotice = EnterpriseTeamModel.notice(for: offAns, org: "Acme", nowMs: now)
check(
    offNotice?.tone == "warn" && offNotice?.showCached == true && offNotice?.showRetry == true && (offNotice?.detail.contains("3m ago") ?? false),
    "offline keeps cached data with relative age",
    offNotice as Any
)

let denyAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "not_allowed", "http": 403, "message": "Admin role required"])
let denyNotice = EnterpriseTeamModel.notice(for: denyAns, org: "Acme", nowMs: now)
check(
    denyNotice?.headline == "Not allowed by Acme" && denyNotice?.detail == "Not allowed by Acme: Admin role required" && denyNotice?.tone == "bad",
    "not_allowed notice",
    denyNotice as Any
)

let noOfferAns = EnterpriseTeamModel.AreaAnswer.parse(["state": "not_offered", "http": 404])
let noOfferNotice = EnterpriseTeamModel.notice(for: noOfferAns, org: "Acme", nowMs: now)
check(noOfferNotice?.headline == "Not available on this server" && noOfferNotice?.tone == "dim", "not_offered notice", noOfferNotice as Any)

// 4. Connection status notices
check(EnterpriseTeamModel.notice(forConnectionStatus: "connected", connected: true, org: "Acme") == nil, "connected nil", "non-nil")
check(EnterpriseTeamModel.notice(forConnectionStatus: "checking", connected: true, org: "Acme") == nil, "checking nil", "non-nil")
let connDeny = EnterpriseTeamModel.notice(forConnectionStatus: "not_allowed", connected: true, org: "Acme")
check(connDeny?.headline == "Not allowed by Acme" && connDeny?.tone == "bad", "connection not_allowed", connDeny as Any)

// 5. Area data parsers (matching teams.overview and home.get contracts)
let team = EnterpriseTeamModel.TeamSummary.parse([
    "org": ["name": "Acme Hardware"],
    "seats": ["used": 4, "limit": 10],
    "members": ["state": "ok", "items": [["id": "u1", "display_name": "Alex", "role": "admin", "seat_tier": "enterprise_full"]]],
    "invitations": ["state": "ok", "items": [["id": "i1"], ["id": "i2"]]],
    "portal": ["members_url": "https://enterprise.example.com/#/admin/sso"],
])
check(
    team.orgName == "Acme Hardware" && team.seatsUsed == 4 && team.seatsLimit == 10
        && team.members.count == 1 && team.pendingInvitations == 2
        && team.membersState == .ok && team.portalMembersURL == "https://enterprise.example.com/#/admin/sso",
    "TeamSummary parse (teams.overview)",
    team
)

let nonAdminTeam = EnterpriseTeamModel.TeamSummary.parse([
    "org": ["name": "Acme Hardware"],
    "members": ["state": "not_allowed", "items": []],
])
check(nonAdminTeam.membersState == .notAllowed && nonAdminTeam.members.isEmpty, "TeamSummary non-admin members not_allowed", nonAdminTeam)

let parts = EnterpriseTeamModel.SharedLibraryPart.parseList([
    "org": "acme",
    "in_kicad": "yes",
    "parts": [["id": "p1", "part_number": "RES-10K", "mpn": "RC0603FR-0710KL", "manufacturer": "Yageo", "category": "Resistors", "value": "10k", "package": "0603", "has_model": true]],
])
check(parts.count == 1 && parts[0].name == "RC0603FR-0710KL" && parts[0].category == "Resistors" && parts[0].hasModel, "SharedLibraryPart parse (libraries.get)", parts)

let orders = EnterpriseTeamModel.TeamOrder.parseList([
    "orders": [["id": "o1", "project": "sensor-rev2", "stateLabel": "Pending approval", "approvalState": "waiting", "portalUrl": "https://enterprise.example.com/#/orders/o1", "total_display": "$120"]]
])
check(orders.count == 1 && orders[0].title == "sensor-rev2" && orders[0].status == "Pending approval" && orders[0].approvalState == "waiting" && orders[0].portalURL == "https://enterprise.example.com/#/orders/o1", "TeamOrder parse (orders.list)", orders)

let home = EnterpriseTeamModel.AgentHome.parse([
    "home": ["id": "h1", "name": "alex-home", "state": "stopped", "message": "Sleeping", "alwaysOn": true, "vmTier": "standard", "canStart": true, "canStop": false],
    "canCreate": false,
    "canRequest": false,
    "requested": false,
    "billing": "hourly",
])
check(
    home?.name == "alex-home" && home?.status == "stopped" && home?.canStart == true && home?.billing == "hourly",
    "AgentHome parse (home.get)",
    home as Any
)

// 6. Full JSONDecoder -> RawAreaReply -> AreaAnswer -> TeamSummary round-trip
let rawJSON = """
{"state":"offline","message":"The Enterprise server did not answer.","fetched_at":1700000420000,"http":503,"data":{"org_name":"Acme Hardware","seats":{"used":3,"limit":5},"members":[{"id":"u1","display_name":"Sam","role":"member","seat_tier":"bot_only"}]}}
""".data(using: .utf8)!
if let decoded = try? JSONDecoder().decode(EnterpriseTeamModel.RawAreaReply.self, from: rawJSON) {
    let ans = decoded.toAnswer()
    let parsedTeam = EnterpriseTeamModel.TeamSummary.parse(ans.data)
    check(ans.state == .offline && ans.hasData && parsedTeam.members.count == 1 && parsedTeam.members[0].name == "Sam", "RawAreaReply JSONDecoder round-trip", parsedTeam)
} else {
    check(false, "RawAreaReply JSONDecoder round-trip", "decode failed")
}

print("EnterpriseTeamTests: \(passed) passed, \(failed) failed")
if failed > 0 { exit(1) }
