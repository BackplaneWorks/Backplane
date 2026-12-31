import Foundation

var failures = 0
func check(_ ok: Bool, _ name: String) {
    if !ok { print("FAIL " + name); failures += 1 }
}
func notice(_ hub: String, _ key: String = "same", ask: String = "") -> [AnyHashable: Any] {
    ["hub": hub, "key": key, "ask": ask, "thread": "shared"]
}
let lab = "https://lab.example:8443", desk = "https://desk.example:8443"
var current = Pairing.key(lab + "/#token=example")!
let request = HubAlerts(hub: current, links: [lab, desk])
current = Pairing.key(desk)!
check(request.stale(notice(lab), keeping: []), "take away a stale alert from the original hub after switching")
check(!request.stale(notice(lab), keeping: ["same"]), "keep an open alert")
check(!request.stale(notice(desk, "other"), keeping: []), "the hub now on screen keeps its alert")
check(!request.stale(notice(desk), keeping: []), "a reply cannot clear the other hub's identical key")
check(request.clears(notice(lab), keys: ["same"]), "socket clear by key")
check(!request.clears(notice(desk), keys: ["same"]), "socket clear with the same key")
check(!request.clears(notice(desk, ask: "x"), keys: [], ask: "x"), "matching ask on another hub")
check(!request.clears(notice(desk), keys: [], thread: "shared"), "matching thread on another hub")
check(request.clears(notice(lab), keys: [], all: true), "all includes unnamed keys")
check(!request.clears(notice(desk), keys: ["same"], all: true), "all also scopes explicit keys")
let base = "https://example.com/v1/relay/hub/"
let a = base + "11111111-2222-4333-8444-555555555555", b = base + "22222222-2222-4333-8444-555555555555"
let cloud = HubAlerts(hub: Pairing.key(a)!, links: [a,b])
check(cloud.clears(notice(a), keys: [], all: true), "clear the selected cloud hub")
check(!cloud.clears(notice(b), keys: [], all: true), "clear preserves the other cloud id on the same server")
check(cloud.stale(notice(cloud.hub), keeping: []), "socket alerts carry the pairing key")
check(!cloud.stale(notice(b), keeping: []), "cloud state reconciles one hub")
check(HubAlerts(hub: a, links: [a,b]).clears(notice(cloud.hub), keys: ["same"]), "remote URL matches a local alert by cloud id")
check(request.clears(notice(lab, ask: "x"), keys: [], ask: "x"), "same hub ask")
check(request.clears(notice(lab), keys: [], thread: "shared"), "same hub thread")
check(!request.clears(notice(lab, ask: "open"), keys: [], thread: "shared"), "open approval survives a thread clear")
let lan = "http://192.0.2.1:3787"
let one = HubAlerts(hub: Pairing.key(lan)!, links: [lan])
check(one.stale(notice(lab), keeping: []), "one pairing by LAN, alert by public name")
check(one.stale(notice(""), keeping: []), "one pairing, no public name")
check(one.clears(notice(lan), keys: ["same"]), "one pairing, named key")
check(HubAlerts(hub: lab, links: [lan]).clears(notice(lan), keys: ["same"]), "public clear for LAN pairing")
let two = HubAlerts(hub: Pairing.key(lan)!, links: [lan, desk])
check(two.stale(notice(lab), keeping: []), "two pairings, current alert under another address")
check(!two.stale(notice(desk), keeping: []), "two pairings, preserve the known other address")
check(two.clears(notice(""), keys: ["same"]), "two pairings, no public name")
check(two.clears(notice(lab), keys: [], all: true), "clear all also covers the public alias")
let removed = HubAlerts(hub: Pairing.key(lan)!, links: [lan, desk])
check(removed.stale(notice(a), keeping: []), "removed cloud pairing is no longer protected")
let silent = HubAlerts(hub: "", links: [lab, desk])
check(silent.clears(notice(desk), keys: ["same"]), "unnamed clear by key")
check(silent.clears(notice(lab, ask: "x"), keys: [], ask: "x"), "unnamed clear by ask")
check(silent.clears(notice(desk), keys: [], thread: "shared"), "unnamed clear by thread")
check(!silent.clears(notice(lab), keys: ["different"]), "unnamed clear only matches what was dealt with")
if failures != 0 { exit(1) }
