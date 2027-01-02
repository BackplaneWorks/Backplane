import Foundation

// The bar at the side of a chat on an iPhone Duo: which buttons, in which order.
func eq(_ a: [ThreadBar.Item], _ b: [ThreadBar.Item], _ what: String) {
    guard a == b else { print("FAIL \(what): \(a.map(\.rawValue)) is not \(b.map(\.rawValue))"); exit(1) }
}
var bub = ThreadBar.Page(viewer: true, find: true, terminal: true, uber: true)
eq(ThreadBar.items(bub), [.viewer, .find, .new, .focus], "the uberbot's chat, folded")
bub.listBeside = true
eq(ThreadBar.items(bub), [.viewer, .find, .terminal], "the uberbot's chat beside the list, which has New and Focus")

var work = ThreadBar.Page(viewer: true, find: true, terminal: true, buy: true, project: true)
eq(ThreadBar.items(work), [.viewer, .find, .new, .terminal, .buy], "a project's thread, folded")
work.running = true
eq(ThreadBar.items(work), [.viewer, .find, .new, .terminal, .buy], "at work with nothing typed: the composer's button is Stop")
work.draft = true
eq(ThreadBar.items(work), [.viewer, .find, .new, .terminal, .buy, .stop], "at work with a draft: the composer's button is Send")
work.listBeside = true
eq(ThreadBar.items(work), [.viewer, .find, .terminal, .buy, .stop], "a project's thread beside the list")

eq(ThreadBar.items(.init(viewer: true, find: true, terminal: true)), [.viewer, .find, .terminal], "another bot's chat")
eq(ThreadBar.items(.init()), [], "a hub that offers none of it")

// whatever a page has, a button never stands before one it followed on another page
for n in 0..<512 {
    let b = (0..<9).map { n >> $0 & 1 == 1 }
    let got = ThreadBar.items(.init(viewer: b[0], find: b[1], terminal: b[2], buy: b[3], uber: b[4], project: b[5], listBeside: b[6], running: b[7], draft: b[8]))
    eq(got, ThreadBar.Item.allCases.filter(got.contains), "the order, page \(n)")
}
print("ThreadBar: ok")
