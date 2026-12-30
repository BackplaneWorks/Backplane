// The usage charts' answer (native/host/src/settings/usage_history.rs `view`) as the phone reads it (Backplane/UsageChartModel.swift, compiled alone outside the app:
// scripts/mobile/ios-unit-tests.sh). The browser's and the Android app's tests read the same one (web/test/usage-chart.test.ts, UsageChartTest.kt).
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func same<T: Equatable>(_ got: T, _ want: T, _ name: String) { check(got == want, name, got) }

let wire = #"""
{"now":18000,"frame":"5h","frames":["5h","24h","7d"],"tz":[[0,-18000]],"hint":"","groups":[
 {"id":"300","label":"5-hour","unit":"%","max":100,"yticks":[[0,"0%"],[100,"100%"]],"from":0,"to":20000,"xticks":[[3600,"20:00"]],"series":[
  {"id":"a/300","ids":["a/300","b/300"],"provider":"claude","name":"Claude","who":"a@example.com","slot":1,"main":true,"text":"40%","tone":"ok","reset":19000,"resets":"resets in 17m","pace":"","note":"","out_at":0,
   "segs":[{"reset":7200,"pts":[[0,10,0,0],[3600,30,20,20],[7200,50,20,40]]},{"reset":19000,"pts":[[9000,40,0,40]]}],"resets_at":[7200],"proj":[[9000,40],[19000,60]]}]},
 {"id":"tokens","label":"Tokens","unit":"tokens","step":900,"max":4000,"from":0,"to":18500,"series":[
  {"id":"claude:/tokens","ids":["claude:/tokens"],"provider":"claude","name":"Claude","slot":1,"main":true,"segs":[{"reset":0,"pts":[[15750,1000,0,2],[16650,3000,0,4]]}],"proj":[[16650,3000],[18000,500]]}]}]}
"""#
func read(_ s: String) -> UChart? { try? JSONDecoder().decode(UChart.self, from: Data(s.utf8)) }

check(read(#"{"people":[]}"#) == nil, "a hub from before the charts has none")
check(read(#"{"now":1,"groups":[]}"#)?.groups.isEmpty == true, "a hub that has seen nothing yet has no chart")
guard let c = read(wire) else { print("FAIL the hub's answer is read"); exit(1) }
let five = c.groups[0], tokens = c.groups[1], a = five.series[0]

same(Usage.at(a, 3600, near: 1), USaid(y: 30, d: 20, reset: 7200, ahead: false), "at a reading")
check(abs((Usage.at(a, 5400, near: 1)?.y ?? 0) - 40) < 1e-6, "between two readings on a straight stretch", Usage.at(a, 5400, near: 1) as Any)
check((10...20).contains(Usage.at(a, 1800, near: 1)?.y ?? 0), "the curve stays between its readings")
same(Usage.at(a, 8100, near: 60), nil, "a gap answers nothing")
same(Usage.at(a, 8950, near: 60)?.y, 40, "a lone reading answers from close by")
same(Usage.at(a, 14000, near: 60), USaid(y: 50, d: 0, reset: 19000, ahead: true), "ahead of now, at its pace")
same(Usage.at(a, 19500, near: 60), nil, "past the projection's end")

let long = read(#"{"now":604800,"frame":"7d","groups":[{"id":"300","from":0,"to":604800,"series":[{"ids":["a"],"segs":[{"reset":0,"pts":[[0,1,0,0],[7200,2,0,0]]},{"reset":0,"pts":[[14400,3,0,0],[21600,3,0,0]]}]}]}]}"#)?.groups.first
same([five.near, long?.near], [600, 3024], "a line's end is read from ten minutes away, a pixel or two on a long chart")
check(long.map { Usage.at($0.series[0], 10_800, near: $0.near) == nil && Usage.at($0.series[0], 8000, near: $0.near) != nil } == true, "the middle of a gap reads nothing on a long chart too")

same([Usage.moment(tokens, 16000, now: c.now), Usage.moment(tokens, 17900, now: c.now), Usage.moment(five, 123, now: c.now)], [15750, 18000, 123], "tokens are read a whole step at a time")
same([Usage.head(c, tokens, 15750, now: "now"), Usage.head(c, tokens, 18000, now: "now"), Usage.head(c, five, 5400, now: "now")], ["Dec 31 23:15 – 23:30", "Jan 1 00:00 – now", "Dec 31 20:30"], "in the hub's zone")
// New York, 6 hours by the clock: seven of them from midnight on the first of November
func autumn(_ now: Int) -> UChart? { read("{\"now\":\(now),\"frame\":\"7d\",\"tz\":[[0,-14400],[1793512800,-18000]],\"groups\":[{\"id\":\"tokens\",\"unit\":\"tokens\",\"step\":21600,\"from\":0,\"to\":1,\"series\":[{\"ids\":[\"a\"],\"segs\":[]}]}]}") }
same([autumn(1_793_600_000).map { Usage.head($0, $0.groups[0], 1_793_518_200, now: "now") }, autumn(1_793_527_200).map { Usage.head($0, $0.groups[0], 1_793_527_200, now: "now") }], ["Nov 1 00:00 – 06:00", "Nov 1 00:00 – now"], "the step a clock change falls in is named by its own ends")

same(Usage.facts(five, Usage.at(a, 3600, near: 1)!, 3600), ["+20% in an hour", "resets in 1h 0m"], "what a reading adds")
same(Usage.facts(tokens, USaid(y: 3000, d: 4, reset: 0, ahead: false), 16650), ["4 turns"], "turns with the tokens")
same([Usage.percent(7.25), Usage.percent(62.4), Usage.percent(100), Usage.human(1_234_567), Usage.human(940), Usage.span(200_000)], ["7.3%", "62%", "100%", "1.2M", "940", "2d 7h"], "numbers as the hub writes them")
same(Usage.more(five, a, window: { $0 }), "a@example.com", "a line's account")
same([c.line("b/300")?.1.id, c.line("c/300")?.1.id], ["a/300", nil], "a card finds its line by either login")

check(UsageNotice.banner(hasFigures: true, read: "offline", action: "") == "offline", "failed refresh over saved figures")
check(UsageNotice.banner(hasFigures: false, read: "offline", action: "") == "", "first failure already has Retry")
check(UsageNotice.banner(hasFigures: true, read: "", action: "denied") == "denied", "refresh preserves budget refusal")

print("\(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
