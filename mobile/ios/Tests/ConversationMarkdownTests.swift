// Compile as main.swift with ConversationMarkdown.swift and DataLinkGrammar.swift.
import Foundation

precondition(dSplitCells("| | 東京 | | 0 |") == ["", "東京", "", "0"])
precondition(dSplitCells("|") == [""])
precondition(dSplitCells(#"A\|B | `a|b` | 3"#) == ["A|B", "`a|b`", "3"])
precondition(parseBlocks(["plain", "continued", "", "```swift", "a | b"]) ==
    [.p("plain\ncontinued"), .code(lang: "swift", text: "a | b")])
precondition(parseBlocks(["See ![scope](/blob/a) here"]) ==
    [.p("See"), .image(alt: "scope", url: "/blob/a"), .p("here")])

let heading = ["| Part | Notes | Qty |", "| --- | :---: | ---: |"]
let lines = (1...80).map { "| R\($0) | Verify the pull-up before assembly | 2 |" }
let expected = (1...80).map { ["R\($0)", "Verify the pull-up before assembly", "2"] }
let intro = Array(repeating: ["Review the following parts and confirm the values against the schematic.", ""], count: 20).flatMap { $0 }
precondition(ConversationMarkdown.wrapInitially("read()\nwait()\nreturn result"))
precondition(!ConversationMarkdown.wrapInitially(String(repeating: "x", count: 641)))
precondition(!ConversationMarkdown.wrapInitially(Array(repeating: "log()", count: 9).joined(separator: "\n")))
precondition(ConversationMarkdown.columnWidth(columns: 4, compact: true, size: 14) == 132)
precondition(ConversationMarkdown.columnWidth(columns: 4, compact: true, size: 32) == 240)
precondition(ConversationMarkdown.columnWidth(columns: 3, compact: true, size: 14) == 240)
precondition(ConversationMarkdown.columnWidth(columns: 4, compact: false, size: 14) == 240)
let start = Date()
for end in 1...80 {
    let result = parseBlocks(intro + heading + Array(lines.prefix(end)))
    precondition(result.last == .table(head: ["Part", "Notes", "Qty"], aligns: [0, 1, 2], rows: Array(expected.prefix(end))))
}
print("Markdown checks passed, 80 growing replies in \(Date().timeIntervalSince(start) * 1000) ms")
