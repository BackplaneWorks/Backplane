import Foundation

// The full picker's rules on test/mobile/model_deck_cases.json, which Android and the web read too.
var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
typealias O = [String: Any]
let cases = try! JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))) as! O
func deck(_ name: String) -> ModelDeck {
    try! JSONDecoder().decode(ModelDeck.self, from: JSONSerialization.data(withJSONObject: (cases["pickers"] as! O)[name]!))
}
func pick(_ v: Any?) -> DeckPick {
    let o = v as! [String: String]
    return DeckPick(provider: o["provider"]!, model: o["model"]!, effort: o["effort"]!, speed: o["speed"]!, runtime: o["runtime"]!, account: o["account"]!)
}

for c in cases["decks"] as! [O] {
    let name = c["picker"] as! String, d = deck(name)
    check(d.now == pick(c["now"]), "\(name): in force", d.now)
    let agents = c["agents"] as! [[Any]]
    check(d.agents.map(\.id) == agents.map { $0[0] as! String }, "\(name): the agents that can be used first", d.agents.map(\.id))
    for (a, w) in zip(d.agents, agents) { check(a.ok == w[1] as! Bool && a.why == w[2] as! String && a.listed == w[3] as! Bool, "\(name): \(a.id)", a) }
    let all = d.agents.flatMap(\.models), want = c["models"] as! [[Any]]
    check(all.count == want.count, "\(name): models", all.map(\.key))
    for (m, w) in zip(all, want) {
        check(m.provider == w[0] as! String && m.value == w[1] as! String && m.name == w[2] as! String && m.sub == w[3] as! String && m.ok == w[4] as! Bool
              && m.efforts.map(\.value) == w[5] as! [String] && m.speeds.map(\.value) == w[6] as! [String], "\(name): \(m.key)", m)
    }
    check(d.stars?.map(\.key) == c["stars"] as? [String], "\(name): stars", d.stars as Any)
}
let d = deck("now")
for c in cases["drafts"] as! [O] {
    let name = c["name"] as! String, p = pick(c["draft"])
    check(d.settled(p) == pick(c["settled"]), name, d.settled(p))
    check(d.changed(p) == c["changed"] as! Bool, "\(name): changed", d.changed(p))
    check(d.steps(p).map { [$0.action, $0.value] } == c["steps"] as! [[String]], "\(name): an older hub's steps", d.steps(p))
    if let r = c["request"] as? [String: String] { check(d.request(p) == r, "\(name): the request", d.request(p)) }
}

// a star moves neither what is in force nor a draft
var s = d
let sol = d.agent("codex")!.models[1], haiku = d.agent("claude")!.models[2]
s.star(haiku, true); check(s.stars?.map(\.key) == ["codex/gpt-6.1-sol", "grok/grok-4.5", "claude/haiku"] && s.now == d.now && s.starred(haiku), "a star put on", s.stars as Any)
s.star(sol, false); check(!s.starred(sol) && s.now == d.now, "a star taken off", s.stars as Any)
check(d.stars?.last?.ok == false && d.stars?.last?.name == "grok-4.5", "a star of an agent that is not here", d.stars as Any)
// an older hub lists another agent when asked for it
var old = deck("old")
check(old.agent("codex")?.listed == false, "not listed yet")
old.add("codex", from: d)
check(old.agent("codex")?.listed == true && old.agent("codex")?.models.count == 3 && old.now == d.now, "listed once asked for", old.agent("codex") as Any)
// through a model without the effort and back: what was asked is still there
var p = d.now; p.model = "haiku"; check(d.settled(p).effort == "", "haiku takes none"); p.model = "opus"; check(d.settled(p) == d.now && !d.changed(p), "and back", d.settled(p))

print("\(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
