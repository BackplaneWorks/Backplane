import ActivityKit
@preconcurrency import AVFoundation
import Speech
import SwiftUI

// A spoken conversation with Bub or a thread: listen, send, wait, read the answer aloud, listen again. The app's talk screen and the car both drive this one. The words are
// made on this phone when it can (Speech, on device), so nothing waits on a dictation model at the hub, and the answer is the thread's own, read back over the data protocol.
@MainActor
@Observable
final class HandsFree: NSObject {
    struct Target: Equatable { var hub: String; var thread: String; var name: String }
    enum Phase: Equatable { case idle, listening, thinking, speaking, failed(Trouble) }
    enum Trouble: Equatable {
        case microphone, speech, unheard, offline, unpaired, refused(String)
        var text: String {
            switch self {
            case .microphone: Tr.k("surface.voice.mic")
            case .speech: Tr.k("surface.voice.speech")
            case .unheard: Tr.k("surface.voice.unheard")
            case .offline: Tr.k("surface.offline")
            case .unpaired: Tr.k("surface.unpaired")
            case .refused(let why): why
            }
        }
        /// What is wrong, in a few words, where "Listening" would be.
        var title: String {
            switch self {
            case .microphone: Tr.k("surface.voice.mic.off")
            case .speech: Tr.k("surface.voice.speech.off")
            case .unheard: Tr.k("surface.voice.silent")
            case .offline: Tr.k("surface.car.offline")
            case .unpaired: Tr.k("surface.car.unpaired")
            case .refused: Tr.k("surface.not.sent")
            }
        }
        /// Only the phone's Settings can change it.
        var settings: Bool { self == .microphone || self == .speech }
    }
    struct Turn: Identifiable, Equatable { let id = UUID(); var you: String; var them = ""; var ask = false }

    private(set) var phase: Phase = .idle { didSet { if phase != oldValue { since = .now; phaseMoved() } } }
    private(set) var since = Date.now
    private(set) var target: Target?
    private(set) var heard = ""
    private(set) var turns: [Turn] = []
    private(set) var level: Float = 0
    /// Told of every change of phase (the car's voice screen).
    @ObservationIgnored var moved: ((Phase) -> Void)?
    /// Open: the talk screen shows.
    var open = false

    @ObservationIgnored private var hold = false
    @ObservationIgnored private var once = false
    @ObservationIgnored private var engine: AVAudioEngine?
    @ObservationIgnored private var request: SFSpeechAudioBufferRecognitionRequest?
    @ObservationIgnored private var recognition: SFSpeechRecognitionTask?
    @ObservationIgnored private var quiet: Task<Void, Never>?
    @ObservationIgnored private var waiting: Task<Void, Never>?
    @ObservationIgnored private let speaker = AVSpeechSynthesizer()
    @ObservationIgnored private var activity: Activity<VoiceAttributes>?
    @ObservationIgnored private var spoken: (() -> Void)?
    @ObservationIgnored private var round = 0
    @ObservationIgnored private var observer: NSObjectProtocol?
    /// A person who has said nothing for this long after an answer is done talking.
    private let patience: Double = 9
    private let pause: Double = 1.6

    var active: Bool { switch phase { case .idle, .failed: false; default: true } }

    override init() {
        super.init()
        speaker.delegate = self
        speaker.usesApplicationAudioSession = true
        // a phone call or another app took the sound: stop, never fight for it
        observer = NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
            let began = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt == AVAudioSession.InterruptionType.began.rawValue
            MainActor.assumeIsolated { if began { self?.stop() } }
        }
    }

    // MARK: the person's presses
    /// `hold`: it listens until `finish`, not until a pause. `once`: one message and its answer, then it ends.
    func start(_ t: Target, hold: Bool = false, once: Bool = false) async {
        halt()
        if t != target { turns = [] }
        target = t; self.hold = hold; self.once = once; open = true
        await listen()
    }
    func nobody(_ o: Overview) { open = true; phase = .failed(o.hubs.isEmpty ? .unpaired : o.offline ? .offline : .refused(Tr.k("surface.talk.nobody"))) }
    /// The mic button in the middle: ends what is being said, cuts the answer short to speak, or starts again.
    func press() {
        switch phase {
        case .listening: finish()
        case .speaking, .failed, .idle: hold = false; Task { await listen() }
        case .thinking: break
        }
    }
    /// The words are complete: send them.
    func finish() {
        guard phase == .listening else { return }
        let words = heard.trimmingCharacters(in: .whitespacesAndNewlines)
        deaf()
        if words.isEmpty { if hold { stop() } else { phase = .failed(.unheard); release() }; return }
        say(words)
    }
    func stop() { halt(); phase = .idle; open = false; release() }
    /// Read something aloud on its own: a briefing, a request.
    func read(_ text: String, then done: (() -> Void)? = nil) {
        halt()
        // no microphone for this: reading a request out in the car must not take the recording session
        guard session(record: false) else { done?(); return }
        phase = .speaking
        utter(text) { [weak self] in self?.phase = .idle; self?.release(); done?() }
    }

    // MARK: hearing
    private func halt() {
        round += 1
        deaf(); waiting?.cancel(); waiting = nil; spoken = nil
        if speaker.isSpeaking { speaker.stopSpeaking(at: .immediate) }
    }
    private func deaf() {
        quiet?.cancel(); quiet = nil
        engine?.inputNode.removeTap(onBus: 0); engine?.stop(); engine = nil
        request?.endAudio(); request = nil
        recognition?.cancel(); recognition = nil
        level = 0
    }
    /// The sound goes back to whatever was playing.
    private func release() {
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        let a = activity; activity = nil
        Task { await a?.end(nil, dismissalPolicy: .immediate) }
    }
    private func session(record: Bool = true) -> Bool {
        let s = AVAudioSession.sharedInstance()
        do {
            if record { try s.setCategory(.playAndRecord, mode: .spokenAudio, options: [.duckOthers, .defaultToSpeaker, .allowBluetoothHFP, .allowBluetoothA2DP]) }
            else { try s.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers]) }
            try s.setActive(true)
            return true
        } catch { return false }
    }
    private func listen() async {
        halt()
        let mine = round
        heard = ""
        #if DEBUG
        // a Mac with no microphone (a simulator): the words of BACKPLANE_TALK_FAKE come in one at a time, and the rest of the path is the real one
        if let fake = ProcessInfo.processInfo.environment["BACKPLANE_TALK_FAKE"], !fake.isEmpty {
            phase = .listening
            guard turns.isEmpty else { patient(mine); return }
            for w in fake.split(separator: " ") { try? await Task.sleep(for: .milliseconds(300)); guard mine == round, phase == .listening else { return }; level = .random(in: 0.2...0.9); took((heard + " " + w).trimmingCharacters(in: .whitespaces)) }
            return
        }
        #endif
        guard await VoiceRecorder.permission() else { phase = .failed(.microphone); return }
        let ok = await withCheckedContinuation { k in SFSpeechRecognizer.requestAuthorization { k.resume(returning: $0 == .authorized) } }
        guard mine == round else { return }
        guard ok else { phase = .failed(.speech); return }
        guard let r = SFSpeechRecognizer(locale: Tr.locale), r.isAvailable else { phase = .failed(.speech); return }
        guard session() else { phase = .failed(.microphone); return }
        let q = SFSpeechAudioBufferRecognitionRequest()
        q.shouldReportPartialResults = true; q.addsPunctuation = true; q.taskHint = .dictation
        q.requiresOnDeviceRecognition = r.supportsOnDeviceRecognition
        let e = AVAudioEngine(), format = e.inputNode.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { phase = .failed(.microphone); release(); return }
        e.inputNode.installTap(onBus: 0, bufferSize: 2048, format: format) { [weak self] b, _ in
            q.append(b)
            let l = Self.loud(b)
            Task { @MainActor in guard let self, mine == self.round else { return }; self.level = l }
        }
        do { e.prepare(); try e.start() } catch { e.inputNode.removeTap(onBus: 0); phase = .failed(.microphone); release(); return }
        engine = e; request = q; phase = .listening
        patient(mine)
        recognition = r.recognitionTask(with: q) { [weak self] result, error in
            let text = result?.bestTranscription.formattedString ?? "", final = result?.isFinal ?? false, bad = error != nil
            Task { @MainActor in
                guard let self, mine == self.round, self.phase == .listening else { return }
                if !text.isEmpty { self.took(text) }
                if final || bad { self.finish() }
            }
        }
    }
    nonisolated private static func loud(_ b: AVAudioPCMBuffer) -> Float {
        guard let p = b.floatChannelData?[0], b.frameLength > 0 else { return 0 }
        var sum: Float = 0
        for i in stride(from: 0, to: Int(b.frameLength), by: 4) { sum += p[i] * p[i] }
        return min(1, sqrt(sum / Float(b.frameLength / 4 + 1)) * 8)
    }
    private func took(_ text: String) {
        guard text != heard else { return }
        heard = text
        show()
        guard !hold else { return }
        let mine = round
        quiet?.cancel()
        quiet = Task { try? await Task.sleep(for: .seconds(pause)); if !Task.isCancelled, mine == round { finish() } }
    }
    private func patient(_ mine: Int) {
        guard !hold else { return }
        quiet?.cancel()
        quiet = Task {
            try? await Task.sleep(for: .seconds(patience))
            guard !Task.isCancelled, mine == round, phase == .listening, heard.isEmpty else { return }
            // after an answer, silence means the talk is over; before the first word it means nothing was heard
            if turns.isEmpty { deaf(); phase = .failed(.unheard); release() } else { deaf(); phase = .idle; release() }
        }
    }

    // MARK: asking and answering
    private func say(_ words: String) {
        guard let t = target else { return }
        turns.append(Turn(you: words)); phase = .thinking
        let mine = round, id = UUID().uuidString
        waiting = Task {
            do { try await SurfaceHubs.send(t.hub, thread: t.thread, words, id: id) } catch {
                guard mine == round else { return }
                phase = .failed((error as? HubWire.Refused).map { .refused(Tr.t($0.message)) } ?? .offline); release(); return
            }
            SurfaceCenter.shared.refresh()
            var misses = 0, looks = 0
            while !Task.isCancelled, mine == round {
                try? await Task.sleep(for: .seconds(looks < 20 ? 1.2 : 3)); looks += 1
                guard !Task.isCancelled, mine == round else { return }
                do {
                    let a = try await SurfaceHubs.answer(t.hub, thread: t.thread, to: id); misses = 0
                    guard mine == round else { return }
                    if !a.text.isEmpty { turns[turns.count - 1].them = a.text; show() }
                    if a.done { // Streamer Mode or a Focus may have come on while it worked: asked again before a word is said aloud
                        await SurfaceCenter.shared.load(); guard mine == round else { return }
                        reply(Briefing.answer(a.text, hidden: SurfaceCenter.shared.hides)); return
                    }
                    // it stopped to ask: say the request, the answer to it is a press
                    if looks % 3 == 0, let ask = await SurfaceCenter.shared.load().asks.first(where: { $0.hub == t.hub && $0.ask.thread == t.thread }) {
                        guard mine == round else { return }
                        let text = Briefing.ask(ask.ask, streamer: SurfaceCenter.shared.hides)
                        turns[turns.count - 1].them = text; turns[turns.count - 1].ask = true; reply(text, asks: true); return
                    }
                } catch {
                    misses += 1
                    if misses >= 6 { guard mine == round else { return }; phase = .failed(.offline); release(); return }
                }
                // a long piece of work is not waited for aloud: the thread tells when it is done
                if looks > 90 { reply(Tr.k("surface.voice.long"), asks: true); return }
            }
        }
    }
    /// `text` as it is to be said.
    private func reply(_ text: String, asks: Bool = false) {
        waiting = nil
        let again: () -> Void = { [weak self] in
            guard let self else { return }
            if self.once || asks || self.hold { self.phase = .idle; self.release() } else { Task { await self.listen() } }
        }
        guard SurfaceCenter.shared.speaks, session() else { again(); return }
        phase = .speaking
        utter(text, then: again)
    }
    private func utter(_ text: String, then done: @escaping () -> Void) {
        spoken = done
        let u = AVSpeechUtterance(string: text.isEmpty ? Tr.k("surface.voice.done") : text)
        u.voice = AVSpeechSynthesisVoice(language: Tr.locale.identifier(.bcp47)) ?? AVSpeechSynthesisVoice(language: Tr.lang)
        u.prefersAssistiveTechnologySettings = true
        speaker.speak(u)
    }

    // MARK: what is shown outside the app
    private var word: String { phase == .speaking ? "speaking" : phase == .thinking ? "thinking" : "listening" }
    private func phaseMoved() {
        moved?(phase)
        if active, activity == nil, ActivityAuthorizationInfo().areActivitiesEnabled, UIApplication.shared.applicationState == .active {
            activity = try? Activity.request(attributes: VoiceAttributes(name: SurfaceCenter.shared.hides ? "" : target?.name ?? ""), content: ActivityContent(state: content, staleDate: nil))
        } else { show() }
    }
    private var content: VoiceAttributes.ContentState {
        let words = SurfaceCenter.shared.hides ? "" : phase == .listening ? heard : turns.last.map { $0.them.isEmpty ? $0.you : $0.them } ?? ""
        return .init(phase: word, since: since, words: String(words.prefix(300)))
    }
    private func show() {
        guard active, let activity else { return }
        let c = content
        Task { await activity.update(ActivityContent(state: c, staleDate: .now.addingTimeInterval(600))) }
    }
}
extension HandsFree: AVSpeechSynthesizerDelegate {
    nonisolated func speechSynthesizer(_ s: AVSpeechSynthesizer, didFinish u: AVSpeechUtterance) { Task { @MainActor in let f = self.spoken; self.spoken = nil; f?() } }
}
