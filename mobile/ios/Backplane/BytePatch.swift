import Foundation

/// What the hub sends in place of bytes this phone holds nearly all of (docs/PHONE-DATA.md, Byte patches): copies out of them and new bytes.
/// Nothing here knows what the bytes mean, and they are used only when the hash of the whole is right. Compiled alone by its test.
enum BytePatch {
    /// The name both sides give bytes: FNV-1a, 64 bits, 16 hex digits (the hub's `bytepatch::id`, a 3D model's id).
    static func id(_ d: Data) -> String {
        var h: UInt64 = 0xcbf29ce484222325
        d.withUnsafeBytes { for b in $0 { h = (h ^ UInt64(b)) &* 0x100000001b3 } }
        let s = String(h, radix: 16)
        return String(repeating: "0", count: 16 - s.count) + s
    }
    private static let most = 64 << 20
    /// `ops`: an offset and a length (two numbers) of `held`, or new bytes (a string, a Data). Nil: not a patch of these bytes, or not `hash`.
    static func apply(_ held: Data, _ ops: [Any], _ hash: String) -> Data? {
        var out = Data(capacity: held.count + 1024), i = 0
        while i < ops.count {
            if let s = ops[i] as? String { out.append(contentsOf: s.utf8); i += 1 }
            else if let d = ops[i] as? Data { out.append(d); i += 1 }
            else if let at = ops[i] as? Int, i + 1 < ops.count, let n = ops[i + 1] as? Int {
                guard at >= 0, n >= 0, at <= held.count, n <= held.count - at, out.count + n <= most else { return nil }
                out.append(held.subdata(in: held.startIndex + at ..< held.startIndex + at + n)); i += 2
            } else { return nil }
        }
        return id(out) == hash ? out : nil
    }
    /// Only slice a four-field reply with an object result. Extra fields after
    /// the result would be part of the slice. Leave those to the parsed fallback.
    static func objectResult(_ frame: Data, id: Int, reply: [String: Any]) -> Data? {
        guard reply.count == 4, reply["result"] is NSDictionary else { return nil }
        return result(frame, id: id)
    }
    /// The result's own bytes in a reply's frame, as the hub wrote it; nil for a frame of another form.
    static func result(_ frame: Data, id: Int) -> Data? {
        let head = Data("{\"t\":\"reply\",\"id\":\(id),\"ok\":true,\"result\":".utf8)
        guard frame.count > head.count, frame.starts(with: head), frame.last == UInt8(ascii: "}") else { return nil }
        return frame.subdata(in: frame.startIndex + head.count ..< frame.endIndex - 1)
    }
    /// A patch's parts, when a result is one (`{"from":…`): any other result is not parsed here.
    static func parts(_ result: Data) -> (ops: [Any], hash: String)? {
        guard result.starts(with: Data("{\"from\":".utf8)), let o = (try? JSONSerialization.jsonObject(with: result)) as? [String: Any],
              let ops = o["patch"] as? [Any], let hash = o["hash"] as? String else { return nil }
        return (ops, hash)
    }
}

/// The frame of the 3D model received last, so that the next one can be a patch of it. For one queue.
final class HeldModel: @unchecked Sendable {
    private var key = "", frame: Data?
    func clear() { key = ""; frame = nil }
    /// The frame to read in place of `d` (`o` is what it holds): itself, or the whole one its patch gives (`patched`). Nil: the patch does
    /// not fit; it is dropped, and the whole model is to be asked for.
    func take(_ d: Data, _ o: [String: Any]) -> (frame: Data, patched: Bool)? {
        let of = o["key"] as? String ?? ""
        guard let ops = o["patch"] as? [Any] else {
            if o["mesh"] != nil, o["part"] == nil, o["parts"] == nil { key = of; frame = d }
            return (d, false)
        }
        guard key == of else { return nil }
        frame = frame.flatMap { BytePatch.apply($0, ops, o["hash"] as? String ?? "") }
        return frame.map { ($0, true) }
    }
}

/// A reply that is read again and again (the sidebar's sections), held as the hub sent it so that the next one can be a patch of it.
@MainActor final class HeldReply {
    private var held: Data?
    /// `ask`: the request, with `have` (the name of the reply held, "" for none). A patch that does not fit is forgotten and the whole
    /// asked for, once. An older hub sends the whole each time.
    func read(_ ask: (_ have: String) async throws -> Data) async throws -> Data {
        let base = held
        let r = try await ask(base.map(BytePatch.id) ?? "")
        guard let p = BytePatch.parts(r) else { held = r; return r }
        if let base, let d = BytePatch.apply(base, p.ops, p.hash) { held = d; return d }
        held = nil
        let all = try await ask("")
        guard BytePatch.parts(all) == nil else { throw CocoaError(.coderInvalidValue) }
        held = all
        return all
    }
}
