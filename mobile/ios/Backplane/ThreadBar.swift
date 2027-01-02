import Foundation

/// What a chat's bar holds where the system stands it at the side (an iPhone Duo folded, and open on its side), from the top down. The order never changes, so
/// a button keeps its place from chat to chat; what is missing on a page leaves no gap. The rest is in the system's "…" menu.
/// Nothing that the page already shows: New and Focus stand in the list beside it when the phone is open, and the composer has Stop until something is typed.
enum ThreadBar {
    enum Item: String, CaseIterable { case viewer, find, new, focus, terminal, buy, stop }

    struct Page: Equatable {
        /// What the hub offers here.
        var viewer = false, find = false, terminal = false, buy = false
        /// The uberbot's chat; a project's thread. Another bot's chat is neither.
        var uber = false, project = false
        /// The list, or its slim rail, stands beside the page.
        var listBeside = false
        var running = false, draft = false
    }

    static func items(_ p: Page) -> [Item] {
        Item.allCases.filter {
            switch $0 {
            case .viewer: p.viewer
            case .find: p.find
            case .new: (p.uber || p.project) && !p.listBeside
            case .focus: p.uber && !p.listBeside
            // the uberbot's chat has New and Focus in this place; its Terminal is in "…" then
            case .terminal: p.terminal && !(p.uber && !p.listBeside)
            case .buy: p.buy
            case .stop: p.running && p.draft
            }
        }
    }
}
