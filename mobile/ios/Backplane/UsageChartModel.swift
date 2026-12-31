import Foundation

// Usage over time as the hub answers it (feature "accounts.usage"; docs/PHONE-DATA.md): which lines go together, their colours, the ticks, the curve's slopes, the resets, the
// pace and its words are the hub's (native/host/src/settings/usage_history.rs); here is only the reading of one line at one moment. Foundation alone, so
// mobile/ios/Tests/UsageChartTests.swift compiles it outside the app. The same as the Android app's Usage (UsageChart.kt).

/// A reading: when (epoch seconds), how much, the curve's slope there (an hour), and how much of it the hour (a day for a long window) before it added.
struct UPt: Equatable { var t: Double; var y: Double; var m: Double; var d: Double }
struct USeg: Equatable { var reset: Double; var pts: [UPt] }
struct USeries: Equatable, Identifiable {
    var ids: [String]; var provider: String; var name: String; var who: String; var window: String; var slot: Int; var main: Bool; var text: String; var tone: String
    var resets: String; var pace: String; var note: String; var runsOut: Bool; var reset: Double; var segs: [USeg]; var resetsAt: [Double]; var proj: [UTick<Double>]
    var id: String { ids[0] }
}
struct UGroup: Equatable, Identifiable {
    var id: String; var label: String; var tokens: Bool; var step: Double; var max: Double; var yticks: [UTick<String>]; var from: Double; var to: Double; var xticks: [UTick<String>]; var series: [USeries]
    func across(_ t: Double) -> Double { (t - from) / (to - from) }
    /// How near a line's end or a lone reading a finger has to be to read it: ten minutes, or the two hundredth of a long chart. In the middle of a gap nothing is read.
    var near: Double { Swift.max((to - from) / 200, 600) }
}
/// A pair on the wire, `[at, what]`: a tick and its word, a moment and a height or a zone's offset.
struct UTick<V: Decodable & Equatable>: Decodable, Equatable {
    var at: Double; var v: V
    init(at: Double, v: V) { self.at = at; self.v = v }
    init(from d: Decoder) throws { var c = try d.unkeyedContainer(); at = try c.decode(Double.self); v = try c.decode(V.self) }
}
/// What a line says at a moment.
struct USaid: Equatable { var y: Double; var d: Double; var reset: Double; var ahead: Bool }

struct UChart: Equatable, Decodable {
    var now: Double; var frame: String; var frames: [String]; var tz: [UTick<Double>]; var groups: [UGroup]; var hint: String
    /// the hub has just started and is still reading its history: asked again soon
    var filling: Bool

    private struct Wire: Decodable {
        struct Seg: Decodable { var reset: Double?; var pts: [[Double]]? }
        struct Line: Decodable {
            var ids: [String]?; var provider: String?; var name: String?; var who: String?; var window: String?; var slot: Int?; var main: Bool?; var text: String?; var tone: String?; var resets: String?
            var pace: String?; var note: String?; var out_at: Double?; var reset: Double?; var segs: [Seg]?; var resets_at: [Double]?; var proj: [UTick<Double>]?
        }
        struct Group: Decodable {
            var id: String; var label: String?; var unit: String?; var step: Double?; var max: Double?; var yticks: [UTick<String>]?; var from: Double; var to: Double; var xticks: [UTick<String>]?; var series: [Line]?
        }
        var now: Double; var frame: String?; var frames: [String]?; var tz: [UTick<Double>]?; var groups: [Group]; var hint: String?; var filling: Bool?
    }
    init(from d: Decoder) throws {
        let w = try Wire(from: d)
        now = w.now; frame = w.frame ?? ""; frames = w.frames ?? []; tz = w.tz ?? []; hint = w.hint ?? ""; filling = w.filling ?? false
        groups = w.groups.map { g in
            UGroup(id: g.id, label: g.label ?? "", tokens: g.unit == "tokens", step: g.step ?? 0, max: g.max.flatMap { $0 > 0 ? $0 : nil } ?? 100, yticks: g.yticks ?? [], from: g.from, to: Swift.max(g.to, g.from + 1), xticks: g.xticks ?? [],
                   series: (g.series ?? []).compactMap { s in
                guard let ids = s.ids, !ids.isEmpty else { return nil }
                let segs = (s.segs ?? []).map { q in USeg(reset: q.reset ?? 0, pts: (q.pts ?? []).filter { $0.count > 3 }.map { UPt(t: g.from + $0[0], y: $0[1], m: $0[2], d: $0[3]) }) }.filter { !$0.pts.isEmpty }
                return USeries(ids: ids, provider: s.provider ?? "", name: s.name ?? "", who: s.who ?? "", window: s.window ?? "", slot: s.slot ?? 255, main: s.main ?? false, text: s.text ?? "", tone: s.tone ?? "", resets: s.resets ?? "",
                               pace: s.pace ?? "", note: s.note ?? "", runsOut: (s.out_at ?? 0) > 0, reset: s.reset ?? 0, segs: segs, resetsAt: s.resets_at ?? [], proj: s.proj ?? [])
            })
        }.filter { !$0.series.isEmpty }
    }

    /// The line an account's bar is of, by the bar's own id (either login of an account finds it).
    func line(_ id: String) -> (UGroup, USeries)? {
        for g in groups { if let s = g.series.first(where: { $0.ids.contains(id) }) { return (g, s) } }
        return nil
    }
}

enum Usage {
    /// The line's value at `t`: the curve's between two readings, the projection's after the last one, nil in a gap; a lone reading or a line's end answers from `near` seconds away.
    static func at(_ s: USeries, _ t: Double, near: Double) -> USaid? {
        let last = s.segs.last?.pts.last?.t
        if last.map({ t > $0 }) ?? true, s.proj.count > 1 {
            for (a, b) in zip(s.proj, s.proj.dropFirst()) where t >= a.at && t <= b.at {
                return USaid(y: a.v + (b.v - a.v) * (b.at > a.at ? (t - a.at) / (b.at - a.at) : 1), d: 0, reset: s.reset, ahead: true)
            }
        }
        for seg in s.segs {
            guard let i = seg.pts.firstIndex(where: { $0.t > t }), i > 0 else { continue }
            let a = seg.pts[i - 1], b = seg.pts[i], h = (b.t - a.t) / 3600, u = (t - a.t) / (b.t - a.t), v = 1 - u
            let c1 = a.y + a.m * h / 3, c2 = b.y - b.m * h / 3
            let head = v * v * v * a.y + 3 * v * v * u * c1, tail = 3 * v * u * u * c2 + u * u * u * b.y
            return USaid(y: head + tail, d: u < 0.5 ? a.d : b.d, reset: seg.reset, ahead: false)
        }
        let ends = s.segs.flatMap { g in [g.pts[0], g.pts[g.pts.count - 1]].map { ($0, g.reset) } }.filter { abs($0.0.t - t) <= near }
        return ends.min { abs($0.0.t - t) < abs($1.0.t - t) }.map { USaid(y: $0.0.y, d: $0.0.d, reset: $0.1, ahead: false) }
    }
    /// The moment a finger at `t` reads: tokens are counts of whole steps, so the nearest step's (or the one still running).
    static func moment(_ g: UGroup, _ t: Double, now: Double) -> Double {
        guard g.tokens else { return t }
        var best: Double = now
        var bestDist: Double = abs(now - t)
        for s in g.series {
            for seg in s.segs {
                for pt in seg.pts {
                    let dist: Double = abs(pt.t - t)
                    if dist < bestDist { bestDist = dist; best = pt.t }
                }
            }
        }
        return best
    }

    private static func zone(_ c: UChart, _ t: Double) -> Double { (c.tz.last { t >= $0.at } ?? c.tz.first)?.v ?? 0 }
    private static func two(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
    static func hour(_ c: UChart, _ t: Double) -> String {
        let s = (Int((t + zone(c, t)).rounded(.down)) % 86_400 + 86_400) % 86_400
        return two(s / 3600) + ":" + two(s % 3600 / 60)
    }
    /// "Dec 24 14:35", in the hub's zone, the one its ticks are in.
    static func clock(_ c: UChart, _ t: Double) -> String {
        var cal = Calendar(identifier: .gregorian); cal.timeZone = TimeZone(secondsFromGMT: 0)!
        let d = cal.dateComponents([.month, .day], from: Date(timeIntervalSince1970: t + zone(c, t)))
        return "\(["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(d.month ?? 1) - 1]) \(d.day ?? 1) \(hour(c, t))"
    }
    /// The end of a step near `t`: steps are even by the hub's clock, so the one a clock change falls in is an hour longer or shorter than the others.
    private static func edge(_ c: UChart, _ g: UGroup, _ t: Double) -> Double { let l = t + zone(c, t), step = max(g.step, 1); return t + (l / step).rounded() * step - l }
    /// The moment read, or for a count of tokens the whole step it is of; `now` the word for the step still running.
    static func head(_ c: UChart, _ g: UGroup, _ t: Double, now: String) -> String {
        if !g.tokens { return clock(c, t) }
        if t < c.now { return "\(clock(c, edge(c, g, t - g.step / 2))) – \(hour(c, edge(c, g, t + g.step / 2)))" }
        let into = (c.now + zone(c, c.now)).truncatingRemainder(dividingBy: max(g.step, 1))
        return "\(clock(c, edge(c, g, c.now - into))) – \(now)"
    }
    private static func short(_ n: Double) -> String { let r = (n * 10).rounded() / 10; return r == r.rounded() ? String(Int(r)) : String(r) }
    static func human(_ n: Double) -> String { n >= 1e9 ? short(n / 1e9) + "B" : n >= 1e6 ? short(n / 1e6) + "M" : n >= 1e3 ? short(n / 1e3) + "k" : String(Int(n.rounded())) }
    static func percent(_ n: Double) -> String { let r = (n * 10).rounded() / 10; return r == r.rounded() || r >= 10 ? "\(Int(r.rounded()))%" : "\(r)%" }
    static func span(_ sec: Double) -> String {
        let m = max(Int((sec / 60).rounded(.up)), 1)
        return m >= 1440 ? "\(m / 1440)d \(m % 1440 / 60)h" : m >= 60 ? "\(m / 60)h \(m % 60)m" : "\(m)m"
    }
    /// What a moment adds to a line's value, in the hub's English (drawn through Tr): what the hour (or the day) before it added, and how long its window still had.
    static func facts(_ g: UGroup, _ v: USaid, _ t: Double) -> [String] {
        if g.tokens { let n = Int(v.d.rounded()); return v.ahead || n < 1 ? [] : [n == 1 ? "1 turn" : "\(n) turns"] }
        let minutes = Int(g.id) ?? 0
        var out: [String] = []
        if !v.ahead && abs(v.d) >= 0.1 { out.append("\(v.d > 0 ? "+" : "-")\(percent(abs(v.d))) \(1...1440 ~= minutes ? "in an hour" : "in a day")") }
        if v.reset > t { out.append("resets in \(span(v.reset - t))") }
        return out
    }
    /// What tells a line from the group's others besides its name: the account it is of, and the window when it is not the group's own.
    static func more(_ g: UGroup, _ s: USeries, window: (String) -> String) -> String {
        let twin = s.main && g.series.filter { $0.main && $0.provider == s.provider && $0.who == s.who && $0.name == s.name }.count > 1
        return [s.who, !s.window.isEmpty && !g.tokens && (!s.main || twin) ? window(s.window) : ""].filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

enum UsageNotice {
    // Without figures the main view already shows the read failure and Retry.
    static func banner(hasFigures: Bool, read: String, action: String) -> String {
        [action, hasFigures ? read : ""].filter { !$0.isEmpty }.joined(separator: "\n")
    }
}
