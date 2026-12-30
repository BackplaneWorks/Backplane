import Foundation

// The phone's own outbox (docs/PHONE-DATA.md, `thread.queue`): a message written while the app's socket is down waits here, on disk, not in the
// conversation. The queue strip draws it as an `Unsent` row with Edit and Remove; once connected the app sends each, oldest first, with its clientId
// (message.send with a clientId posts once, so a send cut off and repeated is one message) and drops it when the hub answers.
// Pure: no UI, no socket (test: Tests/OutboxTests.swift, an XCTest; scripts/mobile/ios-outbox-test.sh). Android: Outbox.kt.

/// A strip row in the hub's shape (`thread.queue` rows): `{msg, tag, text, buttons:[{label, action, value}]}`.
struct DQueueButton: Codable, Equatable, Hashable {
    var label: String
    var action: String
    var value: String
    enum CodingKeys: String, CodingKey { case label, action, value }
    init(label: String, action: String, value: String) { self.label = label; self.action = action; self.value = value }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        label = (try? c.decode(String.self, forKey: .label)) ?? ""; action = (try? c.decode(String.self, forKey: .action)) ?? ""; value = (try? c.decode(String.self, forKey: .value)) ?? ""
    }
}
struct DQueueRow: Codable, Hashable, Identifiable {
    var msg: String
    var tag: String
    var text: String
    var buttons: [DQueueButton]
    var delivery: DDelivery? = nil
    var id: String { msg }
    var preview: String {
        guard delivery?.failed == true,
              let edit = buttons.first(where: { $0.action == "o-edit" }),
              let separator = edit.value.firstIndex(of: "\u{1f}") else { return text }
        return Outbox.firstLine(String(edit.value[edit.value.index(after: separator)...]))
    }
    enum CodingKeys: String, CodingKey { case msg, tag, text, buttons, delivery }
    init(msg: String, tag: String, text: String, buttons: [DQueueButton]) { self.msg = msg; self.tag = tag; self.text = text; self.buttons = buttons }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        msg = (try? c.decode(String.self, forKey: .msg)) ?? ""; tag = (try? c.decode(String.self, forKey: .tag)) ?? ""; text = (try? c.decode(String.self, forKey: .text)) ?? ""
        buttons = (try? c.decode([DQueueButton].self, forKey: .buttons)) ?? []
        delivery = try? c.decode(DDelivery.self, forKey: .delivery)
    }
}

/// The keyed status embedded in a held queue row.
struct DDelivery: Codable, Hashable {
    let state: String
    let label_key: String
    let args: [DPresenceArg]

    var failed: Bool { state == "failed_to_send" }

    func line(bot: String? = nil, machine: String? = nil) -> String? {
        var values = DPresenceArg.vars(args)
        // Thread sends may put the destination machine in the bot slot.
        if let bot, values["bot"] != nil { values["bot"] = bot }
        if let machine, values["machine"] != nil { values["machine"] = machine }
        return DPresenceArg.line(label_key, values: values)
    }
}

/// A text sent while connected is here too until the hub has answered, so it outlives the app. `going` are those: their bubble stands in the thread, so they
/// have no row and do not go a second time.
struct Outbox: Codable, Equatable {
    /// `replyTo`: the message it answers, as `message.send` takes it (`{id, text}`, feature `reply`); nil for a plain message (and in an older outbox file)
    /// `voice`: the mark of a dictated one, as JSON
    struct Item: Codable, Equatable { var thread: String; var text: String; var clientId: String; var replyTo: [String: String]? = nil; var voice: String? = nil
        /// What `message.send` takes, the same at every try: by its clientId the hub knows a message it has posted already.
        var request: [String: Any] {
            var p: [String: Any] = ["thread": thread, "text": text, "clientId": clientId]
            if let replyTo { p["replyTo"] = replyTo }
            if let voice, let v = (try? JSONSerialization.jsonObject(with: Data(voice.utf8))) as? [String: Any] { p["voice"] = v }
            return p
        }
    }
    /// oldest first: the order they were written, and the order they go
    private(set) var items: [Item] = []

    /// The buttons of the app's own rows: handled on the phone, never sent to `queue.act`.
    static let edit = "u-edit", remove = "u-remove"
    static let tag = "Unsent"

    init(items: [Item] = []) { self.items = items }

    /// Keep a message. An empty text, or a clientId already kept, changes nothing.
    mutating func push(thread: String, text: String, clientId: String, replyTo: [String: String]? = nil, voice: String? = nil) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, !clientId.isEmpty, !items.contains(where: { $0.clientId == clientId }) else { return }
        items.append(Item(thread: thread, text: t, clientId: clientId, replyTo: replyTo, voice: voice))
    }
    /// Take one out (Remove, or Edit, whose text goes back into the draft); nil when it is not here.
    @discardableResult mutating func remove(_ clientId: String) -> Item? {
        guard let i = items.firstIndex(where: { $0.clientId == clientId }) else { return nil }
        return items.remove(at: i)
    }
    /// A button press can reach the main actor after reconnection started sending this row.
    mutating func takeUnsent(_ id: String, thread: String, going: Set<String>) -> Item? {
        guard !going.contains(id), items.contains(where: { $0.clientId == id && $0.thread == thread }) else { return nil }
        return remove(id)
    }
    /// The hub took it (or refused it): it leaves the outbox.
    mutating func sent(_ clientId: String) { remove(clientId) }
    /// What to send next: the oldest of all threads.
    var next: Item? { items.first }
    /// The same, but not of these threads: a message with pictures still goes first there.
    func next(behind: Set<String>, going: Set<String> = []) -> Item? { items.first { !behind.contains($0.thread) && !going.contains($0.clientId) } }
    var isEmpty: Bool { items.isEmpty }
    func has(_ thread: String) -> Bool { items.contains { $0.thread == thread } }

    /// A thread's rows for the strip, oldest first, in the hub's row shape.
    func rows(_ thread: String, going: Set<String> = []) -> [DQueueRow] {
        items.filter { $0.thread == thread && !going.contains($0.clientId) }.map {
            DQueueRow(msg: $0.clientId, tag: Self.tag, text: Self.firstLine($0.text),
                      buttons: [DQueueButton(label: "Edit", action: Self.edit, value: $0.clientId), DQueueButton(label: "Remove", action: Self.remove, value: $0.clientId)])
        }
    }
    /// The hub's own words for a row (session/composer.rs `queue_json`): the first line that is not blank, 200 characters at most.
    static func firstLine(_ t: String) -> String {
        String((t.split(separator: "\n", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? "").prefix(200))
    }
    /// The draft with a message's text put back: the text alone, or after what is there, a blank line between.
    static func draft(_ draft: String, adding text: String) -> String {
        let d = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        return d.isEmpty ? text : draft.replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression) + "\n\n" + text
    }

    // MARK: disk
    func encoded() -> Data { (try? JSONEncoder().encode(self)) ?? Data("{\"items\":[]}".utf8) }
    /// What was saved; an unreadable file is an empty outbox.
    static func decoded(_ d: Data?) -> Outbox { d.flatMap { try? JSONDecoder().decode(Outbox.self, from: $0) } ?? Outbox() }
}

/// Draft keys of the text fields that belong to no thread (a new thread's text, a room's post): the computer, a space, what is written. Pure (test: OutboxTests).
enum BoxDraft {
    // A failed batch leaves every staged movie in the sheet for Retry.
    @MainActor static func uploadVideos<T>(_ movies: [URL], upload: (URL) async throws -> T,
                                          remove: (URL) -> Void) async rethrows -> [T] {
        var uploaded: [T] = []
        for movie in movies { uploaded.append(try await upload(movie)) }
        movies.forEach(remove)
        return uploaded
    }

    static func key(_ hub: String, _ what: String) -> String { hub + " " + what }
    /// What is typed as the answer to an agent's question.
    static func ask(_ thread: String, _ ask: String) -> String { "ask/" + thread + "/" + ask }
    /// Where the words go when their question is closed: with it when it was answered; else to the thread's empty message field, or they stay
    /// ("" is the hub's word for no answer: it restarted, or somebody dismissed it).
    enum Closed { case gone, field, stay }
    static func closed(_ answered: String?, field: String) -> Closed {
        if let answered, !answered.isEmpty { return .gone }
        return field.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? .field : .stay
    }
    /// The answers kept for `thread` whose question its page does not show (`shown`, their ids): it was closed while this phone was away, and the hub sends only
    /// open ones. A linked computer's thread (`~`) never lists its questions, so nothing is known there.
    static func closedAway(_ hub: String, _ thread: String, shown: some Collection<String>, _ keys: some Sequence<String>) -> [String] {
        let own = key(hub, ask(thread, ""))
        return thread.contains("~") ? [] : keys.filter { $0.hasPrefix(own) && !shown.contains(String($0.dropFirst(own.count))) }.sorted()
    }
    /// The ones of `hub` among all draft keys: they go when it is forgotten (a thread's draft has no space in its key).
    static func of(_ hub: String, _ keys: some Sequence<String>) -> [String] { keys.filter { $0.hasPrefix(hub + " ") } }
    /// `thread.create`'s clientId: made at the first Start and kept beside the text until the thread is there, so a Start pressed again after a lost
    /// answer, also in an app started anew, names the thread already made. Also whether `pics` (the pictures' sizes) are the first Start's.
    static func start(_ box: String, pics: [Int], get: (String) -> String?, put: (String, String) -> Void, fresh: () -> String) -> (id: String, samePics: Bool) {
        let sizes = pics.map(String.init).joined(separator: ",")
        guard let kept = get(idKey(box)), !kept.isEmpty else { let id = fresh(); put(idKey(box), id + " " + sizes); return (id, true) }
        let p = kept.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        return (p[0], p.last == sizes)
    }
    static func idKey(_ box: String) -> String { box + " id" }
    /// The person took every word out: what is typed next is another thread, so the id goes; not while a Start is on its way (its answer decides).
    static func emptied(_ old: String, _ new: String, starting: Bool) -> Bool { !old.isEmpty && new.isEmpty && !starting }
    /// The hub made this thread at an earlier Start, with `first` as its message (nil: it was made now): the words it has not got, for its draft.
    static func left(_ text: String, first: String?) -> String? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first, !t.isEmpty, t != first.trimmingCharacters(in: .whitespacesAndNewlines) else { return nil }
        return t
    }
    /// What New thread still says of a failed Start: that there was no line goes once there is one again, any other reason stays.
    static func still(_ error: String, online: Bool) -> String { online && error == "Offline" ? "" : error }
    /// Where a pressed Start waits (StartWait): among the drafts, beside its text, so it goes with them when the computer is forgotten.
    static func waitKey(_ box: String) -> String { box + " wait" }
    static func waiting(_ hub: String, _ keys: some Sequence<String>) -> [String] { of(hub, keys).filter { $0.hasSuffix(" wait") }.map { String($0.dropLast(5)) } }
}

/// A pressed Start the hub has not answered yet (New thread), kept beside its text and id (BoxDraft). It goes by itself when the phone is connected, until
/// the person takes it back or changes anything, or it is too old: then the sheet asks. Pure (test: OutboxTests). Android: Outbox.kt.
struct StartWait: Codable, Equatable {
    /// When it was pressed, by this phone's clock, ms.
    var at: Int
    /// The pairing it was pressed for, as a hash: a computer paired anew at the same address is another one.
    var mark: String
    var project: String
    /// What it runs with (DNewThreadChoice.params).
    var choice: [String: String]
    /// Its pictures' sizes: they are in memory only, so an app started anew has them no more.
    var pics: [Int]
    /// It was on its way once, so the thread may be there.
    var left = false
    /// How long it goes by itself, ms: half an hour.
    static let lasts = 30 * 60_000
    /// May it go without being asked? `once`: this hub answers a repeated Start with the thread already made (feature `startOnce`); an older one could make a second,
    /// and so could another machine (`~` in the project: it is made there), whose version this hub does not say.
    func goes(_ now: Int, mark: String, pics: [Int], once: Bool) -> Bool { now >= at && now <= at + Self.lasts && mark == self.mark && pics == self.pics && (!left || (once && !project.contains("~"))) }
    var encoded: String { (try? JSONEncoder().encode(self)).map { String(decoding: $0, as: UTF8.self) } ?? "" }
    static func decoded(_ s: String?) -> StartWait? { s.flatMap { try? JSONDecoder().decode(StartWait.self, from: Data($0.utf8)) } }
}
