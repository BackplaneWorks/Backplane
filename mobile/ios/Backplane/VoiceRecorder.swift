@preconcurrency import AVFoundation
import Foundation

// Dictation from this phone's microphone (docs/PHONE-DATA.md, "Dictation"): the hub cannot hear the person, so the phone records 16 kHz mono s16le
// and VoiceUpload sends it, in order, to the path the hub's voice.start reply named, with the pairing's token; the last POST carries &end=1.
// Recording starts on the press and what is heard before the path comes waits for it. The microphone is off at once when the person, the hub or a line
// with no way through ends it; what was heard until then still goes. Nothing here decides anything about dictation: the hub answers, and its strip is
// drawn from the frames.
@MainActor
final class VoiceRecorder {
    static let rate: Double = 16000
    static let pieceSeconds: Double = 0.2

    private(set) var active = false
    /// The microphone went off by itself: nothing got through for a while, or the hub never answered the start.
    var onOff: (() -> Void)?
    /// An upload is over: so much sound never arrived, and whether because the hub had ended the session.
    var onDone: ((_ thread: String, _ lost: Int, _ over: Bool) -> Void)?
    /// This recording's way to the hub; there while its last words are still on their way.
    private var up: VoiceUpload?
    private(set) var thread = ""
    /// What it records, or still sends, is always-on's, not a dictation the person started.
    private(set) var always = false
    /// The hub ended the session of `up`, or never began one: when another recording takes its place it has nothing more to say.
    private var over = false
    /// The microphone is off and what it heard is still on its way.
    var sending: Bool { !active && up != nil }
    private var link = ""
    private var engine: AVAudioEngine?
    private var timer: Timer?
    private var started = Date()

    enum Start { case ok, refused, failed }

    // the press: ask for the microphone the first time, then record at once. `tell` tells the hub of the stop, with the last of the sound: told at once,
    // it closes the sound a few seconds later and a slow line loses the rest
    func begin(link: String, thread: String, always: Bool, tell: @escaping @MainActor () async -> Void) async -> Start {
        if active { return .ok }
        guard await Self.permission() else { return .refused }
        if active { return .ok }
        self.link = link
        self.thread = thread; self.always = always
        active = true
        started = Date()
        upload(tell)
        #if DEBUG
        // a Mac without a microphone (a CI simulator): BACKPLANE_VOICE_FAKE=1 sends a tone, so the rest of the path can be driven
        if ProcessInfo.processInfo.environment["BACKPLANE_VOICE_FAKE"] == "1" {
            timer = Timer.scheduledTimer(withTimeInterval: Self.pieceSeconds, repeats: true) { [weak self] _ in
                Task { @MainActor [weak self] in self?.take(Self.tone()); self?.tick() }
            }
            return .ok
        }
        #endif
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playAndRecord, mode: .measurement, options: [.defaultToSpeaker, .allowBluetoothHFP, .mixWithOthers])
            try session.setActive(true, options: [])
            let engine = AVAudioEngine()
            let input = engine.inputNode
            let from = input.outputFormat(forBus: 0)
            guard from.sampleRate > 0, from.channelCount > 0 else { throw VoiceError.format }
            guard let to = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Self.rate, channels: 1, interleaved: true),
                  let converter = AVAudioConverter(from: from, to: to) else { throw VoiceError.format }
            input.installTap(onBus: 0, bufferSize: 4096, format: from) { [weak self] buffer, _ in
                guard let pcm = Self.convert(buffer, converter, to) else { return }
                Task { @MainActor [weak self] in self?.take(pcm) }
            }
            engine.prepare()
            try engine.start()
            self.engine = engine
            timer = Timer.scheduledTimer(withTimeInterval: Self.pieceSeconds, repeats: true) { [weak self] _ in
                Task { @MainActor [weak self] in self?.tick() }
            }
            return .ok
        } catch {
            gone()
            return .failed
        }
    }

    private func upload(_ tell: @escaping @MainActor () async -> Void) {
        let thread = thread
        weak var mine: VoiceUpload?
        let u = VoiceUpload(post: { [weak self] q, b in
            guard let self, let mine, let to = self.targets[ObjectIdentifier(mine)] else { return .broke(sent: false) }
            return await Self.post(to.url, to.token, q, b)
        }, tell: tell, off: { [weak self] in
            guard let self, self.up === mine, self.active else { return }
            _ = self.stop(); self.onOff?()
        }, done: { [weak self] lost, over in
            guard let self, let mine else { return }
            if over { mine.tell = nil } // the hub ended this session itself, and a stop now could end the one after it
            self.targets[ObjectIdentifier(mine)] = nil
            if self.up === mine { self.up = nil; self.micOff() }
            self.onDone?(thread, lost, over)
        })
        if over, let up { targets[ObjectIdentifier(up)] = nil; up.drop() }
        mine = u; up = u; over = false
        u.start()
    }
    /// Where each upload goes (one may still send its last words while the next records).
    private var targets: [ObjectIdentifier: (url: URL, token: String?)] = [:]

    /// The hub's start reply: where the audio goes. False: there is no recording for it (none, or one that has gone to another session).
    @discardableResult func address(path: String) -> Bool {
        guard let up, let target = Self.target(link, path) else { return false }
        if let has = targets[ObjectIdentifier(up)] { return has.url == target.url }
        targets[ObjectIdentifier(up)] = target; self.path = path
        up.address()
        return true
    }

    /// The microphone goes off; what it heard still goes. `knows`: the hub stopped it. False: nothing was recorded.
    @discardableResult func stop(knows: Bool = false) -> Bool {
        guard active, let up else { return false }
        if knows { up.tell = nil }
        micOff()
        up.end()
        return true
    }

    // the session is over (the hub ended it, an error): nothing more to send
    func gone() {
        micOff()
        over = true
        up?.tell = nil
        up?.close()
    }
    /// The connection to the hub is gone, and the session with it: no more waiting for a request on its way, and no word from it later.
    func drop() {
        micOff()
        if let up { old = over || targets[ObjectIdentifier(up)] == nil ? nil : path; targets[ObjectIdentifier(up)] = nil; up.tell = nil; up.drop() }
        up = nil
    }
    /// Where the session of the newest upload is, and that of the one a lost connection left behind (taken once).
    private var path = "", old: String?
    func takeOld() -> String? { defer { old = nil }; return old }
    /// An empty request to a session's address on the hub as it is reached now: is it still there?
    static func there(_ link: String, _ path: String, _ query: String) async -> Bool {
        guard let to = target(link, path) else { return false }
        // a kept connection may have died with the line: not long on one, and once more on a new one
        for _ in 0..<2 { if case .got(let status, _) = await post(to.url, to.token, query, Data(), patience: 4) { return status == 200 } }
        return false
    }
    private func micOff() {
        timer?.invalidate(); timer = nil
        guard active else { return }
        active = false
        release()
    }

    private func take(_ d: Data) {
        guard active else { return }
        up?.add(d)
    }

    private func tick() {
        // a start the hub never answered (an older hub, a refused request)
        if active, let up, targets[ObjectIdentifier(up)] == nil, Date().timeIntervalSince(started) > 8 { gone(); onOff?() }
    }

    private static func post(_ to: URL, _ token: String?, _ query: String, _ body: Data, patience: TimeInterval = 30) async -> VoiceUpload.Answer {
        guard let u = URL(string: to.absoluteString + query) else { return .broke(sent: false) }
        var req = URLRequest(url: u, timeoutInterval: patience)
        req.httpMethod = "POST"
        req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        if let token { req.setValue("Bearer " + token, forHTTPHeaderField: "Authorization") }
        do {
            let (d, r) = try await URLSession.shared.upload(for: req, from: body)
            guard let status = (r as? HTTPURLResponse)?.statusCode else { return .broke(sent: true) }
            return .got(status: status, has: String(decoding: d, as: UTF8.self).split(whereSeparator: \.isWhitespace).last.flatMap { Int($0) })
        } catch {
            // no connection was made: the hub heard none of it
            let none: [URLError.Code] = [.cannotFindHost, .cannotConnectToHost, .dnsLookupFailed, .notConnectedToInternet, .secureConnectionFailed, .appTransportSecurityRequiresSecureConnection]
            return .broke(sent: !none.contains((error as? URLError)?.code ?? .unknown))
        }
    }

    private func release() {
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
    }

    // where a path on the paired hub is (/voice/in?s=…), and its token
    static func target(_ link: String, _ path: String) -> (url: URL, token: String?)? {
        guard let p = URLComponents(string: path) else { return nil }
        let token = Pairing.token(link)
        guard let u = Pairing.http(link, path: p.path, query: p.queryItems ?? [], token: false) else { return nil }
        return (u, token)
    }

    static func permission() async -> Bool {
        await withCheckedContinuation { k in
            AVAudioApplication.requestRecordPermission { ok in k.resume(returning: ok) }
        }
    }

    // a tap's buffer at the microphone's rate as 16 kHz mono s16le
    nonisolated static func convert(_ buffer: AVAudioPCMBuffer, _ converter: AVAudioConverter, _ to: AVAudioFormat) -> Data? {
        let ratio = to.sampleRate / buffer.format.sampleRate
        let cap = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 32)
        guard let out = AVAudioPCMBuffer(pcmFormat: to, frameCapacity: cap) else { return nil }
        var fed = false
        var err: NSError?
        converter.convert(to: out, error: &err) { _, status in
            if fed { status.pointee = .noDataNow; return nil }
            fed = true
            status.pointee = .haveData
            return buffer
        }
        guard err == nil, out.frameLength > 0, let ch = out.int16ChannelData else { return nil }
        return Data(bytes: ch[0], count: Int(out.frameLength) * 2)
    }

    #if DEBUG
    private static var phase = 0.0
    // 0.2 s of a 440 Hz tone at 16 kHz s16le: not silence, so the hub's silence rule lets the words through
    private static func tone() -> Data {
        var d = Data(count: 6400)
        d.withUnsafeMutableBytes { raw in
            let p = raw.bindMemory(to: Int16.self)
            for i in 0..<3200 { p[i] = Int16(9000 * sin(phase)); phase += 2 * .pi * 440 / 16000 }
        }
        return d
    }
    #endif
    enum VoiceError: Error { case format }
}
