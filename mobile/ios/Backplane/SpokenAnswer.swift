import Foundation

/// What is left to say of one answer, while it may still be growing. The pieces said one after another are the words `Briefing.spoken` makes of the whole
/// answer, its limit counted over all of them. No piece is kept: the next one is worked out from the newest text when the voice is free, so a text the hub
/// replaced is said as it is now, and a stop or a lost connection leaves nothing behind. No UI and no sound here: Tests/SpokenAnswerTests.swift runs it by itself.
struct SpokenAnswer {
    enum Step: Equatable {
        case say(String)
        /// Nothing to say now. The microphone stays closed: more may come, or a piece is being said.
        case wait
        /// The answer is over and all of it was said: only now may the person be listened to again.
        case end
    }
    private var text = ""
    /// The lines the voice was given.
    private var said: [String] = []
    private var speaking = false, closed = false, over = false, stopped = false

    /// The answer as far as it is written, always from its start and in whole lines.
    mutating func grew(_ t: String) { if !over { take(t) } }
    /// The turn is over and this is its answer. Without a `grew` before it (a hub that sends no paragraphs) it is said in one piece.
    mutating func done(_ t: String) { take(t); over = true }
    /// Whether `t` is this answer, further written or with a word masked since: nothing that was said of it is missing there.
    func fits(_ t: String) -> Bool { zip(Briefing.lines(text), Briefing.lines(t)).allSatisfy(Self.same) }
    /// The piece `next` gave was said to its end.
    mutating func finished() { speaking = false }
    /// The person pressed, left, or was called: nothing more is said and nothing is listened to, whatever still arrives.
    mutating func stop() { stopped = true }

    /// Asked when the voice is free and whenever something changed. `hidden`: names are hidden now, by Streamer Mode or a Focus.
    mutating func next(hidden: Bool) -> Step {
        if stopped || speaking { return .wait }
        if closed { return over ? .end : .wait }
        if hidden { return over ? close(Briefing.answer(text, hidden: true)) : .wait }
        let lines = Briefing.lines(text), before = said.count
        guard over || lines.joined(separator: " ").count > Briefing.limit else {
            // a longer text may yet be cut at its last sentence, so a line that ends in none ("Three things:") waits for what follows it
            let n = (lines.lastIndex { $0.last.map(Briefing.ends.contains) == true } ?? -1) + 1
            guard n > before else { return .wait }
            said = Array(lines[..<n]); speaking = true
            return .say(lines[before..<n].joined(separator: " "))
        }
        said = lines
        let whole = Briefing.spoken(text)
        if before == 0 { return close(whole) }
        let rest = whole.dropFirst(lines.prefix(before).joined(separator: " ").count).trimmingCharacters(in: .whitespaces)
        if rest.isEmpty { closed = true; return over ? .end : .wait }
        return close(rest)
    }
    private mutating func close(_ t: String) -> Step { closed = true; speaking = true; return .say(t) }
    private mutating func take(_ t: String) {
        // not what was begun but another message: it is said from its start
        if !zip(said, Briefing.lines(t)).allSatisfy(Self.same) { said = []; closed = false }
        text = t
    }
    /// The same line, though a word in it was masked since. The hub puts one dot for each character.
    private static func same(_ a: String, _ b: String) -> Bool {
        if a == b { return true }
        guard a.count == b.count else { return false }
        let dot: Character = "•"
        for (x, y) in zip(a, b) {
            if x != y && x != dot && y != dot { return false }
        }
        return true
    }
}
