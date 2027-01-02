import CoreGraphics

// Who gets the height of a conversation's page: a plain stack gave every panel its full height, so a keyboard, an open panel and a long draft together
// were taller than the page, and it ran over at both ends: the title off the top, the composer's buttons under the keyboard, no chat between them.
// Here the head and the composer's row come first, then the least of the chat, then the draft, then the panels, which scroll in what is left.
// No UIKit and no SwiftUI here: Tests/ThreadRoomTests.swift runs it. ThreadStack.swift lays the page out by it.

struct ThreadRoom: Equatable {
    /// The chat never gives this up to a panel or a draft: three tenths of the page, and no more than about seven lines.
    static func chatFloor(_ height: CGFloat) -> CGFloat { min(180, max(0, height) * 0.3) }
    /// A panel's one line: what the ones under the title keep when one over the composer needs the room.
    static let line: CGFloat = 44
    /// The composer's share of the page; a longer draft scrolls in it.
    static let composerShare: CGFloat = 0.36

    var head: CGFloat = 0, above: CGFloat = 0, chat: CGFloat = 0, below: CGFloat = 0, composer: CGFloat = 0

    /// `above` and `below`: the panels' whole heights. `composer`: with the whole draft (its own limit of lines counted); `least`: with one line of it.
    init(height: CGFloat, head: CGFloat, above: CGFloat, below: CGFloat, composer: CGFloat, least: CGFloat) {
        let full = max(0, height), least = min(least, composer)
        self.head = head
        let room = max(0, full - head), floor = Self.chatFloor(full)
        var draft = min(composer, max(least, full * Self.composerShare))
        // panels and a long draft at once: the draft gives first, down to three fifths of it
        let short = above + below - (room - draft - floor)
        if short > 0 { draft = max(least, draft * 0.6, draft - short) }
        self.composer = draft
        let panels = max(0, room - draft - floor)
        // the ones over the composer ask something or hold a field: the ones under the title give them all but a line, and that too when it is most of it
        self.below = min(below, max(panels - min(above, Self.line), panels * 0.6))
        self.above = min(above, panels - self.below)
        chat = max(0, room - draft - self.above - self.below)
    }
}
