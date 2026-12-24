import Foundation

// What the widget gallery and the app's own previews draw before there is anything real: example names, in English in every language, as a person's own would be.
extension Overview {
    static var sample: Overview {
        let now = Int(Date.now.timeIntervalSince1970)
        var g = Glance()
        g.at = now; g.running = 2; g.pending = 1; g.bub = Glance.Bub(bot: "b", thread: "t-bub", name: "Bub")
        g.asks = [Glance.Ask(id: "a1", thread: "t1", title: "USB-C power board", project: "Watch", kind: "approval", tool: "Bash", text: "cargo test -p host", risk: "low", quick: "Bash: cargo test -p host", at: now - 40)]
        g.threads = [Glance.Row(thread: "t1", title: "USB-C power board", project: "Watch", state: "needs", startedAt: now - 260, at: now - 40, asks: 1),
                     Glance.Row(thread: "t2", title: "Bootloader recovery", project: "Firmware", state: "running", doing: "Editing files", startedAt: now - 905, at: now - 5)]
        g.projects = [Glance.Pulse(id: "p1", title: "Watch", running: 1, asks: 1), Glance.Pulse(id: "p2", title: "Firmware", running: 1), Glance.Pulse(id: "p3", title: "Enclosure")]
        g.recent = [Glance.Row(thread: "t3", title: "Battery charger sourcing", project: "Watch", state: "idle", at: now - 1500), Glance.Row(thread: "t4", title: "Waterproof button gasket", project: "Enclosure", state: "idle", at: now - 8200),
                    Glance.Row(thread: "t5", title: "OTA update signing", project: "Firmware", state: "idle", at: now - 17000)]
        return Overview(hubs: [HubGlance(key: "sample", name: "Studio", glance: g, live: true)])
    }
}
extension HubWidget {
    static var sample: HubWidget {
        let bp = ##"{"accent":"#34C759","icon":"checkmark.seal.fill","small":{"type":"vstack","children":[{"type":"metric","label":"Tests passing","value":"{{pass}}","unit":"%","delta":"+2 today","trend":"up"},{"type":"spacer"},{"type":"sparkline","values":"{{week}}","fill":true}]},"body":{"type":"hstack","spacing":16,"children":[{"type":"vstack","children":[{"type":"metric","label":"Tests passing","value":"{{pass}}","unit":"%","delta":"+2 today","trend":"up"},{"type":"spacer"},{"type":"sparkline","values":"{{week}}","fill":true}]},{"type":"checklist","key":"todo"}]},"large":{"type":"vstack","spacing":12,"children":[{"type":"metric","label":"Tests passing","value":"{{pass}}","unit":"%","delta":"+2 today","trend":"up"},{"type":"sparkline","values":"{{week}}","fill":true},{"type":"divider"},{"type":"checklist","key":"todo"},{"type":"progress","label":"Rev C ready","value":68,"max":100}]}}"##
        let data = #"{"pass":98,"week":[91,92,90,94,95,96,98],"todo":[{"text":"Route USB pair","done":true},{"text":"Order rev C","done":false},{"text":"Update BOM","done":false}]}"#
        func j(_ s: String) -> JSONValue { (try? JSONDecoder().decode(JSONValue.self, from: Data(s.utf8))) ?? .null }
        return HubWidget(id: "sample", title: "Build health", blueprint: j(bp), data: j(data))
    }
}
