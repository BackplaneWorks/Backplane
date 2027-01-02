import SwiftUI
import UIKit

// Dictation on the phone (docs/PHONE-DATA.md, "Dictation"). The hub decides everything: what the strip says, where the words go, what a chip does.
// This keeps one number per thread (the mark: where dictated words end, in characters), applies the hub's edits at it (VoiceEdit.swift) and draws the hub's `view`.

struct DVoiceButton: Identifiable, Hashable {
    var id = UUID()
    var label = "", action = "", value = "", tip = ""
    var primary = false
}
struct DVoiceField: Hashable { var name = "", hint = "", value = ""; var secret = false }
struct DVoiceAsk: Hashable {
    var text = "", fixing = false
    var field: DVoiceField?
    var buttons: [DVoiceButton] = []
}
struct DVoiceView: Hashable {
    var on = false, bad = false, autoSend = true
    var status = "", note = "", stop = ""
    var fixes: [DVoiceButton] = []
    var ask: DVoiceAsk?
    var showing: Bool { on || !note.isEmpty || !fixes.isEmpty || ask != nil }
    init() {}
    init(_ o: [String: Any]) {
        on = o["on"] as? Bool ?? false; bad = o["bad"] as? Bool ?? false
        autoSend = o["auto_send"] as? Bool ?? true
        status = o["status"] as? String ?? ""; note = o["note"] as? String ?? ""; stop = o["stop"] as? String ?? ""
        fixes = (o["fixes"] as? [[String: Any]] ?? []).map(DVoiceButton.init)
        if let a = o["ask"] as? [String: Any] {
            var k = DVoiceAsk(text: a["text"] as? String ?? "", fixing: a["fixing"] as? Bool ?? false)
            k.field = (a["field"] as? [String: Any]).map(DVoiceField.init)
            k.buttons = (a["buttons"] as? [[String: Any]] ?? []).map(DVoiceButton.init)
            ask = k
        }
    }
}
extension DVoiceButton {
    init(_ o: [String: Any]) {
        self.init(label: o["label"] as? String ?? "", action: o["action"] as? String ?? "", value: o["value"] as? String ?? "", tip: o["tip"] as? String ?? "", primary: o["primary"] as? Bool ?? false)
    }
}
extension DVoiceField {
    init(_ o: [String: Any]) { self.init(name: o["name"] as? String ?? "", hint: o["hint"] as? String ?? "", value: o["value"] as? String ?? "", secret: o["secret"] as? Bool ?? false) }
}

struct DVoiceRow: Identifiable {
    var id: Int
    var label = "", note = "", tone = ""
    var buttons: [(label: String, action: String, value: String, on: Bool)] = []
    var fields: [DVoiceField] = []
    /// a code to scan (devices.page): one string of "0"/"1" a module row, and the line under it
    var qr: [String] = [], qrnote = ""
    /// the note is a value (a path, an id, a link): what its copy button copies (the hub's `copy`)
    var copy = ""
    /// a rarely needed row (the hub's `adv`): drawn under the page's Advanced fold
    var adv = false
    /// a section header (the hub's `head`): its label alone
    var head = false
    /// an intro row (the hub's `intro`): what this part of the page is
    var intro = false
    /// a row inside the step above it (the hub's `sub`: the sign-in panel under its step)
    var sub = false
    /// a checklist row (the hub's `step`): "done" or "todo"; "" for any other row
    var step = ""
    /// the price of what this row's button makes (the hub's `costCard` on the Machines page's Cloud VM rows): stated, never pressed
    var costCard: DCostCard? = nil
    var machine: MachineSetupDetails? = nil
    var machineID = ""   // machines.page linked row: the label is the machine's name
    /// Whether any of these rows offers a press of `action` (the Machines rows' own Move back, so that the move is offered once).
    static func offers(_ rows: [DVoiceRow], action: String) -> Bool { rows.contains { $0.buttons.contains { $0.action == action } } }
    /// The mark before a checklist row's label: a check when done, an open ring when to do.
    static func stepMark(_ step: String) -> String { step == "done" ? "\u{2713}" : step == "todo" ? "\u{25CB}" : "" }
    /// A note of several lines (each line is one sentence of the catalog): each line in the person's language.
    static func noteText(_ note: String) -> String {
        if !note.contains("\n") { return Tr.t(note) }
        return note.split(separator: "\n", omittingEmptySubsequences: false).map { Tr.t(String($0)) }.joined(separator: "\n")
    }
    /// the hub's `rows` array (voice.page, machines.page, devices.page)
    static func parse(_ v: Any?) -> [DVoiceRow] {
        (v as? [[String: Any]] ?? []).enumerated().map { i, r in
            DVoiceRow(id: i, label: r["label"] as? String ?? "", note: r["note"] as? String ?? "", tone: r["tone"] as? String ?? "",
                      buttons: (r["buttons"] as? [[String: Any]] ?? []).map { ($0["label"] as? String ?? "", $0["action"] as? String ?? "", $0["value"] as? String ?? "", $0["on"] as? Bool ?? false) },
                      fields: (r["fields"] as? [[String: Any]] ?? []).map(DVoiceField.init),
                      qr: r["qr"] as? [String] ?? [], qrnote: r["qrnote"] as? String ?? "", copy: r["copy"] as? String ?? "", adv: r["adv"] as? Bool ?? false, head: r["head"] as? Bool ?? false, intro: r["intro"] as? Bool ?? false, sub: r["sub"] as? Bool ?? false, step: r["step"] as? String ?? "",
                      costCard: WireJSON.decode(r["costCard"], as: DCostCard.self), machine: MachineSetupDetails(r), machineID: r["machine"] as? String ?? "")
        }
    }
}

@MainActor
@Observable
final class VoiceModel {
    private(set) var views: [String: DVoiceView] = [:]
    private(set) var level = 0
    /// The thread whose audio this phone is sending.
    private(set) var active: String?
    private(set) var rows: [DVoiceRow] = []
    /// A caret the hub asked for (characters), with a counter so the composer sets it once.
    private(set) var caret: (thread: String, at: Int, rev: Int) = ("", 0, 0)
    /// What this phone says itself (the microphone was refused), until Close.
    var local: [String: String] = [:]
    @ObservationIgnored private var marks: [String: Int] = [:]
    /// This session's sends while dictating, and the number of the last edit written, per thread (the hub's `Reader::cut`).
    @ObservationIgnored private var cuts: [String: Int] = [:]
    @ObservationIgnored private var seqs: [String: Int] = [:]
    @ObservationIgnored let recorder = VoiceRecorder()
    /// A voice command's draft in its undo window (cmds.rs on the hub): a send goes when it ends, a cancel is gone; and what happened, shown a moment.
    struct Pending { var id: Int; var thread: String; var text: String; var cmd: String }
    private(set) var pending: Pending?
    private(set) var said: (thread: String, text: String, until: Date)?
    /// An end-of-turn countdown running (the hub's `countdown`): the hub sends when it ends unless more is said or Keep talking is pressed.
    private(set) var countdown: (thread: String, until: Date)?
    @ObservationIgnored private var nextPending = 0
    /// What the hub knows of each thread's dictated draft (its `meta` frame), and whether the person typed in it since.
    @ObservationIgnored private var meta: [String: [String: Any]] = [:]
    @ObservationIgnored private var typedIn: Set<String> = []
    /// The message just sent by voice (its thread, client id, words, when, attachments, reply): its bubble offers Undo for a moment.
    private(set) var recent: (thread: String, cid: String, text: String, at: Date, images: [Data], files: [DAttachedFile], selections: [DesignSelection], reply: DReplyRef?)?
    /// Always on (the hub's always.rs), while the app is open: this phone runs it; Settings has it on; why it is paused; the thread open now.
    private(set) var always = false
    private(set) var alwaysWanted = false
    private(set) var alwaysPaused = ""
    /// It listens again once the hub is done with the session before.
    private(set) var alwaysWaits = false
    @ObservationIgnored private var restart: Task<Void, Never>?
    @ObservationIgnored private var session = HubSession()
    @ObservationIgnored private var openThread = ""
    @ObservationIgnored private var resumeAlways = false
    /// Threads whose dictation ends in a send (hold-to-talk let go).
    @ObservationIgnored private var sendsOnEnd: Set<String> = []
    func sendOnEnd(_ thread: String) { sendsOnEnd.insert(thread) }
    /// The thread whose mic button is held to talk; nil once the connection is lost, so letting go does not start another recording.
    @ObservationIgnored var holding: String?
    @ObservationIgnored private var late = LateStop()
    @ObservationIgnored weak var client: DataClient?

    /// Threads whose last dictation did not all reach the hub: the strip says so until it is closed or dictation starts again.
    private var lost: Set<String> = []
    /// The thread whose last words are still on their way, the microphone off.
    private(set) var finishing: String?

    init() {
        recorder.onOff = { [weak self] in self?.micWentOff() }
        recorder.onDone = { [weak self] thread, n, over in self?.uploaded(thread, n, over) }
    }
    /// The recorder ended: until its upload is over the strip says so.
    private func micWentOff() { finishing = recorder.sending ? recorder.thread : nil; if active == recorder.thread { active = nil } }
    /// A recording's upload is over: `n` bytes never arrived; `over`: because the hub had ended the session.
    private func uploaded(_ thread: String, _ n: Int, _ over: Bool) {
        if n > 0 { lost.insert(thread); sendsOnEnd.remove(thread) } // a message held to talk stays in the draft
        if finishing == thread { finishing = nil }
        if !recorder.active, active == thread { active = nil }
        // always on: the hub starts it again a second after a session's end (`audio`); if not, and it is not paused, it was switched off elsewhere
        if over, always { Task { try? await Task.sleep(for: .seconds(3)); if always, !alwaysWaits, !recorder.active, alwaysPaused.isEmpty { always = false } } }
        if views[thread]?.on != true { sendHeld(thread) }
    }
    /// Hold-to-talk let go: the session ended with its last words written and all the sound arrived; the draft goes unless auto-send is disabled.
    private func sendHeld(_ thread: String) {
        guard finishing != thread, sendsOnEnd.remove(thread) != nil else { return }
        guard VoiceEdit.shouldSendHeld(autoSend: views[thread]?.autoSend) else { return }
        var v = meta[thread] ?? [:]; v["via"] = "hold"; command(thread, cmd: "send", cut: 0, o: ["voice": v])
    }
    /// Always-on's stop: the last request goes when the hub has it (a second at most). A session that ends before the hub knows of the stop is started
    /// again by the hub, beside the phone's next one.
    private func tellAlwaysStop() async {
        guard let client else { return }
        let told = Flag(); Task { _ = try? await client.call("voice.stop", [:], as: DEmpty.self); told.on = true }
        for _ in 0..<100 where !told.on { try? await Task.sleep(for: .milliseconds(10)) }
    }
    @MainActor private final class Flag { var on = false }
    /// The hub hears of a stop (nil: always on).
    private func tellStop(_ thread: String?) { guard let client else { return }; Task { _ = try? await client.call("voice.stop", thread.map { ["thread": $0] } ?? [:], as: DEmpty.self) } }
    /// The microphone off, the hub knowing it; what was heard still goes.
    private func micStopped() { recorder.stop(knows: true); micWentOff() }
    /// A recording runs, or its last words are still on their way.
    var dictating: Bool { recorder.active || recorder.sending }
    /// The connection to the hub is gone, and the session with it (the hub ends it when its client goes).
    func down() {
        session.gone(); noWait(); always = false
        let thread = recorder.thread
        guard recorder.active || recorder.sending else { return }
        // always on: nobody may have spoken, and a line that goes for a moment is no news
        if !recorder.always { lost.insert(thread) }
        late.off(thread, now: ProcessInfo.processInfo.systemUptime); if holding == thread { holding = nil }
        recorder.drop(); micWentOff(); sendsOnEnd.remove(thread)
        views[thread]?.on = false; marks[thread] = nil; cuts[thread] = nil; seqs[thread] = nil; level = 0
    }

    func shown(_ thread: String) -> DVoiceView? {
        var v = views[thread] ?? DVoiceView()
        if v.note.isEmpty, let n = local[thread] { v.note = n; v.bad = true }
        if v.note.isEmpty, lost.contains(thread) { v.note = Tr.voice_error(error: Tr.t("the upload did not arrive whole")); v.bad = true }
        if active == thread { v.on = true }
        if finishing == thread { v.on = true; v.status = "Finishing…" }
        if pending?.thread == thread || countdown?.thread == thread || (said?.thread == thread && said!.until > Date()) { return v }
        return v.showing ? v : nil
    }
    func listening(_ thread: String) -> Bool { active == thread || views[thread]?.on == true }

    // MARK: the press
    /// False: the press was the stop of a recording that a lost connection had just ended.
    @discardableResult func press(_ thread: String, draft: String, caret: Int) -> Bool {
        if !listening(thread), late.takes(thread, now: ProcessInfo.processInfo.systemUptime) { return false }
        toggle(thread, draft: draft, caret: caret); return true
    }
    private func toggle(_ thread: String, draft: String, caret: Int) {
        guard let client else { return }
        if finishing == thread { return } // its last words are still on their way
        local[thread] = nil; lost.remove(thread)
        if listening(thread) {
            if active == thread, recorder.stop() { micWentOff() } else { tellStop(thread) }
            return
        }
        guard active == nil, let link = client.link else { return }
        Task {
            switch await recorder.begin(link: link, thread: thread, always: false, tell: { [weak self] in self?.tellStop(thread) }) {
            case .refused: local[thread] = "Microphone access is off for Backplane. Turn it on in Settings, then press the mic again."; return
            case .failed: local[thread] = "The microphone could not start."; return
            case .ok: break
            }
            active = thread
            marks[thread] = caret; cuts[thread] = nil; seqs[thread] = nil
            do {
                let until = Date().addingTimeInterval(6) // it records already; a start beside the old session is refused
                while await askOld(), Date() < until { try? await Task.sleep(for: .milliseconds(300)) }
                let r: DVoiceStart = try await client.call("voice.start", ["thread": thread, "draft": draft, "caret": caret])
                if r.path.isEmpty { recorder.gone(); if active == thread { active = nil } }
                // a recording begun while the line was away is dropped as the app dials again: the hub must not go on listening to nobody
                else if !recorder.address(path: r.path) { tellStop(thread) }
            } catch {
                recorder.gone(); if active == thread { active = nil }
                local[thread] = error.localizedDescription
            }
        }
    }

    func act(_ thread: String, _ b: DVoiceButton, value: String? = nil, draft: String) {
        if b.action == "voice-err" { local[thread] = nil; lost.remove(thread) }
        guard let client else { return }
        Task { _ = try? await client.call("voice.act", ["thread": thread, "action": b.action, "value": value ?? b.value, "draft": draft], as: DEmpty.self) }
    }
    /// The message went: what was left to clarify in it goes too. While dictating, the words written so far went with it and what is said next
    /// starts the empty draft: the hub is told up to which edit (`seq`), and edits it made before it heard (`cut` behind ours) are dropped.
    func sent(_ thread: String, draft: String) {
        if countdown?.thread == thread { countdown = nil }
        if let v = views[thread], v.on, let client {
            let n = (cuts[thread] ?? 0) + 1; cuts[thread] = n; marks[thread] = 0
            let p: [String: Any] = ["thread": thread, "action": "voice-clear", "value": "", "draft": draft, "cut": n, "seq": seqs[thread] ?? 0]
            Task { _ = try? await client.call("voice.act", p, as: DEmpty.self) }
            return
        }
        guard let v = views[thread], v.ask != nil || !v.fixes.isEmpty else { return }
        act(thread, DVoiceButton(action: "voice-clear"), draft: draft)
    }
    /// The person typed (or the draft was set by something else): the mark moves with what changed before it.
    func typed(_ thread: String, old: String, new: String) {
        if let m = marks[thread] { marks[thread] = VoiceEdit.shift(old, new, mark: m) }
        if meta[thread] != nil { typedIn.insert(thread) }
    }
    func resync() async {
        guard let client else { return }
        for t in Set(views.filter { $0.value.on }.keys).union(active.map { [$0] } ?? []) {
            // an answer from before the hub had heard of a recording that began meanwhile does not end that (its own frame or a refused upload does)
            if let r: DVoiceViewReply = try? await client.call("voice.view", ["thread": t]), r.view["on"] as? Bool == true || !recorder.active || recorder.thread != t { frame(["ev": "view", "thread": t, "view": r.view, "asked": true]) }
        }
    }

    // MARK: the hub's frames
    func frame(_ o: [String: Any]) {
        guard let client else { return }
        let thread = o["thread"] as? String ?? ""
        func n(_ k: String) -> Int { (o[k] as? Int) ?? (o[k] as? Double).map(Int.init) ?? 0 }
        switch o["ev"] as? String ?? "" {
        case "view":
            guard let v = o["view"] as? [String: Any] else { return }
            let view = DVoiceView(v)
            // the session a lost connection left behind: its end is told to nobody, and the mic button would stop it for ever instead of starting
            if o["asked"] != nil { session.asked(thread, on: view.on); if session.ask == thread { return } }
            if let a = v["always"] as? [String: Any], a["on"] as? Bool == true { alwaysPaused = a["paused"] as? String ?? "" }
            views[thread] = view; if o["asked"] == nil { session.view(thread, on: view.on) }
            if !view.on { marks[thread] = nil; cuts[thread] = nil; seqs[thread] = nil; if countdown?.thread == thread { countdown = nil }; level = 0; if recorder.thread == thread { recorder.gone(); if active == thread { active = nil } } }
            if !view.on { sendHeld(thread) }
        case "level": level = max(0, min(100, n("v")))
        case "edit":
            if let c = o["cut"] as? Int, c < (cuts[thread] ?? 0) { return } // made before this phone's send: it belongs to nothing now
            if let q = o["seq"] as? Int { seqs[thread] = q }
            let text = client.drafts[thread] ?? ""
            let mark = marks[thread] ?? VoiceEdit.count(text)
            let r = VoiceEdit.apply(text, mark: mark, del: n("del"), ins: o["ins"] as? String ?? "", adv: n("adv"), to: n("to"), back: n("back"))
            marks[thread] = r.mark
            client.putDraft(thread, r.text)
            caret = (thread, r.caret, caret.rev + 1)
        case "draft":
            let old = client.drafts[thread] ?? "", new = o["text"] as? String ?? ""
            if let m = marks[thread] { marks[thread] = VoiceEdit.shift(old, new, mark: m) }
            client.putDraft(thread, new)
            caret = (thread, VoiceEdit.count(new), caret.rev + 1)
        case "command": countdown = nil; command(thread, cmd: o["cmd"] as? String ?? "", cut: n("cut"), o: o)
        case "always":
            alwaysWanted = o["want"] as? Bool ?? false
            if alwaysWanted, o["running"] as? Bool != true, !always { alwaysStart() } else if !alwaysWanted { noWait(); if always { micStopped() }; always = false; alwaysPaused = "" }
        case "stop": // stopped, but not here (another window, Settings)
            if recorder.active, always || recorder.thread == thread { always = false; micStopped() }
        case "audio":
            // always on started again by the hub: the microphone goes on into the new session
            if always, let path = o["path"] as? String, !path.isEmpty, let link = client.link {
                Task {
                    if !recorder.address(path: path) { recorder.gone(); _ = await recorder.begin(link: link, thread: thread, always: true, tell: { [weak self] in await self?.tellAlwaysStop() }); recorder.address(path: path) }
                    active = thread
                }
            }
        case "countdown": countdown = n("ms") > 0 ? (thread, Date().addingTimeInterval(Double(n("ms")) / 1000)) : nil
        case "meta": meta[thread] = o["voice"] as? [String: Any]
        case "page": setRows(o["rows"])
        default: break
        }
    }

    // MARK: always on
    /// The app connected: the hub says whether always-on is wanted (its `always` frame starts it).
    func connected() {
        guard let client, client.has("voice") else { return }
        Task {
            if let path = recorder.takeOld(), let link = client.link {
                await HubSession.endOld(post: { await VoiceRecorder.there(link, path, $0) }, stop: { if session.ask != nil { _ = try? await client.call("voice.stop", [:], as: DEmpty.self) } })
            }
            _ = try? await client.call("voice.always", [:], as: DEmpty.self)
        }
    }
    /// The thread the person has open ("" none): the next message goes there (Bub's chat when none).
    func open(_ thread: String) {
        guard openThread != thread else { return }; openThread = thread
        if always, let client { Task { _ = try? await client.call("voice.act", ["thread": "", "action": "voice-target", "value": thread, "draft": ""], as: DEmpty.self) } }
    }
    /// The thread went off the screen. The one that took its place may have opened first, and keeps the voice.
    func close(_ thread: String) { if openThread == thread { open("") } }
    func alwaysStart() {
        guard client?.link != nil, active == nil, !alwaysWaits else { return }
        always = true; alwaysPaused = ""
        if session.free(sending: recorder.sending) { alwaysBegin(); return }
        alwaysWaits = true
        restart = Task {
            let until = Date().addingTimeInterval(40) // after a stop the hub waits up to 15 s for the last sound, and up to 20 s for its words
            while !session.free(sending: recorder.sending), Date() < until {
                _ = await askOld()
                if Task.isCancelled { return }
                if !session.free(sending: recorder.sending) { try? await Task.sleep(for: .milliseconds(session.ask == nil ? 50 : 300)) }
                if Task.isCancelled { return }
            }
            alwaysWaits = false
            if recorder.active { always = false } else if always { alwaysBegin() }
        }
    }
    /// Is the session that a lost connection left behind still on?
    private func askOld() async -> Bool {
        guard let t = session.ask else { return false }
        if let r: DVoiceViewReply = try? await client?.call("voice.view", ["thread": t]) { session.asked(t, on: r.view["on"] as? Bool ?? false) }
        return session.ask != nil
    }
    private func noWait() { restart?.cancel(); alwaysWaits = false }
    private func alwaysBegin() {
        guard let client, let link = client.link else { return }
        let thread = openThread
        Task {
            guard await recorder.begin(link: link, thread: thread, always: true, tell: { [weak self] in await self?.tellAlwaysStop() }) == .ok else { always = false; return }
            active = thread; marks[thread] = 0
            if let r: DVoiceStart = try? await client.call("voice.start", ["thread": thread, "draft": "", "caret": 0, "always": true]), !r.path.isEmpty { recorder.address(path: r.path) }
            else { recorder.gone(); active = nil; always = false }
        }
    }
    /// The pill: stop listening (always-on is muted until pressed again), or listen.
    func alwaysToggle() {
        if alwaysWaits { noWait(); always = false; return } // the stop before it is told already, or goes with the last words
        if always { always = false; if recorder.stop() { micWentOff() } else { active = nil; tellStop(nil) } } else { alwaysStart() }
    }
    /// The app went to the background (it stops listening) or came back (it listens again if it was).
    func background(_ away: Bool) { if away { resumeAlways = always; if always { alwaysToggle() } } else if resumeAlways { resumeAlways = false; alwaysStart() } }

    // MARK: voice commands
    /// The hub's `command` frame: the whole draft is taken now (dictation goes on into the empty draft), and sent (or dropped, for cancel) after
    /// the undo window. A send goes as the Send button's does: turn.start, which steers a running turn.
    /// The mark a dictated message goes with: the hub's (`base`, or its last `meta`), "edited" when the person typed in it.
    private func voiceOf(_ thread: String, base: [String: Any]?) -> [String: Any] {
        var v = base ?? meta[thread] ?? [:]; if typedIn.remove(thread) != nil { v["edited"] = true }; meta[thread] = nil; return v
    }
    /// The Send button on a dictated draft: it goes marked as spoken. Nil when the draft is not dictated.
    func dictated(_ thread: String) -> [String: Any]? {
        guard let m = meta[thread], m["conf"] is Double || m["conf"] is Int else { return nil }
        var v = voiceOf(thread, base: m); v["via"] = "button"; return v
    }
    /// Undo on the bubble of a message just sent by voice: the hub takes it back (out of the queue, or its turn stopped) and its words return to the draft.
    func unsend() {
        guard let client, let r = recent else { return }
        recent = nil; client.takeBack(r.thread, r.cid)
        Task { _ = try? await client.call("voice.act", ["thread": r.thread, "action": "voice-undo", "value": r.cid, "draft": ""], as: DEmpty.self) }
        Task { _ = try? await client.call("voice.act", ["thread": r.thread, "action": "voice-undid", "value": "send", "draft": ""], as: DEmpty.self) }
        if !r.text.isEmpty {
            let now = client.drafts[r.thread] ?? ""
            let u = VoiceEdit.undo(r.text, now, mark: marks[r.thread] ?? 0)
            client.putDraft(r.thread, u.text); if marks[r.thread] != nil { marks[r.thread] = u.mark }
            caret = (r.thread, VoiceEdit.count(u.text), caret.rev + 1)
        }
        client.restorePendingAttachments(r.thread, images: r.images, files: r.files)
        if !r.selections.isEmpty, (client.pendingSelections[r.thread] ?? []).isEmpty { client.pendingSelections[r.thread] = r.selections }
        if let reply = r.reply, client.replying[r.thread] == nil { client.startReply(r.thread, reply) }
    }
    private func command(_ thread: String, cmd: String, cut: Int, o: [String: Any] = [:]) {
        guard let client, cmd == "send" || cmd == "cancel" else { return }
        cuts[thread] = max(cuts[thread] ?? 0, cut); marks[thread] = 0
        if let p = pending { deliver(p.id) }
        let text = client.drafts[thread] ?? ""
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if cmd == "send" {
            guard !trimmed.isEmpty || client.hasPendingAttachments(thread) else { return }
            client.putDraft(thread, ""); caret = (thread, 0, caret.rev + 1)
            // it goes now, shown at once like a typed message; Undo is on its bubble for a moment
            var v = voiceOf(thread, base: o["voice"] as? [String: Any])
            if v["via"] == nil { v["via"] = "command" }
            let voiceInfo = v
            let reply = client.replying[thread]
            if reply != nil { client.dropReply(thread) }
            let sendNow: @MainActor () -> Void = { [weak self] in
                guard let self, let client = self.client else { return }
                let (images, files) = client.takePendingAttachments(thread), selections = client.takeSelections(thread)
                let hasAtt = !images.isEmpty || !files.isEmpty || !selections.isEmpty
                guard !trimmed.isEmpty || hasAtt else { return }
                let voiceMark: [String: Any]? = VoiceEdit.shouldMarkVoice(text, hasAttachments: hasAtt, hubSupportsVoiceAttachments: client.has("voiceAttachments")) ? voiceInfo : nil
                let cid = client.send(thread, text, images: images, voice: voiceMark, reply: reply, files: files, selections: selections)
                guard !cid.isEmpty else { return }
                self.recent = (thread, cid, text, Date(), images, files, selections, reply)
                Task { @MainActor [weak self] in try? await Task.sleep(nanoseconds: 4_000_000_000); if self?.recent?.cid == cid { self?.recent = nil } }
            }
            if client.hasActiveUploads(thread) {
                Task { @MainActor [weak self] in
                    guard let client = self?.client else { return }
                    await client.awaitUploads(thread)
                    sendNow()
                }
            } else {
                sendNow()
            }
            return
        }
        guard !trimmed.isEmpty else { return }
        client.putDraft(thread, ""); caret = (thread, 0, caret.rev + 1)
        nextPending += 1; let id = nextPending
        pending = Pending(id: id, thread: thread, text: text, cmd: cmd)
        Task { @MainActor [weak self] in try? await Task.sleep(nanoseconds: 3_000_000_000); self?.deliver(id) }
    }
    func deliver(_ id: Int) {
        guard client != nil, let p = pending, p.id == id else { return }
        pending = nil
        said = (p.thread, "Draft cleared by voice", Date().addingTimeInterval(2))
    }
    /// Keep talking: no end-of-turn send for this pause.
    func hold() {
        guard let client, let c = countdown else { return }
        countdown = nil
        Task { _ = try? await client.call("voice.act", ["thread": c.thread, "action": "voice-hold", "value": "", "draft": ""], as: DEmpty.self) }
    }
    /// Undo: the message stays; its text goes back in front of whatever was dictated since. The hub hears of it (an end-of-turn send undone teaches
    /// its threshold to wait a little more, on the hub only).
    func undo() {
        guard let client, let p = pending else { return }
        pending = nil
        Task { _ = try? await client.call("voice.act", ["thread": p.thread, "action": "voice-undid", "value": p.cmd, "draft": ""], as: DEmpty.self) }
        let now = client.drafts[p.thread] ?? ""
        let u = VoiceEdit.undo(p.text, now, mark: marks[p.thread] ?? 0)
        client.putDraft(p.thread, u.text); if marks[p.thread] != nil { marks[p.thread] = u.mark }
        caret = (p.thread, VoiceEdit.count(u.text), caret.rev + 1)
    }

    // MARK: Settings, Voice
    func setRows(_ v: Any?) { rows = DVoiceRow.parse(v) }
    func loadPage() async {
        guard let client, let r: DVoicePage = try? await client.call("voice.page") else { return }
        setRows(r.rows)
    }
    /// A press on a row's button; `typed`: the boxes the person changed. The OpenAI key goes as voice.key, the TypeSafe key as secret.set. Returns the hub's error for the row, if any.
    func pageAct(action: String, value: String, typed: [String: String]) async -> String {
        guard let client else { return "" }
        do {
            if let sent = VoiceEdit.sends(action, value, typed: typed) {
                if action != "secret-save" { _ = try await client.call("voice.page.act", ["action": action, "value": sent], as: DEmpty.self) }
                else if VoiceEdit.box(action, value) == "kval" { _ = try await client.call("voice.key", ["key": sent], as: DEmpty.self) }
                else if let q = mcpVaultSave(packed: value, value: sent) { _ = try await client.call("secret.set", q, as: DEmpty.self) }
            }
            await loadPage()
            return ""
        } catch { await loadPage(); return error.localizedDescription }
    }
}

struct DVoiceStart: Decodable { var path: String = ""
    init(from d: Decoder) throws { path = (try? d.container(keyedBy: K.self).decode(String.self, forKey: .path)) ?? "" }
    enum K: String, CodingKey { case path } }
struct DVoiceViewReply: Decodable {
    var view: [String: Any]
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); view = (try c.decode(DJSON.self, forKey: .view)).value as? [String: Any] ?? [:] }
    enum K: String, CodingKey { case view }
}
struct DVoicePage: Decodable {
    var rows: [[String: Any]]
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); rows = (try c.decode(DJSON.self, forKey: .rows)).value as? [[String: Any]] ?? [] }
    enum K: String, CodingKey { case rows }
}
/// Any JSON value, for the hub's views (their shape is the hub's).
// MARK: drawing

/// What shows above the composer: the strip while on (status and level, never the words), a note, the fixes as chips, the word to clarify.
struct DVoiceStrip: View {
    @Bindable var client: DataClient
    let thread: String
    let draft: String
    @State private var fixText = ""
    @State private var fixSeeded = false

    var body: some View {
        if let v = client.voice.shown(thread) {
            VStack(alignment: .leading, spacing: 6) {
                if let c = client.voice.countdown, c.thread == thread, c.until > Date() {
                    HStack(spacing: 8) {
                        Rectangle().fill(BackplaneDesign.ok).frame(width: 8, height: 8)
                        Text(Tr.t("Sending…")).dui(13).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("voice.countdown")
                        Button(Tr.t("Keep talking")) { client.voice.hold() }.buttonStyle(DButton(compact: true, height: 36)).accessibilityIdentifier("voice.hold")
                    }
                } else if let p = client.voice.pending, p.thread == thread {
                    HStack(spacing: 8) {
                        Rectangle().fill(p.cmd == "send" ? BackplaneDesign.accent : BackplaneDesign.bad).frame(width: 8, height: 8)
                        Text(Tr.t(p.cmd == "send" ? "Sending by voice…" : "Draft cleared by voice")).dui(13).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("voice.pending")
                        Button(Tr.t("Undo")) { client.voice.undo() }.buttonStyle(DButton(compact: true, height: 36)).accessibilityIdentifier("voice.undo")
                    }
                } else if let s = client.voice.said, s.thread == thread, s.until > Date() {
                    Text(Tr.t(s.text)).dui(13).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("voice.said")
                }
                if !v.note.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: v.bad ? "exclamationmark.triangle" : "info.circle").font(.system(size: 13)).foregroundStyle(v.bad ? BackplaneDesign.warn : BackplaneDesign.faint)
                        Text(Tr.t(v.note)).dui(13).foregroundStyle(BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("voice.note")
                        Button { client.voice.act(thread, DVoiceButton(label: Tr.t("Close"), action: "voice-err"), draft: draft) } label: {
                            Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: Kit.touch, height: Kit.touch).contentShape(Rectangle()).padding(.vertical, -Kit.Space.small)
                        }.buttonStyle(.plain).accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("voice.act.voice-err")
                    }
                }
                if v.on {
                    HStack(spacing: 8) {
                        Rectangle().fill(BackplaneDesign.bad).frame(width: 8, height: 8)
                        Text(Tr.t(v.status)).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("voice.status")
                        ZStack(alignment: .leading) {
                            Rectangle().fill(BackplaneDesign.line).frame(width: 72, height: 4)
                            Rectangle().fill(BackplaneDesign.accent).frame(width: 0.72 * CGFloat(client.voice.level), height: 4)
                        }.accessibilityIdentifier("voice.level").accessibilityValue("\(client.voice.level)")
                        Spacer(minLength: 0)
                        Button(streamed(Tr.t(v.stop.isEmpty ? "Stop" : v.stop))) { press() }.buttonStyle(DButton()).accessibilityIdentifier("voice.stop")
                    }
                }
                if !v.fixes.isEmpty {
                    FlowRow(spacing: 6) { ForEach(v.fixes) { f in chip(f, primary: f.primary) } }
                }
                if let a = v.ask {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(Tr.t(a.text)).dmono(12).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("voice.ask")
                        if a.fixing {
                            TextField(Tr.t(a.field?.hint.isEmpty == false ? a.field!.hint : "The right spelling"), text: $fixText)
                                .dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                                .padding(.horizontal, 10).frame(minHeight: Kit.touch).dbox(BackplaneDesign.accent)
                                .onSubmit { client.voice.act(thread, DVoiceButton(action: "voice-fixed"), value: fixText, draft: draft) }
                                .accessibilityIdentifier("voice.fix")
                        }
                        FlowRow(spacing: 6) {
                            ForEach(a.buttons) { b in
                                chip(b, primary: b.primary, value: b.action == "voice-fixed" ? fixText : nil)
                            }
                        }
                    }
                    .onAppear { seed(a) }
                    .onChange(of: a.fixing) { _, _ in fixSeeded = false; seed(a) }
                }
            }
            .padding(.horizontal, 12).padding(.top, 8)
            .background(BackplaneDesign.background)
        }
    }
    private func seed(_ a: DVoiceAsk) {
        guard a.fixing, !fixSeeded else { return }
        fixSeeded = true; fixText = a.field?.value ?? ""
    }
    private func press() {
        let at = ComposerHandle.view.map { VoiceEdit.chars(draft, utf16: $0.selectedRange.location) } ?? VoiceEdit.count(draft)
        client.voice.press(thread, draft: draft, caret: at)
    }
    private func chip(_ b: DVoiceButton, primary: Bool = false, value: String? = nil) -> some View {
        Button(streamed(Tr.t(b.label))) { client.voice.act(thread, b, value: value, draft: draft) }
            .buttonStyle(DButton(primary: primary))
            .accessibilityIdentifier("voice.chip")
    }
}

/// Chips that wrap onto the next line.
struct FlowRow: Layout {
    var spacing: CGFloat = 6
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize { place(proposal.width ?? 320, subviews, nil) }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) { _ = place(bounds.width, subviews, bounds.origin) }
    private func place(_ width: CGFloat, _ subviews: Subviews, _ origin: CGPoint?) -> CGSize {
        var x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0, w: CGFloat = 0
        for s in subviews {
            // Wrap short chips at their ideal width. A single long title must get
            // a finite proposal so its label can truncate without widening the thread.
            let ideal = s.sizeThatFits(.unspecified)
            let z = ideal.width > width ? s.sizeThatFits(ProposedViewSize(width: width, height: nil)) : ideal
            if x > 0, x + z.width > width { x = 0; y += row + spacing; row = 0 }
            if let o = origin { s.place(at: CGPoint(x: o.x + x, y: o.y + y), proposal: ProposedViewSize(z)) }
            x += z.width + spacing; row = max(row, z.height); w = max(w, x - spacing)
        }
        return CGSize(width: w, height: y + row)
    }
}

/// Settings, Voice: the hub's rows (voice.page); a press goes to voice.page.act, the OpenAI key's Save to voice.key.
struct DataVoiceSection: View {
    @Bindable var client: DataClient
    var highlightRow: String? = nil
    var body: some View {
        DPageRows(
            title: "",
            idPrefix: "voice",
            rows: client.voice.rows,
            empty: Tr.t("Not connected"),
            autoOpenAdv: highlightRow == "voice-adv",
            advAnchorId: "voice-adv",
            highlighted: highlightRow == "dictation",
            spent: VoiceEdit.box
        ) { _, b, typed in
            await client.voice.pageAct(action: b.action, value: b.value, typed: typed)
        }
        .task(id: client.conn) { if client.conn == .online { await client.voice.loadPage() } }
    }
}

/// The hub's rows {label, note, buttons, fields, tone} drawn the same for every page that has them (Voice, Machines); a press goes to `act`, which returns the hub's error for the row, if any.
/// A row's press the phone does itself, never sent (docs/PHONE-DATA.md, as the Android app's PageRow.local): copy (and the older copy-text), share-text
/// (the share sheet), open-url (http and https only).
@MainActor
enum DPageLocal {
    static func local(_ action: String) -> Bool { ["copy", "copy-text", "share-text", "open-url"].contains(action) }
    static func copied(_ action: String) -> Bool { action == "copy" || action == "copy-text" }
    static func webURL(_ v: String) -> URL? { let t = v.trimmingCharacters(in: .whitespaces); let l = t.lowercased(); guard l.hasPrefix("https://") || l.hasPrefix("http://"), let u = URL(string: t), u.host != nil else { return nil }; return u }
    /// True when it was the phone's own press, whether or not it could be done.
    static func run(_ action: String, _ value: String) -> Bool {
        guard local(action) else { return false }
        switch action {
        case "copy", "copy-text": UIPasteboard.general.string = value
        case "share-text":
            let vc = UIActivityViewController(activityItems: [value], applicationActivities: nil)
            let at = DDownloads.topVC()
            vc.popoverPresentationController?.sourceView = at?.view
            at?.present(vc, animated: true)
        default: if let u = webURL(value) { UIApplication.shared.open(u) }
        }
        return true
    }
}

struct DPageRows: View {
    let title: String
    let idPrefix: String
    let rows: [DVoiceRow]
    var empty = ""
    var autoOpenAdv = false
    var advAnchorId: String? = nil
    var highlighted = false
    /// The box a press (action, value) sends. With it `act` gets the boxes the person changed, not the hub's text of the others, and only that box is emptied
    /// when the hub took it.
    var spent: ((String, String) -> String?)? = nil
    let act: (DVoiceRow, (label: String, action: String, value: String, on: Bool), [String: String]) async -> String
    @State private var typed: [String: String] = [:]
    @State private var errors: [Int: String] = [:]
    @State private var told: [Int: String] = [:]   // what a press the phone did itself says (Copied), under the row's note
    @State private var inFlight = DPageActionPending()
    @State private var advOpen: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_ADV"] == "1"
        #else
        return false
        #endif
    }()

    private var plainRows: [DVoiceRow] { rows.filter { !$0.adv } }
    private var advRows: [DVoiceRow] { rows.filter { $0.adv } }

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.large) {
            if !plainRows.isEmpty {
                DSettingsCard(title.isEmpty ? nil : title) {
                    ForEach(Array(plainRows.enumerated()), id: \.element.id) { idx, r in
                        rowView(r)
                            .padding(.horizontal, SettingsMetric.side)
                            .padding(.vertical, r.head ? Kit.Space.small : Kit.Space.medium)
                        if idx < plainRows.count - 1 && !r.head && !plainRows[idx + 1].head {
                            SettingsLine()
                        }
                    }
                }
                .overlay { if highlighted { RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous).strokeBorder(Kit.accent, lineWidth: 2).allowsHitTesting(false) } }
            } else if rows.isEmpty, !empty.isEmpty {
                DSettingsCard(title.isEmpty ? nil : title) {
                    Text(empty)
                        .font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).settingsRow()
                }
            }
            if !advRows.isEmpty {
                DSettingsAdvancedCard(title: Tr.k("mobile.settings.advanced"), count: advRows.count, id: idPrefix + ".adv", isOpen: $advOpen) {
                    ForEach(Array(advRows.enumerated()), id: \.element.id) { idx, r in
                        rowView(r)
                            .padding(.horizontal, SettingsMetric.side)
                            .padding(.vertical, r.head ? Kit.Space.small : Kit.Space.medium)
                        if idx < advRows.count - 1 && !r.head && !advRows[idx + 1].head {
                            SettingsLine()
                        }
                    }
                }
                .overlay { if autoOpenAdv { RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous).strokeBorder(Kit.accent, lineWidth: 2).allowsHitTesting(false) } }
                .id(advAnchorId ?? "\(idPrefix).adv")
            }
        }
        .onAppear { if autoOpenAdv { advOpen = true } }
        .onChange(of: autoOpenAdv) { _, open in if open { advOpen = true } }
    }
    private func rowView(_ r: DVoiceRow) -> some View {
        DPageRowView(row: r, idPrefix: idPrefix, note: DataClient.shared.streamer && !r.qr.isEmpty ? "" : errors[r.id] ?? r.note, noteTone: errors[r.id] != nil ? "bad" : r.tone, told: told[r.id],
                     pendingLabel: { inFlight.labelFor(action: $0, value: $1) },
                     text: { binding($0) }, press: { press(r, $0) })
    }
    private func binding(_ f: DVoiceField) -> Binding<String> { Binding(get: { typed[f.name] ?? f.value }, set: { if typed[f.name] != nil || $0 != f.value { typed[f.name] = $0 } }) }
    private func press(_ r: DVoiceRow, _ b: (label: String, action: String, value: String, on: Bool)) {
        if DPageLocal.run(b.action, b.value) { told[r.id] = DPageLocal.copied(b.action) ? Tr.t("Copied") : nil; return }
        guard inFlight.start(action: b.action, value: b.value) else { return }
        var fields: [String: String] = [:]
        for f in r.fields { fields[f.name] = typed[f.name] ?? (spent == nil ? f.value : nil) }
        Task {
            defer { inFlight.finish(action: b.action, value: b.value) }
            let err = await act(r, b, fields)
            errors[r.id] = err.isEmpty ? nil : err
            // a refusal under a folded row opens the fold, where the person is looking
            if !err.isEmpty, r.adv { advOpen = true }
            if err.isEmpty {
                for f in r.fields where spent == nil || spent?(b.action, b.value) == f.name {
                    if VoiceEdit.finishedField(f.name, sent: fields, current: typed) { typed[f.name] = nil }
                }
            }
        }
    }
}

/// One of those rows: its label, note (in its tone), what a press said, a code, its fields and its buttons. `compact`: smaller buttons, for a row
/// drawn inside a card (Settings > MCP servers).
struct DPageRowView: View {
    @State private var showFullNote = false
    let row: DVoiceRow
    let idPrefix: String
    let note: String
    let noteTone: String
    let told: String?
    var compact = false
    var pendingLabel: (String, String) -> String? = { _, _ in nil }
    let text: (DVoiceField) -> Binding<String>
    let press: ((label: String, action: String, value: String, on: Bool)) -> Void

    /// Detects a boolean On/Off hub row (with optional extra action buttons like "Test sound")
    /// so it renders as a sleek native switch instead of chunky On/Off buttons.
    private var toggleSpec: (onBtn: (label: String, action: String, value: String, on: Bool), offBtn: (label: String, action: String, value: String, on: Bool), extras: [(label: String, action: String, value: String, on: Bool)])? {
        guard !compact, row.fields.isEmpty, row.qr.isEmpty, row.costCard == nil, row.buttons.count >= 2 else { return nil }
        let onBtn = row.buttons.first { $0.label.trimmingCharacters(in: .whitespaces).lowercased() == "on" }
        let offBtn = row.buttons.first { $0.label.trimmingCharacters(in: .whitespaces).lowercased() == "off" }
        guard let onB = onBtn, let offB = offBtn else { return nil }
        let extras = row.buttons.filter {
            let l = $0.label.trimmingCharacters(in: .whitespaces).lowercased()
            return l != "on" && l != "off"
        }
        return (onB, offB, extras)
    }

    /// The values of one setting (`key=value`), one of them on. Other presses stay buttons: there `on` marks the one to take, not the one that is set.
    private var choice: [(label: String, action: String, value: String, on: Bool)]? {
        guard row.fields.isEmpty, row.machine == nil, row.buttons.count >= 2, row.buttons.filter({ $0.on }).count == 1,
              let first = row.buttons.first, first.action == "setting", let key = first.value.split(separator: "=").first,
              row.buttons.allSatisfy({ $0.action == first.action && $0.value.hasPrefix(key + "=") && pendingLabel($0.action, $0.value) == nil }) else { return nil }
        return row.buttons
    }

    private var parsedNote: SettingsCopy.ConciseNote {
        guard !note.isEmpty else { return SettingsCopy.ConciseNote(summary: "", detail: nil) }
        let text = DVoiceRow.noteText(note)
        if idPrefix == "machines" && (!row.step.isEmpty || row.sub || noteTone == "bad") {
            return SettingsCopy.ConciseNote(summary: text, detail: nil)
        }
        return SettingsCopy.concise(text)
    }

    @ViewBuilder
    private var infoButton: some View {
        if parsedNote.detail != nil {
            Button { showFullNote.toggle() } label: {
                Image(systemName: showFullNote ? "chevron.up.circle" : "info.circle")
                    .font(Kit.TypeRole.row).foregroundStyle(Kit.accent)
                    .frame(width: Kit.touch, height: Kit.touch).contentShape(Rectangle()).padding(.vertical, -Kit.Space.medium)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Tr.k("mobile.plan.details"))
        }
    }

    @ViewBuilder
    private func conciseNoteView() -> some View {
        let parsed = parsedNote
        let toneColor = noteTone == "bad" ? Kit.bad : noteTone == "warn" ? Kit.warn : noteTone == "ok" ? Kit.good : Kit.secondary
        if !parsed.summary.isEmpty {
            Text(showFullNote ? (parsed.detail ?? parsed.summary) : parsed.summary)
                .font(Kit.TypeRole.meta)
                .foregroundStyle(toneColor)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    var body: some View {
        let r = row
        // a section header (the hub's `head`): its label alone, as the page's own heading
        if r.head { Text(Tr.t(r.label)).font(Kit.TypeRole.detail.weight(.semibold)).foregroundStyle(Kit.secondary).padding(.top, Kit.Space.small).accessibilityAddTraits(.isHeader).accessibilityIdentifier(idPrefix + ".head") }
        else if r.intro && r.buttons.isEmpty && r.fields.isEmpty {
            let txt = Tr.t(r.label)
            let isMachine = txt.contains(":")
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .center, spacing: 6) {
                    if isMachine {
                        Text(txt.replacingOccurrences(of: ": ", with: " · ")).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink)
                    } else {
                        Text(txt).font(Kit.TypeRole.detail.weight(.semibold)).foregroundStyle(Kit.secondary).accessibilityAddTraits(.isHeader)
                    }
                    Spacer(minLength: 4)
                    infoButton
                }
                if !note.isEmpty { conciseNoteView() }
            }
        }
        else if let spec = toggleSpec {
            let binding = Binding<Bool>(
                get: { spec.onBtn.on },
                set: { newVal in press(newVal ? spec.onBtn : spec.offBtn) }
            )
            let labelCol = VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .center, spacing: 6) {
                    Text(Tr.t(r.label)).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    infoButton
                }
                if !note.isEmpty { conciseNoteView() }
            }
            VStack(alignment: .leading, spacing: 8) {
                Toggle(isOn: binding) { labelCol }.tint(Kit.accentFill).frame(minHeight: Kit.touch)
                    .accessibilityIdentifier(idPrefix + ".page." + spec.onBtn.action)
                if !spec.extras.isEmpty {
                    FlowRow(spacing: Kit.Space.small) {
                        ForEach(Array(spec.extras.enumerated()), id: \.offset) { _, b in
                            Button(streamed(Tr.t(b.label))) { press(b) }
                                .buttonStyle(.kitTinted)
                                .accessibilityIdentifier(idPrefix + ".page." + b.action)
                        }
                    }
                }
            }
            .padding(.leading, r.sub ? 22 : 0)
        } else {
        VStack(alignment: .leading, spacing: 6) {
            // a checklist row (the hub's `step`): a check when done, an open ring when still to do, before the label
            let mark = DVoiceRow.stepMark(r.step)
            // an intro row (the hub's `intro`): what this part of the page is, a size up
            if mark.isEmpty {
                HStack(alignment: .center, spacing: 6) {
                    Text(idPrefix == "machines" && !r.machineID.isEmpty ? r.label : Tr.t(r.label)).font(r.intro ? Kit.TypeRole.section : Kit.TypeRole.row)
                    Spacer(minLength: 4)
                    if r.copy.isEmpty { infoButton }
                }
            } else {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: streamed(mark)).dmono(15).foregroundStyle(r.step == "done" ? Kit.good : Kit.tertiary).accessibilityHidden(true)
                    Text(Tr.t(r.label)).font(Kit.TypeRole.row).foregroundStyle(r.step == "done" ? Kit.secondary : Kit.ink)
                }.accessibilityElement(children: .combine).accessibilityValue(Tr.t(r.step == "done" ? "Done" : "To do")).accessibilityIdentifier(idPrefix + ".step." + r.step)
            }
            if idPrefix == "machines", let details = r.machine { MachineSetupDetailView(details: details, pendingLabel: pendingLabel, press: press) }
            // a note that is a value (the hub's `copy`): the value as it is, with its copy button; else the note in the reader's words
            if !note.isEmpty, !r.copy.isEmpty, note == r.note { DCopyValue(shown: note, value: r.copy).accessibilityIdentifier(idPrefix + ".copy") }
            else if !note.isEmpty { conciseNoteView() }
            if let t = told { Text(t).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).accessibilityIdentifier(idPrefix + ".told") }
            // the price of what the row's button makes, before the button: the specs and prices, then who bills (nothing for a line this build cannot say whole)
            if let cost = r.costCard?.lines {
                VStack(alignment: .leading, spacing: 3) {
                    Text(cost.price).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    if let who = cost.billing { Text(who).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true) }
                }
                .padding(Kit.Space.medium).frame(maxWidth: .infinity, alignment: .leading).background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                .accessibilityElement(children: .combine).accessibilityIdentifier(idPrefix + ".cost")
            }
            if !r.qr.isEmpty { StreamerCover(code: true) { DQRCode(rows: r.qr).accessibilityIdentifier(idPrefix + ".qr") } }
            if !DataClient.shared.streamer && !r.qrnote.isEmpty { Text(Tr.t(r.qrnote)).dmono(12).foregroundStyle(Kit.secondary).textSelection(.enabled) }
            ForEach(r.fields, id: \.name) { f in
                Group {
                    if f.secret { SecureField(Tr.t(f.hint), text: text(f)) } else { TextField(Tr.t(f.hint), text: text(f)) }
                }
                .dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                .padding(.horizontal, Kit.Space.medium).frame(minHeight: Kit.touch).background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                .accessibilityIdentifier(idPrefix + ".field." + f.name)
            }
            if let options = choice {
                // one of several, and the hub says which is on: a choice, not a row of buttons
                SettingsChoice(options: options.enumerated().map { (label: Tr.t($1.label), value: $0) },
                               value: Binding(get: { options.firstIndex { $0.on } ?? 0 }, set: { press(options[$0]) }),
                               optionId: { idPrefix + ".page." + options[$0].action })
            } else if !r.buttons.isEmpty {
                FlowRow(spacing: Kit.Space.small) {
                    ForEach(Array(r.buttons.enumerated()), id: \.offset) { _, b in
                        // a copy press (Copy link, Copy code, Copy beside a command): the copy button, its icon and its Copied check
                        if idPrefix == "machines", let code = r.machine?.code, !code.isEmpty, b.value == code, DPageLocal.copied(b.action) { EmptyView() } else if DPageLocal.copied(b.action) { DCopyButton(text: b.value, label: Tr.t(b.label)).dbox().accessibilityIdentifier(idPrefix + ".page." + b.action) } else if let pending = pendingLabel(b.action, b.value) {
                            Button {} label: {
                                HStack(spacing: 6) {
                                    ProgressView().controlSize(.mini)
                                    Text(Tr.t(pending))
                                }
                            }
                            .buttonStyle(KitButton(kind: b.on && !(r.machine?.provider == "claude" && r.machine?.scope == "machine") ? .filled : .tinted))
                            .disabled(true)
                            .opacity(0.72)
                            .accessibilityIdentifier(idPrefix + ".page." + b.action)
                        } else {
                        Button(streamed(Tr.t(b.label))) { press(b) }.buttonStyle(KitButton(kind: b.on && !(r.machine?.provider == "claude" && r.machine?.scope == "machine") ? .filled : .tinted)).accessibilityAddTraits(b.on ? .isSelected : []).accessibilityIdentifier(idPrefix + ".page." + b.action)
                        }
                    }
                }
            }
        }
        // set in to the text of the step it belongs to
        .padding(.leading, r.sub ? 22 : 0)
        }
    }
}
