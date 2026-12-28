import Foundation

// What the Metal viewer reads of a data/1 viewer: plain data, no decisions. (Everything else the old server-drawn screens carried is gone.)

struct SheetRow: Decodable, Hashable {
    let label, value: String
    let on, loop: Bool
    // its sheet symbol on the sheet on show ("x0 y0 x1 y1" mm), when it is
    // directly under it: a tap there opens it
    let box: String?
}

struct ReviewPin: Decodable, Hashable {
    let id: String
    let x, y: Double
    let resolved: Bool
    let count: Int
}

struct ReviewComments: Decodable {
    let pins: [ReviewPin]
}

struct Viewer: Decodable {
    let open, key, layers: String
    let bg: UInt32
    let fade: Int
    let margin, zmin, zmax, tap: Float
    let top, bottom: [Int]
    let slab: UInt32
    let fov: Float
    let picked: String
    // Each layer's colour on the viewer's ground.
    let look: [UInt32]?
    // Schematic sheets and hidden layers (one bit each).
    let sheets: [SheetRow]?
    let off: UInt32?
    // Dimmed layers (one bit each) and the layer drawn last (255 for none).
    let dim: UInt32?
    let lift: Int?
    // the review comments' pins on the file on show
    let comments: ReviewComments?
}
