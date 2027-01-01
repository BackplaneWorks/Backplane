import CoreGraphics
import Foundation

// The favorite models a long press on the composer's model shows: what the rows say, where the menu stands and what one touch does
// (slide onto a row and let go). The list is the hub's (`thread.picker`'s `favorites`, the setting `models.favorites`, the same on every machine).
// No UIKit and no SwiftUI here: Tests/FavoriteModelsTests.swift runs it on test/mobile/favorite_models_cases.json, which Android and the web read too.

/// A starred model as the hub lists it for a thread.
struct DFavorite: Decodable, Equatable {
    var provider: String, model: String, label: String, note: String, why: String, ok: Bool
    var key: String { provider + "/" + model }
    enum CodingKeys: String, CodingKey { case provider, model, label, note, why, ok }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        provider = s(.provider); model = s(.model); label = s(.label); note = s(.note); why = s(.why)
        ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true
    }
}

struct FavoriteRow: Equatable {
    let provider: String, model: String
    /// "Opus 5.5": the first part of the hub's note, else the model's id.
    let name: String
    /// Why it cannot be picked; else its id when another row has the same name.
    let sub: String
    /// The model the thread is on.
    let on: Bool
    let ok: Bool
    var key: String { provider + "/" + model }

    static func list(_ favorites: [DFavorite], provider: String, model: String) -> [FavoriteRow] {
        let names = favorites.map { f -> String in
            let first = f.note.components(separatedBy: " · ").first?.trimmingCharacters(in: .whitespaces) ?? ""
            return first.isEmpty ? (f.label.isEmpty ? f.model : f.label) : first
        }
        return favorites.enumerated().map { i, f in
            let twin = names.enumerated().contains { $0.offset != i && $0.element == names[i] }
            return FavoriteRow(provider: f.provider, model: f.model, name: names[i], sub: !f.ok ? f.why : twin ? f.model : "",
                               on: f.provider == provider && f.model == model, ok: f.ok)
        }
    }
}

/// Where the menu stands: over the chip and clear of the finger, whole on the screen; longer than its room, it scrolls.
struct FavoritePlace: Equatable {
    static let width: CGFloat = 260, margin: CGFloat = 8, gap: CGFloat = 10, pad: CGFloat = 4
    /// The half row says that there is more.
    static let most: CGFloat = 8.5
    /// The strip at the top and bottom where a held finger scrolls.
    static let edge: CGFloat = 26, speed: CGFloat = 420

    let frame: CGRect
    /// Over the chip: its first row is the lowest, next to the finger, as the system's own menus do.
    let above: Bool
    let rows: Int
    let row: CGFloat
    var scroll: CGFloat { max(0, CGFloat(rows) * row + 2 * Self.pad - frame.height) }
    /// Where the scrolling starts: with the first row next to the finger.
    var start: CGFloat { above ? scroll : 0 }

    /// `box`: what of the window is free (its safe area); `rows`: how many lines, the empty and the loading one too.
    init(box: CGRect, anchor: CGRect, rows: Int, row: CGFloat) {
        let n = max(1, rows), want = min(CGFloat(n), Self.most) * row + 2 * Self.pad
        let over = anchor.minY - Self.gap - (box.minY + Self.margin), under = box.maxY - Self.margin - (anchor.maxY + Self.gap)
        above = over >= min(want, 3 * row) || over >= under
        let height = max(row, min(want, above ? over : under)), wide = min(Self.width, box.width - 2 * Self.margin)
        let x = max(box.minX + Self.margin, min(anchor.minX, box.maxX - Self.margin - wide))
        frame = CGRect(x: x, y: above ? anchor.minY - Self.gap - height : anchor.maxY + Self.gap, width: wide, height: height)
        self.rows = n; self.row = row
    }

    /// A row's place from the top, and back.
    func slot(_ i: Int) -> Int { above ? rows - 1 - i : i }
    func row(at p: CGPoint, offset: CGFloat) -> Int? {
        guard frame.contains(p) else { return nil }
        let y = p.y - frame.minY - Self.pad + offset
        guard y >= 0, y < CGFloat(rows) * row else { return nil }
        return slot(Int(y / row))
    }
    /// How fast a finger held there scrolls, in points a second: up is negative, 0 away from the edges and where nothing is left to show.
    func scrolls(at p: CGPoint, offset: CGFloat) -> CGFloat {
        guard scroll > 0, frame.contains(p) else { return 0 }
        let top = p.y - frame.minY, bottom = frame.maxY - p.y
        if top < Self.edge, offset > 0 { return -Self.speed * (1 - top / Self.edge) }
        if bottom < Self.edge, offset < scroll { return Self.speed * (1 - bottom / Self.edge) }
        return 0
    }
}

/// One touch: held on the chip until the menu came, then slid and let go.
struct FavoriteTouch: Equatable {
    enum Lines: Equatable { case loading, none, rows([Bool]) /* which can be picked */ }
    enum End: Equatable { case pick(Int), full, cancel, stay }
    /// A finger that holds still still trembles this much.
    static let slop: CGFloat = 10

    let from: CGPoint
    private(set) var moved = false
    private(set) var hover: Int?
    private var over = false

    init(from: CGPoint) { self.from = from }

    /// The finger is at `p`, or the rows moved under it; true when another row is lit now (a tick).
    mutating func move(_ p: CGPoint, _ place: FavoritePlace, _ lines: Lines, offset: CGFloat) -> Bool {
        if hypot(p.x - from.x, p.y - from.y) > Self.slop { moved = true }
        let was = hover
        over = place.frame.contains(p)
        let at = moved ? place.row(at: p, offset: offset) : nil
        switch lines {
        case .loading: hover = nil
        case .none: hover = at
        case .rows(let ok): hover = at.flatMap { ok.indices.contains($0) && ok[$0] ? $0 : nil }
        }
        return hover != nil && hover != was
    }
    /// What letting go does: always what is lit, never what came under the finger since.
    func end(_ lines: Lines) -> End {
        if let hover { return lines == .none ? .full : .pick(hover) }
        return !moved || lines == .loading && over ? .stay : .cancel
    }
}
