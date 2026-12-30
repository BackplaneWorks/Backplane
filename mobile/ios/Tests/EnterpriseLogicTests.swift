// EnterpriseLogic against test/mobile/enterprise_cases.json (the table Android's EnterpriseLogicTest reads). Compiled with Backplane/EnterpriseLogic.swift
// alone, outside the app: scripts/mobile/ios-unit-tests.sh. The table's path is the first argument.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
let path = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "enterprise_cases.json"
guard let data = FileManager.default.contents(atPath: path), let t = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { print("no table at \(path)"); exit(2) }
func cases(_ k: String) -> [[String: Any]] { let a = t[k] as? [[String: Any]] ?? []; check(!a.isEmpty, "\(k) has cases", a.count); return a }
func str(_ c: [String: Any], _ k: String) -> String { c[k] as? String ?? "" }

for c in cases("normalize") { let g = EnterpriseLogic.normalize(str(c, "in")) ?? ""; check(g == str(c, "want"), str(c, "name"), g) }
for c in cases("challenge") { let g = EnterpriseLogic.challenge(str(c, "verifier")); check(g == str(c, "want"), str(c, "name"), g) }
for c in cases("start") {
    let g = EnterpriseLogic.startURL(base: str(c, "base"), org: str(c, "org"), provider: str(c, "provider"), idp: str(c, "idp"), challenge: str(c, "challenge"))
    check(g == str(c, "want"), str(c, "name"), g)
}
for c in cases("pick") { let g = EnterpriseLogic.pickProvider(c["list"] as? [[String: Any]] ?? [], want: str(c, "want_kind")); check(g == str(c, "want"), str(c, "name"), g) }
for c in cases("callback") {
    let g = EnterpriseLogic.callback(str(c, "in"))
    let want: EnterpriseLogic.Callback = switch str(c, "kind") { case "code": .code(str(c, "value")); case "failed": .failed(str(c, "value")); default: .other }
    check(g == want, str(c, "name"), g)
}
for c in cases("hubs") {
    let g = EnterpriseLogic.hubs([c["row"] as Any])
    guard !str(c, "id").isEmpty else { check(g.isEmpty, str(c, "name"), g); continue }
    guard let h = g.first else { check(false, str(c, "name"), "not listed"); continue }
    let ok = h.id == str(c, "id") && h.name == str(c, "label") && EnterpriseLogic.status(h).rawValue == str(c, "status")
        && EnterpriseLogic.canWake(h) == (c["wake"] as! Bool) && EnterpriseLogic.canConnect(h) == (c["connect"] as! Bool)
    check(ok, str(c, "name"), (h, EnterpriseLogic.status(h)))
}
for c in cases("link") { let g = EnterpriseLogic.hubBase(base: str(c, "base"), id: str(c, "id")); check(g == str(c, "want"), str(c, "name"), g) }
for c in cases("cloud_progress") {
    let hubs = EnterpriseLogic.hubs(c["hubs"])
    let g = EnterpriseLogic.cloudProgress(
        signedIn: c["signed_in"] as? Bool ?? false,
        signingIn: c["signing_in"] as? Bool ?? false,
        hubsLoaded: c["hubs_loaded"] as? Bool ?? false,
        hubs: hubs,
        creating: c["creating"] as? Bool ?? false,
        waking: c["waking"] as? Bool ?? false,
        pairing: c["pairing"] as? Bool ?? false,
        connected: c["connected"] as? Bool ?? false,
        error: str(c, "error"),
        mayCreate: c["may_create"] as? Bool ?? true
    )
    let wantCompleted = c["completed"] as? [String] ?? []
    let ok = g.phase.rawValue == str(c, "phase")
        && g.completed.map(\.rawValue) == wantCompleted
        && g.action.kind == str(c, "action")
        && g.action.hubId == str(c, "hub_id")
        && g.failed == (c["failed"] as? Bool ?? false)
    check(ok, str(c, "name"), g)
}
for c in cases("fresh_name") {
    let g = EnterpriseLogic.freshName(taken: c["taken"] as? [String] ?? [])
    check(g == str(c, "want"), str(c, "name"), g)
}
for c in cases("create_body") {
    let g = EnterpriseLogic.createBody(name: str(c, "hub_name"), userId: str(c, "user_id"))
    let wantUid = str(c, "want_user_id")
    if wantUid.isEmpty {
        check(g == nil, str(c, "name"), g as Any)
    } else {
        check(g?["name"] == str(c, "want_name") && g?["assignedUserId"] == wantUid, str(c, "name"), g as Any)
    }
}
for c in cases("may_create") {
    let g = EnterpriseLogic.mayCreate(permissions: c["permissions"] as? [String] ?? [])
    check(g == (c["want"] as? Bool ?? false), str(c, "name"), g)
}
for c in cases("create_conflict") {
    let after = EnterpriseLogic.hubs(c["after"])
    let g = EnterpriseLogic.resolveCreateConflict(triedName: str(c, "tried"), meUserId: str(c, "me"), afterHubs: after)
    check(g.kind == str(c, "want_kind") && g.value == str(c, "want_value"), str(c, "name"), g)
}
let v = EnterpriseLogic.newVerifier()
check(v.count == 43 && v != EnterpriseLogic.newVerifier() && EnterpriseLogic.challenge(v).count == 43, "a fresh verifier is 43 characters and its own", v.count)
let orgChoices = [["provider": "oidc", "id": "primary"], ["provider": "google", "id": "other"]]
let resumed = EnterpriseLogic.pickProvider(orgChoices, want: EnterpriseLogic.BrowserProvider.organization.rawValue)
check(resumed == "primary", "reopen keeps organization default ahead of Google", resumed)
check(EnterpriseLogic.BrowserProvider.github.rawValue == "github", "keep GitHub", "")

print("\(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
