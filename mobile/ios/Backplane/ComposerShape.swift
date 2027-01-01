import CoreGraphics

// The thread's composer: how much of the screen it takes, and where the model's button is. The rule is the conversation's: while the keyboard is up, on a
// short screen and wherever the width allows, everything is one row; memory, context and usage never have a row of their own (they are in the + menu and
// the Usage & Models sheet). No UIKit and no SwiftUI here: Tests/ComposerShapeTests.swift runs it.

struct ComposerShape: Equatable {
    /// How wide the composer is, in steps: a pane that slides to a new width redraws it only when a step is passed.
    enum Room: Int, Comparable {
        case narrow, medium, wide
        static func < (a: Room, b: Room) -> Bool { a.rawValue < b.rawValue }
    }
    /// The model's name and use on a chip; its maker's mark alone; or a line of the + menu.
    enum Model { case chip, mark, menu }

    /// The mark's: a folded Duo, whose 466 pt screen leaves 382 beside its camera, has the model in reach (a tap the picker, held the favorites).
    static let markWidth: CGFloat = 376, chipWidth: CGFloat = 560
    /// A button's or an empty field's height. The press area is 44 (`dTapSquare`): the row's padding and the gaps are its other 4 pt.
    static let item: CGFloat = 40, gap: CGFloat = 4, pad: CGFloat = 2

    static func room(_ width: CGFloat) -> Room { width >= chipWidth ? .wide : width >= markWidth ? .medium : .narrow }

    /// One row: +, the model, the field, the mic or Send. Else the field over them.
    let row: Bool
    let model: Model
    /// The context as the colour of the composer's top line, which takes no height. Nothing at all while typing or on a short screen.
    let meter: Bool
    /// The mic and Send share one place: the mic while there is nothing to send.
    let swaps: Bool

    init(room: Room, typing: Bool, dense: Bool) {
        row = typing || dense || room == .wide
        model = !row || room == .wide ? .chip : room == .medium ? .mark : .menu
        meter = !typing && !dense
        swaps = row && room != .wide
    }

    /// A software keyboard is up. A hardware keyboard's bar (55 to 69 pt) is not one, and a keyboard going away with a fade says an empty frame.
    static func typing(keyboard: CGRect, screen: CGRect) -> Bool {
        keyboard.width > 0 && keyboard.height > 0 && screen.maxY - keyboard.minY >= 120
    }
}
