#!/bin/sh
# The phones' fold labels against test/mobile/fold_labels.json (the table the hub's test holds present/thread.rs to). Swift on the Mac; Android's is a Gradle unit test.
# usage: scripts/mobile/fold-check.sh       (needs the ssh wrapper build/gpui/mac-ssh of the main checkout, or M=<ssh command>)
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd); MAIN=${MAIN:-$(dirname "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)")}; M=${M:-$MAIN/build/gpui/mac-ssh}; [ -x "$M" ] || M=ssh; D=bp-fold-check
. "$ROOT/scripts/lib-fleet.sh"; MAC_HOST=$(bp_mac_host)
# DataModels.swift names types of these other pure (Foundation-only) files: they compile with it, nothing of the app's UI or socket does.
# The sidebar's sections (DataSections.swift) sit beside their SwiftUI views, so stubs.swift stands in for the one type DataModels decodes.
SRC="DataModels DataRows HomeModel SectionMenu SwarmModel FavoriteModels FileFetch WireJSON Copyable DataFold TermModels Outbox ThreadGroups RefLinks DataLinkGrammar Tr TrCatalog"
$M "$MAC_HOST" "rm -rf $D && mkdir -p $D"; trap '$M "$MAC_HOST" "rm -rf $D"' EXIT
RSYNC_RSH=$M rsync -a $(for f in $SRC; do for d in Backplane Shared; do [ -f "$ROOT/mobile/ios/$d/$f.swift" ] && printf '%s ' "$ROOT/mobile/ios/$d/$f.swift"; done; done) $ROOT/test/mobile/fold_labels.json $ROOT/test/mobile/thought_lines.json "$MAC_HOST":$D/
$M "$MAC_HOST" "cd $D && cat > stubs.swift" <<'SW'
struct DSections: Decodable {}   // DataSections.swift's: DataModels only decodes it, the check never reads it
SW
$M "$MAC_HOST" "cd $D && cat > main.swift" <<'SW'
import Foundation
struct Row: Decodable { var step: Bool?; var thought: Bool?; var name: String; var text: String }
struct Case: Decodable { var live: Bool; var rows: [Row]; var label: String }
func thought(_ id: String, _ text: String) -> DEntry {
    var e = DEntry(id: id, kind: "note", text: text, at: 1)
    e.folds = true
    e.tone = "thinking"
    return e
}
let cases = try JSONDecoder().decode([Case].self, from: Data(contentsOf: URL(fileURLWithPath: "fold_labels.json")))
var bad = 0
for c in cases {
    let run: [DEntry] = c.rows.enumerated().map { i, r in
        if r.thought == true { return thought("a\(i)", r.text) }
        var e = DEntry(id: "a\(i)", kind: r.step == true ? "step" : "tool", text: r.text, at: 1)
        if r.step != true { e.tool = DTool(name: r.name, summary: r.text, state: "done") }
        return e
    }
    let got = DataFold.label(run, live: c.live)
    if got != c.label { print("want \(c.label)\n got \(got)"); bad += 1 }
}
let u = DEntry(id: "u", kind: "user", text: "x", at: 1), t = { (i: String) -> DEntry in var e = DEntry(id: i, kind: "tool", text: "ls", at: 1); e.tool = DTool(name: "Bash", summary: "ls", state: "done"); return e }
let short = (1...4).map { t(String($0)) }
precondition(!DataFold.needsCollapse(short))
precondition(DataFold.needsCollapse(short + [thought("5", "checking")]))
precondition(!DataFold.needsCollapse([thought("6", String(repeating: "x", count: 500))]))
precondition(DataFold.detailLines(String(repeating: "x", count: 448)) == 7)
precondition(DataFold.detailLines(String(repeating: "x", count: 449)) == 8)
precondition(DataFold.detailLines("a\nb\nc\nd\ne\nf\ng\nh") == 8)
var open: Set<String> = ["1", "thought:1", "other"]
DataFold.toggle("1", in: &open)
precondition(open == ["thought:1", "other"])
let rows = DataFold.rows([t("1"), t("2"), u, t("3")], running: true)
if rows.map(\.id) != ["fold:1", "u", "fold:3"] { print("rows", rows.map(\.id)); bad += 1 }
if case .fold(let f) = rows[0], f.live { print("an earlier run is not live"); bad += 1 }
if case .fold(let f) = rows[2], !f.live { print("the last run of a running turn is live"); bad += 1 }
// a run the reader opened is not joined by older calls that arrive before it
precondition(DataFold.rows([t("1"), t("2"), t("3")], running: false, split: ["2"]).map(\.id) == ["fold:1", "fold:2"])
precondition(DataFold.rows([t("2"), t("3")], running: false, split: ["2"]).map(\.id) == ["fold:2"])
let partials = DataFold.rows([
    DEntry(id: "live:t:42:stopped", kind: "assistant", text: "Stopped", at: 1),
    t("1"),
    DEntry(id: "live:t.1", kind: "assistant", text: "Cached", at: 2),
    DEntry(id: "tmp", kind: "assistant", text: "Writing", at: 3, live: true)
], running: true)
if partials.map(\.id) != ["live:t:42:stopped", "fold:1"] { print("partial replies", partials); bad += 1 }
if case .fold(let f)? = partials.last, !f.live { print("partial hid the running tool"); bad += 1 }
// A new internal turn has no visible reply. Every streaming prefix keeps the same anchor.
var internalNote = DEntry(id: "hidden", kind: "user", text: "resume", at: 4)
internalNote.agentOnly = true
let mixed = [thought("a", "Checking"), t("b"), thought("c", "Reading"), t("d"),
             DEntry(id: "blank", kind: "assistant", text: " ", at: 3), internalNote, thought("e", "Resumed"), t("f")]
for n in 1...mixed.count {
    let rows = DataFold.rows(Array(mixed.prefix(n)), running: true)
    if rows.map(\.id) != ["fold:a"] { print("prefix", n, rows); bad += 1 }
}
if case .fold(let f)? = DataFold.rows(mixed, running: false).first, f.items.map(\.id) != ["a","b","c","d","e","f"] { bad += 1 }
for kind in ["assistant", "user", "ask", "note"] {
    let boundary = DEntry(id: "visible", kind: kind, text: "See [report](https://example.com)", at: 5)
    let ids = DataFold.rows(mixed + [boundary, t("g")], running: false).map(\.id)
    if ids != ["fold:a", "visible", "fold:g"] { print(kind, ids); bad += 1 }
}
// a shut thought's line (#1325), held to the desktop's table
struct Line: Decodable { var text: String; var line: String }
for l in try JSONDecoder().decode([Line].self, from: Data(contentsOf: URL(fileURLWithPath: "thought_lines.json"))) where DataFold.thoughtLine(l.text) != l.line { print("thought want \(l.line) got \(DataFold.thoughtLine(l.text))"); bad += 1 }
print("\(cases.count) labels, \(bad) wrong"); exit(bad == 0 ? 0 : 1)
SW
$M "$MAC_HOST" "cd $D && DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer xcrun swiftc -o fold $(for f in $SRC; do printf '%s.swift ' "$f"; done)stubs.swift main.swift 2>&1 | grep -E 'error' | head -20; ./fold"
