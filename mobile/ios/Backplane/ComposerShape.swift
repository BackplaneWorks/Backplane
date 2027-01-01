import CoreGraphics

// The thread's composer: one row at every size, so the conversation has the height. Memory, context and usage have no row of their own (the ring round the
// model, the line over the composer when it matters, the + menu and the Usage & Models sheet). No UIKit and no SwiftUI here: Tests/ComposerShapeTests.swift
// runs it.

struct ComposerShape: Equatable {
    /// How wide the composer is, in steps: a pane that slides to a new width redraws it only when a step is passed.
    enum Room: Int, Comparable {
        case narrow, medium, wide
        static func < (a: Room, b: Room) -> Bool { a.rawValue < b.rawValue }
    }
    /// The model's name and use on a chip; its maker's mark alone; or a line of the + menu.
    enum Model { case chip, mark, menu }

    static let markWidth: CGFloat = 340, chipWidth: CGFloat = 560
    /// A button's or an empty field's height. The press area is 44 (`dTapSquare`): the row's padding and the gaps are its other 4 pt.
    static let item: CGFloat = 40, gap: CGFloat = 4, pad: CGFloat = 2
    /// The line over it, when there is one.
    static let line: CGFloat = 36

    static func room(_ width: CGFloat) -> Room { width >= chipWidth ? .wide : width >= markWidth ? .medium : .narrow }

    let model: Model
    /// The mic and Send share one place: the mic while there is nothing to send.
    let swaps: Bool

    init(room: Room, typing: Bool) {
        // half an open Duo while typing: the words have the room
        model = room == .wide ? .chip : room == .narrow && typing ? .menu : .mark
        swaps = room != .wide
    }

    /// A software keyboard is up. A hardware keyboard's bar (55 to 69 pt) is not one, and a keyboard going away with a fade says an empty frame.
    static func typing(keyboard: CGRect, screen: CGRect) -> Bool {
        keyboard.width > 0 && keyboard.height > 0 && screen.maxY - keyboard.minY >= 120
    }
}
