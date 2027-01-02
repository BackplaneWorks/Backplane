import ActivityKit
import Foundation
import SwiftUI
import Network
import zlib
import CryptoKit
import UIKit
import ImageIO
import UserNotifications

/// Per-socket RFC 1951 raw DEFLATE stream decoder (`zlib` with windowBits = -15 and `Z_SYNC_FLUSH`).
private final class RawInflater {
    private var stream = z_stream()
    private var active = false
    init?() {
        guard inflateInit2_(&stream, -15, ZLIB_VERSION, Int32(MemoryLayout<z_stream>.size)) == Z_OK else { return nil }
        self.active = true
    }
    deinit {
        if active { inflateEnd(&stream) }
    }
    func feed(_ data: Data, maxBytes: Int = 16 << 20) throws -> Data {
        guard active else { throw DError(code: "DEFLATE", message: "Stream closed") }
        var out = Data()
        out.reserveCapacity(min(data.count * 3, maxBytes))
        let chunkCap = 16384
        var buf = [UInt8](repeating: 0, count: chunkCap)
        try data.withUnsafeBytes { raw in
            guard let base = raw.bindMemory(to: UInt8.self).baseAddress else { return }
            stream.next_in = UnsafeMutablePointer(mutating: base)
            stream.avail_in = uInt(data.count)
            while true {
                let st: Int32 = buf.withUnsafeMutableBufferPointer { dst in
                    stream.next_out = dst.baseAddress
                    stream.avail_out = uInt(chunkCap)
                    return inflate(&stream, Z_SYNC_FLUSH)
                }
                let produced = chunkCap - Int(stream.avail_out)
                if produced > 0 {
                    if out.count + produced > maxBytes { throw DError(code: "DEFLATE", message: "Inflated frame exceeds limit") }
                    out.append(contentsOf: buf[0..<produced])
                }
                if st == Z_DATA_ERROR || st == Z_MEM_ERROR || st == Z_NEED_DICT || st == Z_STREAM_ERROR {
                    throw DError(code: "DEFLATE", message: "Corrupt deflate frame (\(st))")
                }
                if st == Z_STREAM_END {
                    throw DError(code: "DEFLATE", message: "Unexpected deflate stream end")
                }
                if stream.avail_in == 0 && produced < chunkCap { break }
            }
        }
        return out
    }
}

// The phone's whole link to a hub, docs/PHONE-DATA.md (data/1): one WebSocket of plain JSON data, typed values in, typed values out, a disk cache
// that paints at launch, deltas for the lists and the open thread only. No server-drawn views, no bridge, no engine.
@MainActor
@Observable
final class DataClient {
    /// A thread a link in a message asked to open (backplane://thread/<id>); the root screen takes it.
    var pendingThread: String?
    /// `/project` alone in a composer: the home screen opens its Add project sheet.
    var openAddProject = false
    /// `/project <address>` in a composer (the hub's kind "clone"): the Add project sheet opens on Clone from git with this repository, and `text` goes to clone.start
    var pendingClone: (repo: String, text: String)?
    /// Clone from git (feature clone, docs/CLONE.md): each job as its last `clone` push said, the sign-in's last word, and a count of `clone.repos` pushes (the list was read again)
    private(set) var cloneJobs: [String: DCloneJob] = [:]
    private(set) var cloneSignin: DCloneSignin?
    private(set) var cloneReposGen = 0
    /// Just paired: once the hub's bots are in, its uberbot's chat opens (phones have no setup; docs/ALWAYS-ON.md, D9).
    private var uberAfterPair = false
    /// a tapped link the hub resolved (DataLinks.swift): the root screen opens it; a link that opens nothing leaves a short note
    var linkTarget: DLinkTarget?
    var linkNote = ""
    /// New folder… waits for its name (DataSections.swift `DFolderAskAlert`), and what is typed of it
    var folderAsk: DFolderAsk?
    var folderName = ""
    /// pictures another app handed over (Open in / Share, an image file): the open thread's composer takes them, else the next thread opened
    var incomingImages: [Data] = []
    var incomingFiles: [URL] = []
    /// a project a link named: the list opens its group and scrolls to it
    var focusProject = ""
    var focusProjectPaged = false   // with focusProject: its page is on the path already (DataRoot.follow), the list only unfolds Projects
    #if DEBUG
    /// the link the last tap handed on (the UI tests read it: a system handler cannot be observed from the app)
    var lastLink = ""
    @ObservationIgnored private var fixtureActive = false
    @ObservationIgnored private var fixtureDataset: HomePreviewFixtures.Dataset?
    #endif
    static let shared = DataClient()
    enum Conn: String { case offline, connecting, online }

    // what is shown
    private(set) var conn: Conn = .offline { didSet { if conn == .online, !olderFailed.isEmpty { olderFailed = [] }; restartStrip() } }
    private(set) var hasAttemptedConnect = false
    // the hub's restarts (feature `restarting`, HubRestart): what the connection strip shows, kept current by one timer
    private(set) var restartLine: HubRestart.Line = .usual
    @ObservationIgnored private var favorites: [String: [DFavorite]] = [:]   // the starred models as last listed, by whose models they are (modelsPlace)
    @ObservationIgnored private var restarting: HubRestart.Note?   // the last hub.restarting since the last hello
    @ObservationIgnored private var hubBack: HubRestart.Note?      // hello.hubBack, as this connection joined
    @ObservationIgnored private var backShown = ""                  // the hubBack `at` already shown: once each
    @ObservationIgnored private var restartTimer: Task<Void, Never>?
    private(set) var needsRepair = false { didSet { if needsRepair { logPair("screen", "re-pair") } } }
    private(set) var failure = ""
    private(set) var projects: [DProject] = [] { didSet { refreshProjectLinks() } }
    private(set) var projectLinks = DProjectLinks()
    @ObservationIgnored private var projectTitles: [String: String] = [:]
    private func refreshProjectLinks() {
        // projects.list is paged. The sidebar may already know projects outside its first page.
        var titles = Dictionary(sectionProjectRefs.map { ($0.id, $0.title) }, uniquingKeysWith: { first, _ in first })
        for p in projects { titles[p.id] = p.title }
        guard titles != projectTitles else { return }
        projectTitles = titles
        projectLinks = DProjectLinks(titles.map { ($0.key, $0.value) })
    }
    private(set) var threads: [DThread] = []
    private(set) var entries: [String: [DEntry]] = [:]
    // the open thread's reply as far as it is written (LiveParas.swift): never in `entries`, so never saved or found; the voice reads its own (HandsFree)
    private var paraRows: (thread: String, rows: [LivePara]) = ("", [])
    @ObservationIgnored private var live = LiveParas() { didSet { if live.thread != paraRows.thread || live.rows != paraRows.rows { paraRows = (live.thread, live.rows) } } }
    func paras(_ id: String) -> [LivePara] { paraRows.thread == id ? paraRows.rows : [] }
    private(set) var older: [String: String] = [:]
    /// Threads whose last older page could not be read: Retry shows until it is pressed or the hub is back.
    private(set) var olderFailed: Set<String> = []
    private(set) var loadedThreads: Set<String> = []
    private(set) var listsLoaded = false
    var hasCachedSidebar: Bool { listsLoaded || !sections.isEmpty || !projects.isEmpty }
    // the projects whose "Settled (N)" row is open, kept on the device; their settled threads are read from the hub when it opens (feature `settled`)
    private(set) var settledOpen = Set(UserDefaults.standard.stringArray(forKey: "data.settled.open") ?? [])
    private(set) var settledMore: [String: String] = [:]   // a project's next page of settled threads
    private(set) var settledBusy: Set<String> = []
    let plots = PlotStore()
    /// The sheets of the schematic on show (the hub's `sheets`), top first.
    var hierarchy = DesignHierarchy()
    let voice = VoiceModel()
    let machines = MachinesModel()
    let notify = NotifyModel()
    let browserStart = BrowserStartModel()
    let ring = RingModel()
    let devices = DevicesModel()
    let terms = TermStore()
    /// Bots' cats (feature cats): rigs kept by look, colour and mood.
    let cats = CatStore()
    @ObservationIgnored var browserPanes: [UUID: BrowserPane] = [:]
    var browserGeneration: Int { gen }
    private(set) var bots: [DBot] = []
    private(set) var work: [String: DWork] = [:]
    // a subagent's own view (feature subview): read whole, then pushed whole as it moves; one open at a time
    private(set) var subView: DSubView?
    private(set) var subGone = false
    private var subOpen: DSubRoute?
    private var subSub = 0
    private(set) var locks: [DLock] = []
    private(set) var rooms: [DRoom] = []
    // swarms (feature swarm, docs/SWARM.md): every project's from swarm.list, and how often each room's `swarm` push came (the open swarm screen reads again when its own moves)
    private(set) var swarms: [DSwarmRow] = []
    /// where a new swarm's member may run (`swarm.list`'s `machines`: This machine, then each linked one; empty with none linked)
    private(set) var swarmPlaces: [DSwarmPlace] = []
    private(set) var swarmMoved: [String: Int] = [:]
    // what the hub says it can do beyond the base of data/1 (hello.features); a hub that names none takes no pictures
    private(set) var features: Set<String> = []
    // hello `notice`, newer from /hub/status: the banner
    private(set) var notice = HubNotice()
    // the designated home machine for Bub and shared state (docs/PHONE-DATA.md, The home)
    private(set) var home: DHome?
    /// The bot's presence (feature `presence`): nil from a hub that sends none, and the home's own line is drawn as before.
    private(set) var presence: DPresence?
    /// The fleet bar (feature `fleet`): nil for one machine or from a hub that sends none.
    private(set) var fleet: DFleet?
    /// The second-machine prompt (feature `secondmachine`): a Needs-you item on the home list; nil when the hub asks nothing.
    private(set) var secondPrompt: DSecondPrompt?
    private(set) var memoryConflicts: DMemoryConflicts?
    var memoryCards: [DMemoryConflict] { memoryConflicts?.conflicts.filter(\.visible) ?? [] }
    // a 0.14 home coming across (hello `migrating`, then `migrating` frames): the hub's card, until one of its buttons answers it (Migration.swift)
    private(set) var migration = DMigration()
    /// the card is open over the screen (a tap on its banner)
    var migrationOpen = false
    private(set) var migrationBusy = false
    private(set) var migrationError = ""
    // the GitHub star suggestion (feature "star"): shown while the hub says so, gone once decided on any device
    private(set) var star: DStarOffer?
    // the one-time telemetry notice (feature "telemetryNotice"): shown while the hub says so
    private(set) var telemetryNotice: DTelemetryNotice?
    /// the notice's Settings link: the root view opens Settings and sets it back
    var openSettings = false
    /// Hub notice when zero AI providers / accounts are configured or signed in (`hello.noProvider` / `info["provider.notice"]`)
    private(set) var noProvider: DNoProvider?
    var openAccounts = false
    var canSendImages: Bool { features.contains("images") }
    // the composer's own commands (hello.commands): the hub's table; none of them is ever a message
    struct Word: Equatable { let word, label, desc: String }
    private(set) var commands: [Word] = []
    struct Btw: Equatable { let q: String; var a: String }
    private(set) var btw: [String: Btw] = [:]
    struct SecretAsk: Decodable, Equatable { let name: String; let purpose: String }
    private(set) var secretAsks: [String: [SecretAsk]] = [:]
    var pairingError = "" { didSet { logPair("status", pairingError) } }
    var pairingBusy = false
    private(set) var links: [String] = []
    @ObservationIgnored private var pairingUnavailable = false
    @ObservationIgnored private var explicitlyUnpaired = false
    @ObservationIgnored private var protectedDataObserver: NSObjectProtocol?
    @ObservationIgnored private let pathMonitor = NWPathMonitor()
    @ObservationIgnored private let pathQueue = DispatchQueue(label: "dev.backplane.netpath", qos: .utility)
    @ObservationIgnored private var lastPathSatisfied: Bool?
    @ObservationIgnored private var lastPathInterfaceKey = ""
    @ObservationIgnored private var connectStartedAt: Date?
    @ObservationIgnored private var openingThread: (id: String, gen: Int)?
    @ObservationIgnored private let wsSession: URLSession = {
        let cfg = URLSessionConfiguration.default
        cfg.timeoutIntervalForRequest = 15
        cfg.urlCache = nil
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: cfg)
    }()
    var drafts: [String: String] = (UserDefaults.standard.dictionary(forKey: "data.drafts") as? [String: String]) ?? [:]
    // the strip over the composer (feature queue, docs/PHONE-DATA.md `thread.queue`): the hub's rows per thread, and this phone's own outbox (Outbox.swift):
    // what was written while the socket was down, kept on disk and sent in order with its clientId once connected
    private(set) var queues: [String: [DQueueRow]] = [:]
    private(set) var outbox = Outbox()
    /// Texts of the outbox whose first send is on its way: client ids.
    private var going: Set<String> = []
    // New sends must still queue behind replaying texts. The flush and row buttons skip them.
    private var replaying: Set<String> = []
    private var inFlightTexts: Set<String> { going.union(replaying) }
    /// a thread's last refusal or failed press in the strip, in the hub's words
    private(set) var queueError: [String: String] = [:]
    /// text put back into a thread's draft from outside the composer (Edit, a refusal): the open composer reads `drafts` again when `rev` moves
    struct DraftBack: Equatable { var thread = ""; var rev = 0 }
    private(set) var draftBack = DraftBack()
    /// Reply on a message (feature `reply`): per thread, the message the composer's strip answers; `replyFocus` moves when one is picked, so the box takes the keyboard
    private(set) var replying: [String: DReplyRef] = [:]
    struct ReplyFocus: Equatable { var thread = ""; var rev = 0 }
    private(set) var replyFocus = ReplyFocus()
    /// the predicted next prompts put away on this phone (DThread.suggest)
    var suggestAway = SuggestAway()
    var pendingImages: [String: [Data]] = [:] { didSet { for t in Set(oldValue.keys).union(pendingImages.keys) where oldValue[t] != pendingImages[t] { picturesOfDraft(t) } } }
    var pendingFiles: [String: [DAttachedFile]] = [:]
    /// What was boxed in the viewer, waiting with a thread's next message (BoxSelect.swift); its picture waits in `pendingImages`
    var pendingSelections: [String: [DesignSelection]] = [:]
    /// What agents do to the designs right now (AgentLive.swift)
    let agentLive = AgentLive()
    @ObservationIgnored private var uploadTasks: [String: [(UUID, Task<Void, Never>)]] = [:]
    // Project management panels (BOM, Checks, Lifecycle, Plan, Fab) watched via mgmt.watch & info pushes
    private(set) var mgmt: [String: Data] = [:]
    private(set) var mgmtRev: Int = 0
    private(set) var mgmtDigest: String = ""
    private(set) var mgmtProject: String = ""
    @ObservationIgnored private var mgmtAsked: String = ""

    // a tapped notification: the thread to open and the approval to land on. The views follow these
    var pushThread = ""
    var pushTarget: PushTarget?
    /// A notification's thread, for a screen that shows it already and may be scrolled up: it goes to the newest message, as Latest does. "": whichever is open.
    private(set) var newest = (thread: "", asks: 0)
    func showNewest(_ thread: String) { newest = (thread, newest.asks + 1) }
    /// Mailroom push cards marked read or unread on this phone (by entry id), shown at once; the hub keeps it (`push.ack`, `push.ack_all`) and
    /// says the same in the entries it sends next.
    var pushAcks: [String: Bool] = [:]
    func pushAcked(_ e: DEntry) -> Bool { pushAcks[e.id] ?? (e.push?.acked ?? false) }
    func pushAck(_ e: DEntry, _ acked: Bool) {
        pushAcks[e.id] = acked
        Task { _ = try? await call("push.ack", ["id": e.id, "acked": acked], as: DEmpty.self) }
    }
    func pushAckAll(_ thread: String, _ entries: [DEntry]) {
        for e in entries where e.push != nil { pushAcks[e.id] = true }
        Task { _ = try? await call("push.ack_all", ["thread": thread], as: DEmpty.self) }
    }
    var pushAccount = ""
    var pendingAsk = ""
    // the hub's quiet hours, as push.state says them
    private(set) var quiet = ""
    private(set) var quietUrgent = false

    // the hub being used: the first of the paired ones (HubList), or the home hub while that one cannot be reached (failover)
    var link: String? { onHome ? homeLink ?? links.first : links.first }
    /// the home hub (docs/pairing.md, Home hub): added by its offer, used while the hub in use cannot be reached
    private(set) var homeKey = UserDefaults.standard.string(forKey: "data.home") ?? ""
    private(set) var onHome = false
    private var homeLink: String? { homeKey.isEmpty ? nil : links.first { Pairing.key($0) == homeKey } }
    /// the key of the hub connected to now
    var usingKey: String { link.flatMap { Pairing.key($0) } ?? "" }
    /// the pairing screen is open over a paired hub, to add another (Settings → Add a hub)
    var adding = false
    var hubName: String { link.flatMap { Pairing.key($0) } ?? "" }
    /// Human-readable hub title: the hub's own machine name when known, falling back to its address or "Backplane".
    var hubDisplayName: String {
        if let n = home?.name.trimmingCharacters(in: .whitespacesAndNewlines), !n.isEmpty { return n }
        return hubName.isEmpty ? "Backplane" : hubName
    }

    /// What the lists show, as the bar's title: the machine picked or all of them; the hub's name while no machine is linked.
    var shownMachine: String { chips.first(where: \.on)?.displayLabel ?? hubDisplayName }

    @ObservationIgnored private let snapshotStore = SnapshotStore()
    @ObservationIgnored private var hubEpoch: String = ""
    /// Per-scope cursor for the sidebar/shell: advanced ONLY by `shell.sync` replies and `lists` pushes (never by `hello.seq` or `thread.open`).
    @ObservationIgnored private var shellSeq: UInt64 = 0
    /// Per-thread cursor: advanced ONLY by `thread.open` replies and that thread's own pushes (never by `hello.seq` or `shell.sync`).
    @ObservationIgnored private var threadSeqs: [String: UInt64] = [:]
    @ObservationIgnored private var dirtyThreads: Set<String> = []
    @ObservationIgnored private var deletedThreadsThisSync: Set<String> = []
    @ObservationIgnored private var activeThreadId: String?
    /// Last active thread restored from the hub's local shell snapshot so cold launch paints it on frame 1.
    private(set) var restoredThreadId: String?
    /// Set when the currently open thread is discovered deleted on reconnect so DataRoot pops it cleanly.
    var deletedOpenThread: String = ""
    #if DEBUG || BP_MEASURE
    @ObservationIgnored let launchStartNs: UInt64 = DispatchTime.now().uptimeNanoseconds
    @ObservationIgnored private var wakeStartNs: UInt64 = 0
    @ObservationIgnored private var firstPaintLogged = false
    @ObservationIgnored private var firstActionLogged = false
    #endif
    @ObservationIgnored private var task: URLSessionWebSocketTask?
    @ObservationIgnored private var inflater: RawInflater?
    @ObservationIgnored private var shellHashes: [String: String] = [:]
    @ObservationIgnored private var threadHashes: [String: [String: String]] = [:]
    @ObservationIgnored private var threadIds: [String: [String]] = [:]
    @ObservationIgnored private var subEntriesById: [String: DEntry] = [:]
    @ObservationIgnored private var subEntryIds: [String] = []
    @ObservationIgnored private var gen = 0
    /// Counts the connections: a picture that failed is asked for again when it grows (DPictureTries)
    private(set) var connection = 0
    @ObservationIgnored private var nextId = 1
    @ObservationIgnored private var calls: [Int: CheckedContinuation<Data, Error>] = [:]
    /// The calls whose result is wanted in the hub's own bytes, not written again (`callRaw(asSent:)`)
    @ObservationIgnored private var asSent: Set<Int> = []
    @ObservationIgnored private let heldSections = HeldReply()
    @ObservationIgnored private let heldSwarms = HeldReply()
    @ObservationIgnored private var backoff = 0.25
    @ObservationIgnored private var reconnectTask: Task<Void, Never>?
    @ObservationIgnored private var watchdog: Task<Void, Never>?
    @ObservationIgnored private var heard = Date()
    @ObservationIgnored private var listSub = 0
    @ObservationIgnored private var threadSub = 0
    @ObservationIgnored private var open: String?
    @ObservationIgnored private var openBot: DBot?   // the bot whose chat is open, as last listed (a home move follows it)
    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private var shellTask: Task<Void, Never>?
    @ObservationIgnored private var shellOwed: String? // the hub whose list has changes that are not on disk
    @ObservationIgnored private var shellHold = ShellHold()
    @ObservationIgnored private var placeSaved: SavedPlace? // as last written, alone or in the list
    @ObservationIgnored private var pushToken: String?
    @ObservationIgnored private var islandObservers = Set<String>()
    @ObservationIgnored private var downSince: Date?
    @ObservationIgnored private var probing = false
    @ObservationIgnored private var homeWatch: Task<Void, Never>?
    @ObservationIgnored private var offersDone: Set<String> = []
    @ObservationIgnored private var offerBusy = false

    init() {
        switch PairingStore.loadResult() {
        case .loaded(let loaded):
            links = loaded
            pairingUnavailable = false
        case .unavailable:
            links = []
            pairingUnavailable = true
        }
        #if DEBUG || BP_MEASURE || targetEnvironment(simulator)
        if let l = ProcessInfo.processInfo.environment["BACKPLANE_LINK"] { links = l.split(separator: " ").map(String.init); pairingUnavailable = false; if ProcessInfo.processInfo.environment["BACKPLANE_LINK_KEEP"] == "1" { PairingStore.save(links) } }
        #endif
        restoreStreamerNames()
        voice.client = self
        machines.client = self
        notify.client = self
        browserStart.client = self
        ring.client = self
        devices.client = self
        terms.client = self
        cats.client = self
        #if DEBUG
        if let fixtureMode = ProcessInfo.processInfo.environment["BACKPLANE_FIXTURE"], !fixtureMode.isEmpty {
            applyPreviewFixture(fixtureMode)
            return
        }
        #endif
        loadCache()
        watchIslands()
        protectedDataObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.protectedDataDidBecomeAvailableNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.reloadPairingIfNeeded()
            }
        }
        startNetworkMonitor()
        // Defer outbox disk read and WebSocket handshake by one runloop tick so frame-0 SwiftUI layout runs uncontended.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.loadOutbox()
            if !self.links.isEmpty, self.conn == .offline { self.connect() }
        }
        #if DEBUG
        // a simulator has no taps: what the form's Pair and the question's buttons call, from the environment
        let env = ProcessInfo.processInfo.environment
        if let t = env["BACKPLANE_PAIR_TEXT"], !t.isEmpty { Task { @MainActor in try? await Task.sleep(for: .seconds(1)); self.pair(t) } }
        #endif
    }

    private func startNetworkMonitor() {
        pathMonitor.pathUpdateHandler = { [weak self] path in
            let satisfied = path.status == .satisfied
            var tags: [String] = []
            if path.usesInterfaceType(.wifi) { tags.append("wifi") }
            if path.usesInterfaceType(.cellular) { tags.append("cell") }
            if path.usesInterfaceType(.wiredEthernet) { tags.append("eth") }
            if path.usesInterfaceType(.other) { tags.append("other") }
            let key = tags.joined(separator: ",")
            Task { @MainActor [weak self] in
                self?.handleNetworkPath(satisfied: satisfied, interfaceKey: key)
            }
        }
        pathMonitor.start(queue: pathQueue)
    }

    private func handleNetworkPath(satisfied: Bool, interfaceKey: String) {
        let wasSatisfied = lastPathSatisfied
        let changed = !lastPathInterfaceKey.isEmpty && lastPathInterfaceKey != interfaceKey
        lastPathSatisfied = satisfied
        lastPathInterfaceKey = interfaceKey
        let action = ConnectLifecycle.networkChangeAction(
            wasSatisfied: wasSatisfied,
            nowSatisfied: satisfied,
            interfaceKeyChanged: changed,
            conn: conn.rawValue,
            needsRepair: needsRepair,
            hasLink: link != nil,
            secondsSinceConnectStart: connectStartedAt.map { Date().timeIntervalSince($0) }
        )
        switch action {
        case .none:
            break
        case .reconnect:
            backoff = 0.25
            connect()
        case .verifyOnline:
            verifyOnlineSocket()
        }
    }

    func reloadPairingIfNeeded() {
        guard links.isEmpty, !explicitlyUnpaired else { return }
        switch PairingStore.loadResult() {
        case .loaded(let found):
            pairingUnavailable = false
            guard !found.isEmpty else { return }
            links = found
            loadCache()
            loadOutbox()
            if conn == .offline { connect() }
        case .unavailable:
            pairingUnavailable = true
        }
    }

    func markFirstPaint(_ screen: String) {
        #if DEBUG || BP_MEASURE
        guard !firstPaintLogged else { return }
        firstPaintLogged = true
        let ms = Double(DispatchTime.now().uptimeNanoseconds - launchStartNs) / 1e6
        NSLog("BPWake first_paint screen=%@ cached=%@ ms=%.1f", screen, String(hasCachedSidebar), ms)
        #endif
    }

    func markLocalAction(_ action: String) {
        #if DEBUG || BP_MEASURE
        guard !firstActionLogged else { return }
        firstActionLogged = true
        let base = wakeStartNs > 0 ? wakeStartNs : launchStartNs
        let ms = Double(DispatchTime.now().uptimeNanoseconds - base) / 1e6
        NSLog("BPWake first_local_action action=%@ online=%@ ms=%.1f", action, String(conn == .online), ms)
        #endif
    }

    func consumeRestoredThread() -> String? {
        let id = restoredThreadId
        restoredThreadId = nil
        return id
    }

    // MARK: pairing
    /// What a simulator check reads of pairing: statuses and hub addresses, never a link's secret. Debug builds only.
    private func logPair(_ what: String, _ text: String) {
        #if DEBUG
        NSLog("BPPAIR %@ %@", what, text)
        #endif
    }
    /// A pairing link that came from outside the app: nothing happens until the person says so.
    var askLink: String? { didSet { if let l = askLink { logPair("ask", Pairing.invitation(l)?.origin.absoluteString ?? Pairing.key(l) ?? "") } } }
    func opened(_ url: URL) {
        let s = url.absoluteString
        guard s.hasPrefix("backplane://") || s.hasPrefix(AppIdentity.scheme + "://"), Pairing.key(s) != nil || Pairing.invitation(s) != nil else { return }
        askLink = s
    }
    func pair(_ text: String) {
        if let invite = Pairing.invitation(text) {
            guard !pairingBusy else { return }
            pairingBusy = true; pairingError = "Connecting…"
            Task {
                defer { pairingBusy = false }
                if HubList.local(invite.routes) { pairingError = HubList.localText; return }
                do { let saved = try await Pairing.exchange(invite, name: UIDevice.current.name); pairingError = ""; adopt(saved) }
                catch { pairingError = (error as NSError).domain == "BackplanePairing" ? error.localizedDescription : Pairing.message("hub_unreachable") }
            }
            return
        }
        if Pairing.bareCode(text) { pairingError = "Enter the hub's address with the short code."; return }
        if Pairing.malformedInvitation(text) { pairingError = "Enter the complete invitation link or a valid eight-character code."; return }
        adopt(text.trimmingCharacters(in: .whitespacesAndNewlines))
    }
    private func adopt(_ link: String) {
        guard Pairing.key(link) != nil else { pairingError = "Enter the hub's address or pairing link."; return }
        explicitlyUnpaired = false
        pairingUnavailable = false
        let previous = usingKey
        links = HubList.adopt(links, link, key: Pairing.key)
        PairingStore.save(links)
        needsRepair = false; adding = false; uberAfterPair = true
        HubList.restoreAfterPairing(from: previous, to: usingKey, cache: { reset(); loadCache() }, outbox: loadOutbox)
        connect()
    }
    // MARK: Cloud Hubs (EnterprisePush.swift): a Cloud Hub is a hub like any other, reached at its address on the person's Enterprise server
    /// Connect to one of the account's Cloud Hubs: it becomes the hub in use.
    func connectCloud(_ id: String) {
        guard let l = EnterprisePush.shared.link(for: id) else { return }
        pairingError = ""; adopt(l)
    }
    /// Signing out of the account forgets its Cloud Hubs: their links carry its token.
    func forgetCloudHubs() {
        for k in links.filter({ Pairing.cloudId($0) != nil }).compactMap({ Pairing.key($0) }) { forgetHub(k) }
    }
    /// After signing in again: the Cloud Hub links take the account's new token, and the hub in use reconnects with it.
    func refreshCloudLinks() {
        let base = EnterprisePush.shared.baseURL
        var changed = false
        let next = links.map { l -> String in
            guard let id = Pairing.cloudId(l), l.hasPrefix(EnterpriseLogic.hubBase(base: base, id: id)), let fresh = EnterprisePush.shared.link(for: id), fresh != l else { return l }
            changed = true; return fresh
        }
        guard changed else { return }
        let first = next.first != links.first
        links = next; PairingStore.save(links)
        if first, !onHome { needsRepair = false; pairingError = ""; connect() }
    }
    /// A hub's name on the screen: a Cloud Hub by its name in the account, any other by its address.
    func hubLabel(_ key: String) -> String {
        guard let at = key.lastIndex(of: "~") else { return key }
        let name = EnterprisePush.shared.name(of: String(key[key.index(after: at)...]))
        return name.isEmpty ? Tr.k("mobile.enterprise.cloud") : name
    }
    /// Switch to another paired hub: it goes first, its disk cache paints at once, and the socket moves.
    func useHub(_ key: String) {
        #if DEBUG
        if fixtureActive { return }
        #endif
        guard Pairing.key(link ?? "") != key else { return }
        let next = HubList.use(links, key, key: Pairing.key)
        guard next != links else { return }
        close(); leaveHome(); links = next; PairingStore.save(links); reset(); loadCache(); loadOutbox()
        needsRepair = false; pairingError = ""; failure = ""
        connect()
    }
    /// Forget one hub; when it was the one in use, the next paired hub is used (none left: the pairing screen).
    func forgetHub(_ key: String) {
        #if DEBUG
        if fixtureActive { return }
        #endif
        let current = Pairing.key(link ?? "") == key
        uploads.forget(key); sentPhotos.forget(key)
        for b in BoxDraft.of(key, roomPostings.keys) { roomPostings[b] = nil }
        for b in BoxDraft.of(key, drafts.keys) { putDraft(b, "") }
        try? FileManager.default.removeItem(at: Self.outboxURL(key))
        try? FileManager.default.removeItem(at: Self.cacheURL(for: key))
        if shellOwed == key { shellOwed = nil } // or leaving it, below, would write it back
        snapshotStore.removeHub(key)
        links = HubList.forget(links, key, key: Pairing.key); PairingStore.save(links)
        if key == homeKey { setHome(""); if onHome { leaveHome(); close(); reset(); loadCache(); loadOutbox(); connect() } }
        guard current else { return }
        close(); reset(); loadCache(); loadOutbox(); needsRepair = false; pairingError = ""
        if link != nil { connect() } else { conn = .offline }
    }
    private func reset() {
        for tid in Array(photoBatches.keys) { expirePhotos(tid) }
        photoBatches.removeAll()
        saveTask?.cancel(); shellTask?.cancel(); shellTask = nil
        if let hub = shellOwed { snapshotStore.saveShellAsync(shellSnapshot(hub)) } // another hub is next: what was held of this one goes to disk now
        shellOwed = nil; shellHold = ShellHold(); placeSaved = nil
        hubEpoch = ""; shellSeq = 0; threadSeqs = [:]; dirtyThreads = []; deletedThreadsThisSync = []
        activeThreadId = nil; restoredThreadId = nil; deletedOpenThread = ""
        shellHashes = [:]; threadHashes = [:]; threadIds = [:]; subEntriesById = [:]; subEntryIds = []
        restarting = nil; hubBack = nil; restartStrip()
        home = nil; secondPrompt = nil; memoryConflicts = nil
        notice = HubNotice(); star = nil; telemetryNotice = nil; noProvider = nil; migration = DMigration(); migrationOpen = false; migrationError = ""
        dueThreads = []; dueThreadsHadSeq = false; dueProjects = []
        projects = []; threads = []; entries = [:]; older = [:]; olderFailed = []; olderUnknown = []; pageBoundaries = [:]; emptyPages = [:]; loadedThreads = []; listsLoaded = false; open = nil; queues = [:]; queueError = [:]
        features = []; sections = []; groupsTo = []; sideTabs = []; bots = []; rooms = []; swarms = []
        chips = []; machine = "" // another hub's machines
        needsSoundTracker.reset()
        hierarchy = DesignHierarchy()
        mgmt = [:]; mgmtDigest = ""; mgmtProject = ""; mgmtAsked = ""; mgmtRev += 1
    }

    // MARK: the Hub screen: plain HTTP from the pairing alone, whatever the socket is doing
    func hubHttp() -> HubHttp? {
        guard let link, let base = Pairing.http(link, path: "", token: false) else { return nil }
        return HubHttp(base: base.absoluteString, token: Pairing.token(link), always: Pairing.cloudId(link) != nil)
    }
    func heardNotice(_ n: HubNotice) { notice = n }

    private func syncPushChain() async {
        await enablePush()
        await registerPush()
        await syncPush()
    }

    // MARK: connection
    func connect() {
        #if DEBUG
        if fixtureActive { return }
        #endif
        hasAttemptedConnect = true
        guard let link, let base = Pairing.socket(link), var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return }
        c.queryItems = (c.queryItems ?? []) + [URLQueryItem(name: "data", value: "1"), URLQueryItem(name: "enc", value: "json"), URLQueryItem(name: "z", value: "deflate")]
        guard let url = c.url else { return }
        close()
        olderRequests.removeAll()
        gen += 1
        let g = gen
        conn = .connecting; connection += 1
        let t = wsSession.webSocketTask(with: url)
        t.maximumMessageSize = 16 << 20
        task = t
        let now = Date()
        heard = now
        connectStartedAt = now
        t.resume()
        receive(t, g)
        watchdog = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, g == self.gen else { return }
                let now = Date()
                let act = ConnectLifecycle.watchdogAction(
                    conn: self.conn.rawValue,
                    secondsSinceConnectStart: self.connectStartedAt.map { now.timeIntervalSince($0) },
                    secondsSinceHeard: now.timeIntervalSince(self.heard)
                )
                switch act {
                case .stop:
                    return
                case .timeout(let reason):
                    self.lost(g, reason)
                    return
                case .sleep(let seconds):
                    try? await Task.sleep(for: .seconds(seconds))
                }
            }
        }
    }
    private func close() {
        flushLists(refreshSections: false)
        streamerSending = false
        olderRequests.removeAll()
        gen += 1
        watchdog?.cancel(); reconnectTask?.cancel()
        task?.cancel(with: .goingAway, reason: nil); task = nil; voice.down()
        connectStartedAt = nil
        openingThread = nil
        inflater = nil
        for (_, k) in calls { k.resume(throwing: DError(code: "OFFLINE", message: "Offline")) }
        calls = [:]; asSent = []
        listSub = 0; threadSub = 0
        live.clear()
        mgmtAsked = ""
        lastLookKey = ""
        lookBeat?.cancel(); lookBeat = nil
        terms.disconnected()
    }
    @ObservationIgnored private var isForeground = true
    @ObservationIgnored private var lastLookKey = ""
    @ObservationIgnored private var lastLookAt = Date.distantPast
    @ObservationIgnored private var lookBeat: Task<Void, Never>?
    func setForeground(_ active: Bool) {
        isForeground = active
        if active { awake.want(!lanes.busy.isEmpty) } // the time ran out while the app was away: the next time it is left it gets it again
        sendDeskLook(force: false)
        if active { startLookBeat() } else { lookBeat?.cancel(); lookBeat = nil }
    }
    private func startLookBeat() {
        lookBeat?.cancel()
        lookBeat = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                guard let self, self.isForeground else { return }
                self.sendDeskLook(force: false)
            }
        }
    }
    private func sendDeskLook(force: Bool = false) {
        guard conn == .online, has("look") else { return }
        let thread = open ?? ""
        let focused = isForeground
        let key = "\(focused ? "1" : "0") \(thread)"
        let now = Date()
        if !force, lastLookKey == key, (!focused || now.timeIntervalSince(lastLookAt) < 60) { return }
        lastLookKey = key; lastLookAt = now
        Task { _ = try? await self.call("desk.look", ["thread": thread, "focused": focused], as: DEmpty.self) }
    }
    // the app came back to the front: a socket that died while suspended is replaced at once;
    // when it still looks online, actively ping with a short timeout to catch half-open TCP sockets immediately.
    func foreground() {
        #if DEBUG || BP_MEASURE
        wakeStartNs = DispatchTime.now().uptimeNanoseconds
        firstActionLogged = false
        #endif
        let now = Date()
        let action = ConnectLifecycle.foregroundAction(
            hasLink: link != nil,
            explicitlyUnpaired: explicitlyUnpaired,
            conn: conn.rawValue,
            needsRepair: needsRepair,
            hasTask: task != nil,
            hasSyncedLists: listSub != 0 && listsLoaded,
            secondsSinceConnectStart: connectStartedAt.map { now.timeIntervalSince($0) },
            secondsSinceHeard: now.timeIntervalSince(heard),
            dictating: voice.dictating
        )
        switch action {
        case .reloadPairing:
            reloadPairingIfNeeded()
        case .none, .waitInFlight:
            return
        case .reconnect:
            backoff = 0.25
            connect()
        case .resync:
            let g = gen
            Task { await self.synchronise(g) }
        case .ping:
            verifyOnlineSocket(comingBack: true)
        }
    }

    private func verifyOnlineSocket(comingBack: Bool = false) {
        guard let t = task else { backoff = 0.25; connect(); return }
        let g = gen
        var settled = false
        t.sendPing { [weak self] err in
            Task { @MainActor [weak self] in
                guard let self, !settled, g == self.gen else { return }
                settled = true
                if err != nil {
                    self.backoff = 0.25
                    self.connect()
                } else {
                    self.heard = Date()
                    self.sendDeskLook(force: false)
                    if self.listSub == 0 || !self.listsLoaded {
                        Task { await self.synchronise(g) }
                    } else if let active = self.open, self.threadSub == 0 {
                        self.openThread(active)
                    }
                    Task { await self.syncPush() }
                }
            }
        }
        Task { [weak self] in
            let ok = await ConnectLifecycle.answers(wait: { try? await Task.sleep(for: .seconds($0)) }, answered: { settled || self?.gen != g },
                                                    dictating: { comingBack && self?.voice.dictating == true })
            guard !ok, let self, !settled, g == self.gen else { return }
            settled = true
            self.backoff = 0.25
            self.connect()
        }
    }

    func backgroundFlush() {
        flushCacheNow()
    }
    private func receive(_ t: URLSessionWebSocketTask, _ g: Int) {
        t.receive { [weak self] r in
            Task { @MainActor [weak self] in
                guard let self, g == self.gen else { return }
                switch r {
                case .success(let m):
                    self.heard = Date()
                    switch m {
                    case .string(let s): self.handle(Data(s.utf8), g)
                    case .data(let d):
                        let raw: Data
                        if let inf = self.inflater {
                            do { raw = try inf.feed(d) }
                            catch { self.lost(g, "deflate"); return }
                        } else {
                            raw = d
                        }
                        if PlotStore.isPlot(raw) { self.plots.receive(raw) } else { self.handle(raw, g) }
                    @unknown default: break
                    }
                    if g == self.gen { self.receive(t, g) }
                case .failure(let e):
                    let status = (t.response as? HTTPURLResponse)?.statusCode ?? 0
                    if status == 401 || status == 403 { self.needsRepair = true }
                    self.lost(g, status == 0 ? (e as NSError).localizedDescription : "HTTP \(status)")
                }
            }
        }
    }
    private func lost(_ g: Int, _ why: String) {
        guard g == gen else { return }
        failure = why
        close()
        conn = .offline
        if downSince == nil { downSince = Date() }
        if onHome, needsRepair { needsRepair = false; leaveHome(); reset(); loadCache(); loadOutbox(); connect(); return }   // the home refused this phone: back to the hub chosen
        guard link != nil, !needsRepair else { return }
        failover()
        let wait = backoff
        backoff = min(backoff * 2, 4)
        reconnectTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            guard !Task.isCancelled else { return }
            self?.connect()
        }
    }

    /// The strip's line now, and the one timer for when it changes next (HubRestart.next).
    private func restartStrip() {
        let now = Date(), online = conn == .online
        let l = HubRestart.line(restarting: restarting, back: hubBack, online: online, now: now)
        if l != restartLine { restartLine = l }
        restartTimer?.cancel(); restartTimer = nil
        guard let at = HubRestart.next(restarting: restarting, back: hubBack, online: online, now: now) else { return }
        restartTimer = Task { [weak self] in
            try? await Task.sleep(for: .seconds(at.timeIntervalSince(now)))
            guard !Task.isCancelled else { return }
            self?.restartStrip()
        }
    }

    // MARK: the home hub (docs/pairing.md, Home hub): its offer, carried out with no dialog, and failing over to it
    private func setHome(_ k: String) { homeKey = k; UserDefaults.standard.set(k, forKey: "data.home") }
    private func leaveHome() { onHome = false; homeWatch?.cancel(); homeWatch = nil; downSince = nil }
    private func heardOffer(_ text: String) {
        guard !onHome, !offerBusy, let o = HubList.offer(text) else { return }
        let plan = HubList.plan(text, links: links, token: link.flatMap(Pairing.token), done: offersDone, key: Pairing.key)
        logPair("offer", "\(o.url) \(String(describing: plan).prefix { $0 != "(" })")   // never the plan itself: same holds the token
        switch plan {
        case .none: return
        case .known(let k): if o.why == "home" { setHome(k) }; offerDone(o.id, true)
        case .same(let k, let l): offerBusy = true; Task { await self.tryOffer(o, k) { try await Self.takes(l); return l } }
        case .take(let k): offerBusy = true; Task {
            await self.tryOffer(o, k) {
                let r: DOfferLink = try await self.call("hub.offer.take", ["id": o.id])
                guard let invite = Pairing.invitation(r.link) else { throw DError(code: "BAD_LINK", message: "not a pairing link") }
                return try await Pairing.exchange(invite, name: UIDevice.current.name)
            }
        }
        }
    }
    private struct DOfferLink: Decodable { let link: String }
    /// a few tries with a longer wait each time; the hub added second (the one in use stays), the home when the offer says so, then hub.offer.done
    private func tryOffer(_ o: HubList.Offer, _ k: String, _ get: () async throws -> String) async {
        defer { offerBusy = false }
        for n in 0..<3 {
            if n > 0 { try? await Task.sleep(for: .seconds(Double(2 << n))) }
            do {
                let l = try await get()
                links = HubList.added(links, l, key: Pairing.key); PairingStore.save(links)
                if o.why == "home" { setHome(Pairing.key(l) ?? k) }
                logPair("added", o.url)
                offerDone(o.id, true); return
            } catch { logPair("offer-retry", error.localizedDescription) }
        }
        offerDone(o.id, false)
    }
    private func offerDone(_ id: String, _ ok: Bool) {
        offersDone.insert(id)
        Task { let _: DEmpty? = try? await call("hub.offer.done", ["id": id, "ok": ok]) }
    }
    /// the same device token at the offered hub: kept only once that hub takes it
    private static func takes(_ link: String) async throws {
        guard let url = Pairing.http(link, path: "/client/capabilities", token: false), let t = Pairing.token(link) else { throw URLError(.badURL) }
        var r = URLRequest(url: url); r.timeoutInterval = 8
        r.setValue("Bearer " + t, forHTTPHeaderField: "Authorization"); r.setValue("native", forHTTPHeaderField: "X-Backplane-Client")
        let (_, resp) = try await URLSession(configuration: .ephemeral).data(for: r)
        guard (resp as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.userAuthenticationRequired) }
    }
    /// whether a hub answers at all (/hello needs no credential)
    private static func answers(_ link: String) async -> Bool {
        guard let url = Pairing.http(link, path: "/hello", token: false) else { return false }
        var r = URLRequest(url: url); r.timeoutInterval = 4
        // a Cloud Hub's Enterprise server lets nothing through without the account's token
        if Pairing.cloudId(link) != nil, let t = Pairing.token(link) { r.setValue("Bearer " + t, forHTTPHeaderField: "Authorization") }
        return ((try? await URLSession(configuration: .ephemeral).data(for: r))?.1 as? HTTPURLResponse)?.statusCode == 200
    }
    /// the hub in use has not answered for a while: the home, when it answers (HubList.onHome decides)
    private func failover() {
        guard !onHome, !probing, let home = homeLink, let main = links.first, let since = downSince else { return }
        let down = Date().timeIntervalSince(since)
        guard HubList.onHome(main: Pairing.key(main) ?? "", home: homeKey, now: false, down: down, homeUp: true, mainUp: false) else { return }
        let probe = HubList.Probe(main: main, home: home, outage: since)
        probing = true
        Task {
            defer { probing = false }
            let up = await Self.answers(home)
            guard let current = links.first, let fallback = homeLink,
                  probe == HubList.Probe(main: current, home: fallback, outage: downSince) else { return }
            guard !onHome, HubList.onHome(main: Pairing.key(main) ?? "", home: homeKey, now: false, down: down, homeUp: up, mainUp: false) else { return }
            logPair("home", homeKey)
            close(); onHome = true; reset(); loadCache(); loadOutbox(); connect()
            homeWatch = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(10))
                    guard let self, self.onHome, let m = self.links.first else { return }
                    let back = await Self.answers(m)
                    guard !Task.isCancelled, self.onHome, self.links.first == m, self.homeLink == home else { return }
                    if !HubList.onHome(main: Pairing.key(m) ?? "", home: self.homeKey, now: true, down: 0, homeUp: true, mainUp: back) {
                        self.logPair("back", Pairing.key(m) ?? "")
                        self.close(); self.leaveHome(); self.reset(); self.loadCache(); self.loadOutbox(); self.connect(); return
                    }
                }
            }
        }
    }

    // MARK: frames
    private func handle(_ data: Data, _ g: Int) {
        guard let o = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any], let t = o["t"] as? String else { return }
        switch t {
        case "hello":
            guard (o["proto"] as? String)?.hasPrefix("data/") == true else { failure = "This hub does not speak the phone data protocol (update it)."; lost(g, failure); return }
            inflater = (o["z"] as? String) == "deflate" ? RawInflater() : nil
            features = Set((o["features"] as? [String]) ?? [])
            hierarchy = DesignHierarchy()
            let incomingEpoch = o["epoch"] as? String
            if let ep = incomingEpoch, !ep.isEmpty {
                if !hubEpoch.isEmpty && hubEpoch != ep {
                    shellSeq = 0
                    threadSeqs = [:]
                }
                hubEpoch = ep
            }
            deletedThreadsThisSync = []
            home = WireJSON.decode(o["home"], as: DHome.self)
            presence = WireJSON.decode(o["presence"], as: DPresence.self)
            fleet = WireJSON.decode(o["fleet"], as: DFleet.self)
            secondPrompt = WireJSON.decode(o["secondMachinePrompt"], as: DSecondPrompt.self)
            heardMemoryConflicts(o)
            notice = HubRescue.notice(o["notice"] as? [String: Any])
            heardMigration(o["migrating"])
            commands = ((o["commands"] as? [[String: Any]]) ?? []).map { Word(word: $0["word"] as? String ?? "", label: $0["label"] as? String ?? "", desc: $0["desc"] as? String ?? "") }
            restarting = nil
            if let b = HubRestart.back(o["hubBack"]), b.at != backShown { backShown = b.at; hubBack = HubRestart.Note(text: b.text, heard: Date()) } else { hubBack = nil }
            needsRepair = false; conn = .online; pieceTask?.cancel(); uploads.wake(); failure = ""; backoff = 0.25; plots.reset(); agentLive.clear(); voice.connected()
            heardStreamer(o["streamer"] as? Bool)
            if !onHome { downSince = nil }
            Task { await self.synchronise(g) }
            heardOffer(o["hubOffer"] as? String ?? "")
            heardFavorites(o["favoriteModels"])
            noProvider = DNoProvider.of(o["noProvider"])
            if let s = o["notifySound"] as? Bool { notifySoundEnabled = s }
            if let v = o["notifySoundVolume"] as? Int { notifySoundVolume = max(0, min(100, v)) }
            else if let v = o["notifySoundVolume"] as? Double { notifySoundVolume = max(0, min(100, Int(v.rounded()))) }
            needsSoundTracker.reset()
        case "reply":
            guard let id = o["id"] as? Int ?? (o["id"] as? Double).map(Int.init), let k = calls.removeValue(forKey: id) else { return }
            let raw = asSent.contains(id) ? BytePatch.objectResult(data, id: id, reply: o) : nil
            if o["ok"] as? Bool == true {
                k.resume(returning: raw ?? o["result"].flatMap { $0 is NSNull ? nil : WireJSON.data($0) } ?? Data("{}".utf8))
            } else if let e = o["error"] as? [String: Any] {
                k.resume(throwing: DError(code: e["code"] as? String ?? "ERROR", message: e["message"] as? String ?? ""))
            } else { k.resume(throwing: DError(code: o["errorCode"] as? String ?? "ERROR", message: o["error"] as? String ?? "The hub refused")) }
        case "streamer": heardStreamer(o["on"] as? Bool)
        case "d": push(o)
        case "voice": voice.frame(o)
        case "plot": plots.receiveJSON(o) // why a view has nothing to show (the plots themselves come as binary frames)
        case "sheets": hierarchy.receive(o)
        case "star": star = DStarOffer.of(o["offer"])
        case "hub.restarting": if let t = HubRestart.restarting(o) { restarting = HubRestart.Note(text: t, heard: Date()); restartStrip() }
        case "telemetry.notice": telemetryNotice = DTelemetryNotice.of(o["notice"])
        case "migrating": heardMigration(o)
        case "info":
            if let info = o["info"] as? [String: Any] {
                if let v = info["hub.offer"] as? String { heardOffer(v) }
                if let v = info["hub.notice"] as? String { heardNotice(HubRescue.noticeInfo(v)) }
                // back after a crash, said while this app stayed joined (Android: heardBack): once per note, as at hello
                if let b = HubRestart.back(info["hub.back"]), b.at != backShown { backShown = b.at; hubBack = HubRestart.Note(text: b.text, heard: Date()); restartStrip() }
                if info.keys.contains("provider.notice") { noProvider = DNoProvider.of(info["provider.notice"]) }
                for pane in browserPanes.values { pane.receive(info) }
                heardMgmt(info)
            }
        case "shot":
            for pane in browserPanes.values where pane.owner == o["bot"] as? String { pane.refresh() }
        default: break
        }
    }

    private func heardMgmt(_ info: [String: Any]) {
        let keys = info.keys.filter { $0.hasPrefix("mgmt.") || $0.hasPrefix("kicad.checks.") || $0.hasPrefix("review.") }
        guard !keys.isEmpty else { return }
        var next = mgmt
        for k in keys {
            if let s = info[k] as? String {
                if s.isEmpty { next.removeValue(forKey: k) }
                else { next[k] = Data(s.utf8) }
            } else if let obj = info[k] as? [String: Any], let data = WireJSON.data(obj) {
                next[k] = data
            }
        }
        mgmt = next
        mgmtRev += 1
    }

    private func callRaw(_ m: String, _ p: [String: Any] = [:], asSent sent: Bool = false) async throws -> Data {
        guard conn != .offline, let task else { throw DError(code: "OFFLINE", message: "Offline") }
        let id = nextId; nextId += 1
        guard let msg = WireJSON.data(["id": id, "m": m, "p": p]) else { throw DError(code: "BAD_PARAMS", message: "Not JSON: \(m)") }
        let page = p["page"] as? String ?? ""
        if sent { asSent.insert(id) }
        defer { asSent.remove(id) }
        return try await withCheckedThrowingContinuation { k in
            calls[id] = k
            task.send(.string(String(decoding: msg, as: UTF8.self))) { [weak self] e in
                if let e { Task { @MainActor in self?.calls.removeValue(forKey: id)?.resume(throwing: e) } }
            }
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(ConnectLifecycle.callWait(m, page: page)))
                self?.calls.removeValue(forKey: id)?.resume(throwing: DError(code: "TIMEOUT", message: "The hub did not answer"))
            }
        }
    }

    func call<T: Decodable>(_ m: String, _ p: [String: Any] = [:], as: T.Type = T.self) async throws -> T {
        // The two bundled reads can carry hundreds of rows. Decode the hub's result
        // directly instead of serialising the parsed object back to JSON first.
        let data = try await callRaw(m, p, asSent: m == "thread.open" || m == "shell.sync")
        return try JSONDecoder().decode(T.self, from: data)
    }
    /// `call` for an answer read again and again: the hub may send what changed in the one `held` has.
    private func callHeld<T: Decodable>(_ held: HeldReply, _ m: String, _ p: [String: Any], as: T.Type = T.self) async throws -> T {
        let data = try await held.read { have in try await callRaw(m, p.merging(["have": have]) { $1 }, asSent: true) }
        return try JSONDecoder().decode(T.self, from: data)
    }

    // MARK: sync
    private func synchronise(_ g: Int) async {
        #if DEBUG || BP_MEASURE
        let syncStartNs = DispatchTime.now().uptimeNanoseconds
        #endif
        let targetOpen = open
        let useOpen = has("open")
        do {
            // Fire open-thread catch-up IN PARALLEL with shell.sync on hello (1 RTT instead of 3+ RTTs).
            async let openTask: Void = { @MainActor in
                guard let tid = targetOpen else { return }
                if useOpen {
                    await self.openThreadBundled(tid, g)
                } else {
                    _ = try? await self.subscribeThread(tid, g)
                    await self.refreshThread(tid)
                }
            }()

            if has("shell") && machine.isEmpty {
                var have = shellHashes
                if sections.isEmpty { have.removeValue(forKey: "@sections") }
                if projects.isEmpty { have = have.filter { !$0.key.hasPrefix("p:") } }
                var params: [String: Any] = ["have": have, "settled": 25, "open": Array(sectionsOpen)]
                if has("seqDelta"), !hubEpoch.isEmpty, shellSeq > 0, have["@sections"] != nil, have["@open"] != nil {
                    params["sinceSeq"] = shellSeq
                    params["epoch"] = hubEpoch
                }
                let r: DShellSyncReply = try await call("shell.sync", params)
                guard g == gen else { return }
                listSub = r.sub
                flushStarts()
                Task { await self.flushOutbox(g) }
                flushLists()
                let cur = SnapshotReconcile.advanceCursor(currentEpoch: hubEpoch, currentSeq: shellSeq, incomingEpoch: r.epoch, incomingSeq: r.seq)
                hubEpoch = cur.epoch; shellSeq = cur.seq
                if !r.unchanged {
                    let removed = Set(r.removed ?? [])
                    let changedPids = Set((r.projects ?? []).map(\.id))
                    let gotThreads = r.threads ?? []
                    if let active = open, SnapshotReconcile.isThreadRemovedByShell(
                        threadId: active,
                        removedProjectIds: removed,
                        updatedProjectIds: changedPids,
                        updatedThreads: gotThreads,
                        knownThreads: threads
                    ) {
                        markThreadDeleted(active)
                    }
                    if !removed.isEmpty || !changedPids.isEmpty {
                        let nextProjects = (projects.filter { !removed.contains($0.id) && !changedPids.contains($0.id) } + (r.projects ?? [])).sorted { $0.updatedAt > $1.updatedAt }
                        let nextThreads = (threads.filter { !removed.contains($0.project) && !changedPids.contains($0.project) } + gotThreads).sorted { $0.updatedAt > $1.updatedAt }
                        if nextProjects != projects { projects = nextProjects }
                        if nextThreads != threads { threads = nextThreads }
                    } else if !gotThreads.isEmpty {
                        var byId = Dictionary(uniqueKeysWithValues: threads.map { ($0.id, $0) })
                        for t in gotThreads { byId[t.id] = t }
                        let nextThreads = Array(byId.values).sorted { $0.updatedAt > $1.updatedAt }
                        if nextThreads != threads { threads = nextThreads }
                    }
                    if machine.isEmpty, let s = r.sections { // (not when a machine was picked meanwhile)
                        if s.sections != sections { sections = s.sections; observeNeedsSound(s.sections) }
                        if s.groupsTo != groupsTo { groupsTo = s.groupsTo }
                        if s.tabs != sideTabs { sideTabs = s.tabs }
                        takeChips(s.machines)
                    }
                    if machine.isEmpty, let h = r.h { shellHashes = h }
                    listsLoaded = true; scheduleSave()
                } else {
                    listsLoaded = true
                }
                #if DEBUG || BP_MEASURE
                let shellMs = Double(DispatchTime.now().uptimeNanoseconds - syncStartNs) / 1e6
                NSLog("BPWake shell_sync unchanged=%@ ms=%.1f", String(r.unchanged), shellMs)
                #endif
            } else {
                let s: DSubReply = try await call("subscribe", ["topic": "lists"]); guard g == gen else { return }; listSub = s.sub
                flushStarts()
                Task { await self.flushOutbox(g) }
                async let p = loadProjects(g), t = loadThreads(g), sec: Void = loadSections()
                _ = try await (p, t, sec)
            }

            _ = await openTask
            guard g == gen else { return }
            #if DEBUG || BP_MEASURE
            let base = wakeStartNs > 0 ? wakeStartNs : launchStartNs
            let catchupMs = Double(DispatchTime.now().uptimeNanoseconds - base) / 1e6
            let syncMs = Double(DispatchTime.now().uptimeNanoseconds - syncStartNs) / 1e6
            NSLog("BPWake catchup_complete sync_ms=%.1f total_ms=%.1f", syncMs, catchupMs)
            #endif
            sendDeskLook(force: true)
            if isForeground { startLookBeat() }
            if let r = subOpen { subSub = 0; await readSub(r, g) }
            terms.resync()

            // Defer non-critical background syncs so they never block first paint or active thread catch-up.
            Task { [weak self] in
                guard let self, g == self.gen else { return }
                async let hist: Void = self.loadHistory()
                async let botsTask: Void = self.loadBots()
                async let swarmsTask: Void = self.loadSwarms()
                async let voiceTask: Void = self.voice.resync()
                async let pushTask: Void = self.syncPushChain()
                async let locksTask: Void = self.loadLocks()
                async let starTask: Void = self.loadStar()
                async let telTask: Void = self.loadTelemetryNotice()
                _ = await (hist, botsTask, swarmsTask, voiceTask, pushTask, locksTask, starTask, telTask)
            }
        } catch {
            // Never leave conn == .online with listSub == 0 (strands the user on an empty/unsynced screen).
            if g == gen { lost(g, error.localizedDescription) }
        }
    }

    private func markThreadDeleted(_ id: String) {
        forgetThread(id)
        if activeThreadId == id { activeThreadId = nil }
        if open == id {
            open = nil
            live.leave(id)
            deletedOpenThread = id
        }
    }
    /// Everything held of a thread that is gone. What is still on its way for it is dropped as it lands (deletedThreadsThisSync).
    private func forgetThread(_ id: String) {
        deletedThreadsThisSync.insert(id)
        threads.removeAll { $0.id == id }
        entries[id] = nil; older[id] = nil; olderRequests[id] = nil; olderFailed.remove(id)
        olderUnknown.remove(id); pageBoundaries[id] = nil; emptyPages[id] = nil
        threadHashes[id] = nil; threadIds[id] = nil; threadSeqs[id] = nil
        loadedThreads.remove(id); dirtyThreads.remove(id)
        if let hub = link.flatMap({ Pairing.key($0) }) { snapshotStore.removeThreadAsync(hubKey: hub, threadId: id) }
        scheduleSave()
    }
    func refresh() async { guard conn == .online else { return }; let g = gen; _ = try? await loadProjects(g); _ = try? await loadThreads(g); await loadLocks(); await loadHistory(); await loadSwarms(); await loadSections() }
    // MARK: The sidebar's sections (feature sections, docs/ALWAYS-ON.md section 8): Needs you, Pinned, Active, the groups, Quiet, as the hub presents them
    private(set) var sections: [DSection] = [] { didSet { refreshProjectLinks() } }
    private(set) var groupsTo: [DGroupTo] = []
    private(set) var sideTabs: [DSideTab] = []
    private var streamerChoices = (try? JSONDecoder().decode([String: StreamerChoice].self,
        from: UserDefaults.standard.data(forKey: "privacy.streamer") ?? Data())) ?? [:]
    private var streamerChoice: StreamerChoice { streamerChoices[usingKey] ?? StreamerChoice() }
    var streamer: Bool { streamerChoice.on || focusHides }
    /// The person's own switch, which a Focus never touches.
    var streamerOwn: Bool { streamerChoice.on }
    /// A Focus on this phone hides names now (SurfaceCenter).
    private(set) var focusHides = false
    func hush(_ on: Bool) {
        guard on != focusHides else { return }
        if on && !streamer { clearOutside() }
        focusHides = on
        restoreStreamerNames()
    }
    /// The paired hubs under Streamer Mode, as chosen on this phone.
    var streamerHubs: Set<String> { focusHides ? Set(links.compactMap { Pairing.key($0) }) : Set(streamerChoices.filter { $0.value.on }.keys) }
    var streamerMasks: [String: StreamerMask] = [:]
    @ObservationIgnored private var streamerSending = false

    private func saveStreamer(_ choice: StreamerChoice) {
        if choice.on && !streamer { clearOutside() }
        streamerChoices[usingKey] = choice
        restoreStreamerNames()
        UserDefaults.standard.set(try? JSONEncoder().encode(streamerChoices), forKey: "privacy.streamer")
    }
    /// Nothing with a name on it stays in Notification Center or on the Lock Screen.
    private func clearOutside() {
            UNUserNotificationCenter.current().removeAllDeliveredNotifications()
            UNUserNotificationCenter.current().removeAllPendingNotificationRequests()
            // the Live Activity stays, with nothing on it: the hub's next word is redacted too
            for activity in Island.activities {
                var s = activity.content.state
                s.private = true; s.approvalText = nil; s.quick = nil; s.tool = nil; s.summary = nil
                s.lines = s.lines.map { .init(thread: $0.thread, title: "•••", doing: "Working", startedAt: $0.startedAt) }
                Task { await activity.update(ActivityContent(state: s, staleDate: activity.content.staleDate)) }
            }
    }

    func setStreamer(_ on: Bool) {
        var choice = streamerChoice
        choice.choose(on)
        let was = streamer, waiting = SurfaceCenter.shared.whole.pendingCount
        saveStreamer(choice)
        if on, !was, waiting > 0 { AlertActions.remind(waiting) }
        flushStreamer()
    }

    private func heardStreamer(_ value: Bool?) {
        guard let value else { return }
        var choice = streamerChoice
        choice.receive(value)
        saveStreamer(choice)
        flushStreamer()
    }

    private func flushStreamer() {
        guard !streamerSending, streamerChoice.pending, conn == .online, has("streamer") else { return }
        let g = gen, key = usingKey, value = streamerChoice.on
        streamerSending = true
        Task {
            guard g == gen, key == usingKey else { return }
            let ok = (try? await call("streamer.set", ["on": value], as: DEmpty.self)) != nil
            guard g == gen, key == usingKey else { return }
            streamerSending = false
            if ok {
                var choice = streamerChoice
                choice.acknowledged(value)
                saveStreamer(choice)
                flushStreamer()
            }
        }
    }

    var notifySoundEnabled = true
    var notifySoundVolume = 100
    @ObservationIgnored private var needsSoundTracker = NeedsSoundTracker()
    private func observeNeedsSound(_ list: [DSection]) {
        let ids = list.filter { $0.id == "needs" }.flatMap { $0.rows.map(\.id) }
        if needsSoundTracker.observe(ids, enabled: notifySoundEnabled && notifySoundVolume > 0 && AppSettings.shared.alertSound) {
            NotifySound.play(volume: notifySoundVolume)
        }
    }
    private(set) var sectionsOpen = OpenLists.kept(UserDefaults.standard.stringArray(forKey: "data.sections.open") ?? [])
    func loadSections() async {
        let asked = machine
        guard has("sections"),
              let r: DSections = try? await callHeld(heldSections, "sidebar.sections", machineQ(["open": Array(sectionsOpen)])),
              asked == machine else { return } // (another machine was picked meanwhile: its own read is on the way)
        takeChips(r.machines)
        var changed = false
        if r.sections != sections { sections = r.sections; observeNeedsSound(r.sections); changed = true }
        if r.groupsTo != groupsTo { groupsTo = r.groupsTo; changed = true }
        if r.tabs != sideTabs { sideTabs = r.tabs; changed = true }
        if changed { scheduleSave() }
    }
    func toggleSection(_ toggle: String) {
        sectionsOpen = OpenLists.pressed(toggle, in: sectionsOpen)
        UserDefaults.standard.set(Array(sectionsOpen), forKey: "data.sections.open"); Task { await loadSections() }
    }
    func sidebarAct(_ action: String, _ value: String) async { _ = try? await call("sidebar.act", ["action": action, "value": value]) as DEmpty; await loadSections() }
    /// Why a press did nothing, as the note over the screen (`say`): `failure` is drawn only while offline, so a refusal put there was never seen.
    func refused(_ e: Error) { say(why(e)) }
    private func why(_ e: Error) -> String { conn == .online ? e.localizedDescription : Tr.t("Not connected to the hub.") }
    /// `sidebarAct` for a press in a row's menu, on its buttons or by a swipe: a refusal is shown.
    func rowAct(_ action: String, _ value: String) async {
        let source = hubKey
        do {
            let _: DEmpty = try await call("sidebar.act", ["action": action, "value": value])
            if action == "mark-all-read" && source == hubKey { await syncPush() }
        }
        catch { refused(error) }
        await loadSections()
    }
    /// A section row's snooze or wake by the hub's own value (the row's `snooze` option or `wake`: "<thread>|1h", "|tomorrow", "|1w", "|off").
    func snoozeRow(_ value: String) async { await rowAct("row-snooze", value) }
    /// A project's page opened here: a visit, so the bench (Recent) follows this phone too. The hub writes it at most once in ten minutes; an
    /// older hub refuses the action, which changes nothing.
    func visitProject(_ key: String) async { guard has("sections"), !key.isEmpty else { return }; _ = try? await call("sidebar.act", ["action": "project-page", "value": key]) as DEmpty }
    /// A section row's menu item for a thread of this hub (the hub's `menu`: pin, unpin, settle, unsettle, archive): `thread.act`, then the sections as the hub has them now.
    func sectionThreadAct(_ id: String, _ action: String) async { await threadAct(id, action); await loadSections() }
    func projectPage(_ key: String, done: Bool, older: Bool = false) async throws -> DProjectPage? {
        guard has("sections") else { return nil }
        let r: DSections = try await call("sidebar.sections", ["open": Array(sectionsOpen) + (older ? ["page-older"] : []), "page": key, "pageDone": done])
        return r.page
    }
    private var sectionsDue = false
    /// a thread or project moved (a push): ask for the sections again, once for a burst
    private func sectionsMoved() { guard has("sections"), !sectionsDue else { return }; sectionsDue = true; Task { try? await Task.sleep(nanoseconds: 400_000_000); sectionsDue = false; await loadSections() } }
    // MARK: Conversation history (feature history): the old Scratch chats, found and opened, never a place to start one
    private(set) var history = DHistory()
    private(set) var historyOpen = UserDefaults.standard.bool(forKey: "data.history.open")
    func setHistory(open on: Bool) { historyOpen = on; UserDefaults.standard.set(on, forKey: "data.history.open") }
    func loadHistory(more: Bool = false) async {
        guard has("history") else { return }
        if more && history.next == nil { return }
        var q: [String: Any] = ["limit": 50]; if more, let c = history.next { q["before"] = c }
        guard var r: DHistory = try? await call("history.list", q) else { return }
        if more { r.threads = history.threads + r.threads }
        history = r
    }
    private var historyDue = false
    /// a chat of the group moved (a push): ask for the group again, once for a burst
    private func historyMoved() { guard !historyDue else { return }; historyDue = true; Task { try? await Task.sleep(nanoseconds: 300_000_000); historyDue = false; await loadHistory() } }
    func loadStar() async { guard has("star"), let r: DStarReply = try? await call("star.offer") else { return }; star = r.offer?.valid }
    /// open (the banner also opens the page) or dismiss: final, the banner goes at once
    func starDecide(_ action: String) {
        guard let s = star else { return }; star = nil
        Task { let _: DEmpty? = try? await call("star.nudge", ["token": s.token, "action": action]) }
    }
    func loadTelemetryNotice() async { guard has("telemetryNotice"), let r: DTelemetryNoticeReply = try? await call("telemetry.notice") else { return }; telemetryNotice = r.notice?.valid }
    @ObservationIgnored private var noticeShown = Set<String>()   // tokens whose "shown" went this app session
    /// The strip is on screen: "shown" once per token per app session (it lets the hub start sending).
    func telemetryShown(_ token: String) {
        guard !token.isEmpty, noticeShown.insert(token).inserted else { return }
        Task { do { let _: DEmpty = try await call("telemetry.notice.act", DTelemetryNotice.act(token, "shown")) } catch { noticeShown.remove(token) } }
    }
    /// close (✕) or off (turns telemetry off on the hub): the strip goes at once
    func telemetryAct(_ action: String) {
        guard let n = telemetryNotice else { return }; telemetryNotice = nil
        Task { let _: DEmpty? = try? await call("telemetry.notice.act", DTelemetryNotice.act(n.token, action)) }
    }
    private func heardMigration(_ v: Any?) {
        migration.heard(v)
        if migration.card == nil { migrationOpen = false }
        #if DEBUG
        // a simulator has no taps: BACKPLANE_MIGRATION_OPEN=1 opens the card as it comes, BACKPLANE_MIGRATION_PRESS=<label> presses that button once it is shown
        let env = ProcessInfo.processInfo.environment
        if env["BACKPLANE_MIGRATION_OPEN"] == "1", migration.card != nil { migrationOpen = true }
        if let l = env["BACKPLANE_MIGRATION_PRESS"], let b = migration.card?.buttons.first(where: { $0.label == l }), !migrationBusy {
            Task { try? await Task.sleep(for: .seconds(4)); self.migrationAct(b) }
        }
        NSLog("BPMIG %@ %@", migration.card?.state ?? "none", String(migration.card?.pct ?? -1))
        #endif
    }
    /// one of the card's buttons, as setup's: onboard.act {action, value}. The hub's ok answers the card; a run it starts shows itself with its next frame
    func migrationAct(_ b: DMigButton) {
        guard !migrationBusy else { return }
        migrationBusy = true; migrationError = ""
        Task {
            defer { migrationBusy = false }
            do {
                let _: DEmpty = try await call("onboard.act", ["action": b.action, "value": b.value])
                migration.answered()
                if migration.card == nil { migrationOpen = false }
            } catch { migrationError = (error as? DError)?.message ?? error.localizedDescription }
        }
    }
    func loadLocks() async { guard has("work"), let r: DLocks = try? await call("locks.list") else { return }; locks = r.locks }
    /// Move the designated home (Bub and shared state) onto this hub (`home.move {to:"back"}`).
    /// The last press on the presence found it changed (`presence.act` answered `stale`): the fresh state is drawn with a quiet line saying so.
    private(set) var presenceStale = false
    /// A press on the bot's presence (`presence.act {id, revision}`): done only on the state it was pressed on; a stale press brings the fresh state.
    func presenceAct(_ id: String) async {
        guard let p = presence, let r: DPresenceActReply = try? await call("presence.act", ["id": id, "revision": p.revision]) else { return }
        presenceStale = r.stale ?? false
        if let fresh = r.presence { presence = fresh }
    }
    /// A press on the second-machine prompt (`prompt.second_machine.act {mid, action}`): the answer carries the next prompt, or none.
    private func heardMemoryConflicts(_ frame: [String: Any]) {
        guard let uid = frame["memoryConflictUid"] as? String, !uid.isEmpty,
              let cards = WireJSON.decode(frame["memoryConflicts"], as: [DMemoryConflict].self) else {
            memoryConflicts = nil
            return
        }
        memoryConflicts = DMemoryConflicts(uid: uid, conflicts: cards)
    }

    func keepMemoryVersion(key: String, rn: String) async throws {
        guard let uid = memoryConflicts?.uid else { return }
        let generation = gen
        let reply: DMemoryConflicts = try await call("bot.memory.resolve", ["uid": uid, "key": key, "keep": rn])
        guard generation == gen, reply.uid == uid else { return }
        memoryConflicts = reply
    }

    func secondPromptAct(_ action: String) async throws {
        guard let p = secondPrompt else { return }
        let r: DSecondPromptReply = try await call("prompt.second_machine.act", ["mid": p.targetMid, "action": action])
        secondPrompt = r.prompt
    }
    func moveHomeHere() async { if presence != nil { await presenceAct("move_here") } else { _ = try? await call("home.move", ["to": "back"], as: DEmpty.self) } }
    private func loadWork(_ id: String) async { guard has("work"), let r: DWorkReply = try? await call("thread.work", ["thread": id]) else { return }; work[id] = r.subs }
    // a row's button; what it changes comes back as a push
    func workAct(_ id: String, _ row: DWorkRow) { Task { _ = try? await call("work.act", ["thread": id, "act": row.act ?? "", "value": row.value ?? ""], as: DEmpty.self) } }
    /// The machine switcher (docs/PHONE-DATA.md, Your machines): the chips the hub sends with the lists (none with no linked machine), and the one in force.
    private(set) var chips: [DChip] = []
    private(set) var machine = ""
    func pickMachine(_ v: String) { guard v != machine else { return }; machine = v; forgetShell(); needsSoundTracker.reset(); Task { await refresh() } }
    private func machineQ(_ q: [String: Any]) -> [String: Any] { var q = q; if !machine.isEmpty { q["machine"] = machine }; return q }
    /// The lists kept are one machine's now, or no longer: the next `shell.sync` must not say this phone holds every machine's.
    private func forgetShell() { shellHashes = [:]; shellSeq = 0 }
    private func takeChips(_ c: [DChip]?) {
        guard let c else { return }
        if c != chips { chips = c; scheduleSave() }
        if let on = c.first(where: \.on), on.value != machine { machine = on.value; forgetShell() }
    }
    private func loadProjects(_ g: Int) async throws {
        let r: DProjectsPage = try await call("projects.list", machineQ(["limit": 100])); guard g == gen else { return }; takeChips(r.machines)
        flushLists()   // the deltas that came before the page are older than it
        projects = r.projects.sorted { $0.updatedAt > $1.updatedAt }; listsLoaded = true; scheduleSave()
    }
    private func loadThreads(_ g: Int) async throws {
        // a hub with `settled` sends the live threads alone, so settled ones never push them off the page; the settled ones come per project when its row opens
        let split = has("settled")
        var q: [String: Any] = ["limit": 200]; if split { q["settled"] = false }
        let r: DThreadsPage = try await call("threads.list", machineQ(q)); guard g == gen else { return }; takeChips(r.machines)
        flushLists()
        threads = r.threads.sorted { $0.updatedAt > $1.updatedAt } + (split ? ThreadGroups.retained(threads, live: r.threads) : [])
        listsLoaded = true; scheduleSave()
        if split { for p in settledOpen { await loadSettled(p, g: g) } }
        await parentsOf(g)
    }
    /// The parents of subagents and subthreads the list left out (a settled one): read concurrently in one round-trip, so a child sits under its parent, as on the desktop. A few at most.
    private func parentsOf(_ g: Int) async {
        let have = Set(threads.map(\.id))
        var seen = Set<String>()
        var missing: [String] = []
        for pid in threads.map(\.parent) where !pid.isEmpty && !have.contains(pid) && seen.insert(pid).inserted {
            missing.append(pid)
            if missing.count >= 20 { break }
        }
        guard !missing.isEmpty else { return }
        let fetched: [DThread] = await withTaskGroup(of: DThread?.self) { group in
            for pid in missing {
                group.addTask { @MainActor [weak self] in
                    guard let self, let r: DEntriesPage = try? await self.call("thread.entries", ["thread": pid, "limit": 1]), g == self.gen else { return nil }
                    return r.thread
                }
            }
            var out: [DThread] = []
            for await t in group { if let t { out.append(t) } }
            return out
        }
        guard g == gen else { return }
        for t in fetched where !threads.contains(where: { $0.id == t.id }) { threads.append(t) }
        scheduleSave()
    }
    func setSettled(open on: Bool, _ project: String) {
        if on { settledOpen.insert(project) } else { settledOpen.remove(project) }
        UserDefaults.standard.set(Array(settledOpen), forKey: "data.settled.open")
        if on, has("settled"), conn == .online { let g = gen; Task { await loadSettled(project, g: g) } }
    }
    // the first page of a project's settled threads, or the next one
    func loadSettled(_ project: String, more: Bool = false, g: Int? = nil) async {
        let g = g ?? gen
        guard has("settled"), !settledBusy.contains(project) else { return }
        if more && settledMore[project] == nil { return }
        settledBusy.insert(project); defer { settledBusy.remove(project) }
        var q: [String: Any] = ["project": project, "settled": true, "limit": 50]; if more, let c = settledMore[project] { q["before"] = c }
        guard let r: DThreadsPage = try? await call("threads.list", machineQ(q)), g == gen else { return }
        flushLists()
        for t in r.threads { if let i = threads.firstIndex(where: { $0.id == t.id }) { threads[i] = t } else { threads.append(t) } }
        settledMore[project] = r.next; scheduleSave()
    }

    // opening a thread: what the cache has shows now; the hub's newest page replaces it
    func openThread(_ id: String) {
        let switched = open != nil && open != id
        if switched {
            live.clear()
            let oldSub = threadSub; threadSub = 0
            if oldSub != 0, conn == .online { Task { _ = try? await call("unsubscribe", ["sub": oldSub], as: DEmpty.self) } }
        }
        open = id
        activeThreadId = id
        ensureThreadLoadedFromDisk(id)
        scheduleSave()
        sendDeskLook(force: false)
        guard conn == .online else { return }
        let g = gen
        if has("push") { Task { _ = try? await self.call("push.seen", ["thread": id], as: DEmpty.self); await self.syncPush() } }
        if has("open") {
            if openingThread?.id == id && openingThread?.gen == g { return }
            Task { await self.openThreadBundled(id, g) }
        } else {
            // the subscribe and the newest page go out back to back on the one socket (it keeps their order): no round trip between them
            Task {
                async let sub: Void? = try? await self.subscribeThread(id, g)
                await refreshThread(id)
                _ = await sub
            }
        }
    }
    /// Lazily loads a single thread's per-thread disk snapshot into memory if not yet loaded (zero 20-thread cold launch stall).
    func ensureThreadLoadedFromDisk(_ id: String) {
        guard entries[id] == nil, let hub = link.flatMap({ Pairing.key($0) }),
              let snap = snapshotStore.loadThread(hubKey: hub, threadId: id) else { return }
        entries[id] = snap.entries
        if snap.exact == true {
            older[id] = snap.older
            recordPageBoundary(id, firstEntryId: snap.entries.first?.id, cursorBefore: snap.older)
        } else { olderUnknown.insert(id) }
        if !snap.hashes.isEmpty { threadHashes[id] = snap.hashes }
        if !snap.ids.isEmpty { threadIds[id] = snap.ids }
        if snap.epoch == hubEpoch, snap.seq > 0 { threadSeqs[id] = snap.seq }
        if !snap.entries.isEmpty { loadedThreads.insert(id) }
    }
    private func openThreadBundled(_ id: String, _ g: Int, retried: Bool = false) async {
        #if DEBUG || BP_MEASURE
        let openStartNs = DispatchTime.now().uptimeNanoseconds
        #endif
        openingThread = (id, g)
        defer { if openingThread?.id == id && openingThread?.gen == g { openingThread = nil } }
        var have: [String: String] = threadHashes[id] ?? [:]
        for e in entries[id] ?? [] where !e.h.isEmpty { have[e.id] = e.h }
        // not held (or of no use): the reply then has the page's ids and its cursor
        if olderUnknown.contains(id) || threadIds[id]?.isEmpty != false { have["@ids"] = nil }
        var params: [String: Any] = ["thread": id, "limit": 40, "have": have]
        if has("seqDelta"), !hubEpoch.isEmpty, let seq = threadSeqs[id], seq > 0, have["@thread"] != nil, have["@ids"] != nil {
            params["sinceSeq"] = seq
            params["epoch"] = hubEpoch
        }
        let ask = has("paras") ? live.ask(id) : 0
        if ask != 0 { params["paras"] = 1 }
        let r: DThreadOpenReply
        do {
            r = try await call("thread.open", params)
        } catch {
            live.failed(ask)
            if g == gen, let de = error as? DError, de.message.lowercased().contains("unknown thread") {
                markThreadDeleted(id)
            } else if g == gen, open == id, conn == .online {
                if !retried {
                    try? await Task.sleep(for: .milliseconds(1500))
                    if g == gen, open == id, conn == .online {
                        await openThreadBundled(id, g, retried: true)
                    }
                } else if Self.socketGone(error) {
                    lost(g, error.localizedDescription)
                }
            }
            return
        }
        if g != gen || open != id || deletedThreadsThisSync.contains(id) {
            live.failed(ask)
            if r.sub != 0 { _ = try? await call("unsubscribe", ["sub": r.sub], as: DEmpty.self) }
            return
        }
        if r.sub != 0 {
            let prev = threadSub
            threadSub = r.sub
            if prev != 0 && prev != r.sub {
                Task { _ = try? await call("unsubscribe", ["sub": prev], as: DEmpty.self) }
            }
        }
        // with the entries below: nothing is awaited between the two, so one frame shows both
        live.answer(ask, sub: r.sub, rows: r.paras.map { LivePara(id: $0.id, pieces: [$0.text]) })
        let prevSeq = threadSeqs[id] ?? 0
        let cur = SnapshotReconcile.advanceCursor(currentEpoch: hubEpoch, currentSeq: prevSeq, incomingEpoch: r.epoch, incomingSeq: r.seq)
        if cur.epochChanged { hubEpoch = cur.epoch; shellSeq = 0; threadSeqs = [:] }
        if cur.seq > 0 { threadSeqs[id] = cur.seq }
        if !r.unchanged {
            let same = r.hasNext && !olderUnknown.contains(id) && SnapshotReconcile.sameEmptyPage(replyIds: r.ids, page: r.next, last: emptyPages[id])
            if r.hasNext { emptyPages[id] = r.ids?.isEmpty == true ? r.next : nil }
            let merged = SnapshotReconcile.mergeThreadOpen(
                existing: entries[id] ?? [],
                existingOlder: older[id],
                existingIds: threadIds[id],
                replyEntries: r.entries,
                replyIds: r.ids,
                hasNext: r.hasNext,
                replyNext: r.next,
                unchanged: same,
                olderUnknown: olderUnknown.contains(id)
            )
            if r.hasNext { olderUnknown.remove(id) }
            threadIds[id] = merged.ids
            if entries[id] != merged.entries { entries[id] = merged.entries }
            dropPosted(id)
            older[id] = merged.older
            // the page's first entry, not the reply's: that has only what changed
            if r.hasNext { recordPageBoundary(id, firstEntryId: r.ids?.first ?? r.entries.first?.id, cursorBefore: r.next) }
            loadedThreads.insert(id)
            if let t = r.thread { upsert(t) }
            if let w = r.work { work[id] = w.subs }
            if let q = r.queue { queues[id] = q.rows.isEmpty ? nil : q.rows }
            if let h = r.h { threadHashes[id] = h }
            dirtyThreads.insert(id)
            scheduleSave()
        } else {
            loadedThreads.insert(id)
            // "unchanged" answers for the entries on disk; the queue and the background work are not kept there, so after a start they are asked for
            if work[id] == nil { Task { await loadQueue(id); await loadWork(id) } }
            if cur.seq > prevSeq {
                dirtyThreads.insert(id)
                scheduleSave()
            }
        }
        asksClosedAway(id)
        #if DEBUG || BP_MEASURE
        let ms = Double(DispatchTime.now().uptimeNanoseconds - openStartNs) / 1e6
        NSLog("BPWake thread_open unchanged=%@ entries=%d ms=%.1f", String(r.unchanged), r.entries.count, ms)
        #endif
    }

    // MARK: cache-first: what the list shows is read ahead, so opening it paints from memory
    @ObservationIgnored private var prefetched: [String: Date] = [:]
    @ObservationIgnored private var prefetchBusy = 0
    @ObservationIgnored private var touched: [String: UInt64] = [:]
    /// Every page start among the entries held (those no longer held go at each save).
    @ObservationIgnored private var pageBoundaries: [String: [SnapshotReconcile.PageBoundary]] = [:]
    /// Threads read from a file that does not say what comes before its first entry (ThreadSnapshot.exact), until the hub has.
    @ObservationIgnored private var olderUnknown: Set<String> = []
    /// The cursor of a thread's newest page, while that page shows no entry (SnapshotReconcile.sameEmptyPage).
    @ObservationIgnored private var emptyPages: [String: String] = [:]
    private func recordPageBoundary(_ tid: String, firstEntryId: String?, cursorBefore: String?) {
        guard let firstId = firstEntryId, !firstId.isEmpty else { return }
        var list = pageBoundaries[tid] ?? []
        list.removeAll { $0.firstEntryId == firstId }
        list.append(SnapshotReconcile.PageBoundary(firstEntryId: firstId, cursorBefore: cursorBefore))
        pageBoundaries[tid] = list
    }
    // a finger went down on a thread: read it now (and remember when, for the open timing)
    func touch(_ id: String) {
        if touched[id].map({ DispatchTime.now().uptimeNanoseconds - $0 > 1_000_000_000 }) ?? true { touched[id] = DispatchTime.now().uptimeNanoseconds }
        prefetch(id)
    }
    // (the thread screen is made at the tap: DataThreadView.init calls touch, onAppear + one run loop later is "shown")
    func prefetch(_ id: String) {
        guard conn == .online, id != open, prefetchBusy < 4, prefetched[id].map({ Date().timeIntervalSince($0) > 60 }) ?? true else { return }
        prefetched[id] = Date(); prefetchBusy += 1
        let g = gen
        Task {
            defer { prefetchBusy -= 1 }
            guard let r: DEntriesPage = try? await call("thread.entries", ["thread": id, "limit": 40]), g == gen, id != open, !deletedThreadsThisSync.contains(id) else { return }
            entries[id] = r.entries + SnapshotReconcile.unsent(entries[id] ?? [], in: r.entries)
            older[id] = r.next
            olderUnknown.remove(id)
            recordPageBoundary(id, firstEntryId: r.entries.first?.id, cursorBefore: r.next)
            loadedThreads.insert(id)
            dirtyThreads.insert(id)
            scheduleSave()
        }
    }
    // the thread's screen is up: how long since the touch (or the open call), and whether it had a saved copy to show
    func shown(_ id: String, hadCopy: Bool) {
        #if DEBUG || BP_MEASURE || targetEnvironment(simulator)
        let t0 = touched.removeValue(forKey: id) ?? DispatchTime.now().uptimeNanoseconds
        #if targetEnvironment(simulator)
        if ProcessInfo.processInfo.environment["BP_STACK_CHECK"] == "1", hadCopy,
           let saved = entries[id], saved.contains(where: { $0.tool != nil }),
           saved.contains(where: { !$0.attachments.isEmpty }),
           saved.contains(where: { $0.text.contains("```swift") && !$0.links.isEmpty }) {
            NSLog("BP stack rich thread")
        }
        #endif
        NSLog("Backplane open cached=%@ ms=%.1f", String(hadCopy), Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e6)
        #endif
    }
    func openSub(_ r: DSubRoute) {
        closeSub(); subOpen = r; subGone = false
        let g = gen; Task { await readSub(r, g) }
    }
    private func readSub(_ r: DSubRoute, _ g: Int) async {
        guard let s: DSubReply = try? await call("subscribe", ["topic": "sub", "thread": r.thread, "key": r.key, "parts": 1]) else { return }
        guard g == gen, subOpen == r else { _ = try? await call("unsubscribe", ["sub": s.sub], as: DEmpty.self); return }
        subSub = s.sub
        guard let v: DSubViewReply = try? await call("thread.sub", ["thread": r.thread, "key": r.key]), subOpen == r else { return }
        subView = v.view; subGone = v.view == nil
        subEntriesById = Dictionary(uniqueKeysWithValues: (v.view?.entries ?? []).map { ($0.id, $0) })
        subEntryIds = (v.view?.entries ?? []).map(\.id)
    }
    func closeSub() {
        subOpen = nil; subView = nil; subGone = false; subEntriesById = [:]; subEntryIds = []
        let s = subSub; subSub = 0
        if s != 0, conn == .online { Task { _ = try? await call("unsubscribe", ["sub": s], as: DEmpty.self) } }
    }
    func closeThread(_ id: String) {
        guard ConnectLifecycle.shouldCloseActiveThread(closingId: id, currentOpenId: open) else { return }
        olderRequests[id] = nil
        olderFailed.remove(id)
        open = nil
        live.leave(id)
        if activeThreadId == id { activeThreadId = nil; scheduleSave() }
        sendDeskLook(force: false)
        let sub = threadSub; threadSub = 0
        if sub != 0, conn == .online { Task { _ = try? await call("unsubscribe", ["sub": sub], as: DEmpty.self) } }
    }
    private func subscribeThread(_ id: String, _ g: Int) async throws {
        let s: DSubReply = try await call("subscribe", ["topic": "thread", "thread": id]); guard g == gen else { return }
        let prev = threadSub
        threadSub = s.sub
        if prev != 0 && prev != s.sub {
            Task { _ = try? await call("unsubscribe", ["sub": prev], as: DEmpty.self) }
        }
    }
    private func refreshThread(_ id: String) async {
        flushText()
        let g = gen
        guard let r: DEntriesPage = try? await call("thread.entries", ["thread": id, "limit": 40]), g == gen, !deletedThreadsThisSync.contains(id) else { return }
        // keep what is still being sent
        entries[id] = r.entries + SnapshotReconcile.unsent(entries[id] ?? [], in: r.entries)
        asksClosedAway(id)
        older[id] = r.next
        olderUnknown.remove(id)
        recordPageBoundary(id, firstEntryId: r.entries.first?.id, cursorBefore: r.next)
        loadedThreads.insert(id)
        if let t = r.thread { upsert(t) }
        scheduleSave()
        await loadQueue(id)
        await loadWork(id)
    }
    // One request per thread. Switching threads or reconnecting drops the
    // token, which invalidates old replies, including parse work.
    private var olderRequests: [String: UUID] = [:]
    func loadingOlder(_ id: String) -> Bool { olderRequests[id] != nil }
    /// The page before what is held. After a failure only the person's own word (`retry`) asks for it again; so does the hub coming back.
    func loadOlder(_ id: String, retry: Bool = false, beforePrepend: (() -> Void)? = nil) {
        guard let cursor = older[id], olderRequests[id] == nil, retry || !olderFailed.contains(id) else { return }
        guard conn == .online else {
            if conn == .offline { olderFailed.insert(id) }
            return
        }
        if olderFailed.contains(id) { olderFailed.remove(id) }
        let token = UUID()
        olderRequests[id] = token
        Task {
            defer { if olderRequests[id] == token { olderRequests[id] = nil } }
            let raw = try? await callRaw("thread.entries", ["thread": id, "limit": 40, "before": cursor], asSent: true)
            guard olderRequests[id] == token, older[id] == cursor else { return }
            guard let raw else { olderFailed.insert(id); return }
            let page = await Task.detached(priority: .userInitiated) { () -> DEntriesPage? in
                guard let page = try? JSONDecoder().decode(DEntriesPage.self, from: raw) else { return nil }
                for row in page.entries where row.kind == "assistant" && (64...32768).contains(row.text.utf8.count) {
                    _ = dMdBlocks(row.text)
                }
                return page
            }.value
            guard olderRequests[id] == token, older[id] == cursor else { return }
            guard let r = page else { olderFailed.insert(id); return }
            flushText()
            var have = Set((entries[id] ?? []).map(\.id))
            let fresh = r.entries.filter { have.insert($0.id).inserted }
            if !fresh.isEmpty { beforePrepend?() }
            var held = entries[id] ?? []
            #if DEBUG
            // KeyboardGapUITests: this message goes away in the layout that brings the page, which no timing from outside can hit
            if let gone = ProcessInfo.processInfo.environment["BACKPLANE_PAGE_DROPS"] { held.removeAll { $0.id == gone } }
            #endif
            entries[id] = fresh + held
            older[id] = r.next == cursor ? nil : r.next
            recordPageBoundary(id, firstEntryId: fresh.first?.id ?? r.entries.first?.id, cursorBefore: older[id])
            dirtyThreads.insert(id)
            scheduleSave()
        }
    }

    // MARK: pushes
    private func push(_ o: [String: Any]) {
        let pushSeq = (o["seq"] as? UInt64) ?? (o["seq"] as? Int).map { UInt64(max(0, $0)) } ?? (o["seq"] as? Double).map { UInt64(max(0, $0)) }
        let pushSub = (o["sub"] as? Int) ?? (o["sub"] as? Double).map(Int.init) ?? 0
        if let seq = pushSeq, seq > 0 {
            if pushSub != 0 && pushSub == listSub && seq > shellSeq {
                shellSeq = seq
            } else if pushSub != 0 && pushSub == threadSub, let tid = o["thread"] as? String, !tid.isEmpty, seq > (threadSeqs[tid] ?? 0) {
                threadSeqs[tid] = seq
            }
        }
        guard let k = o["k"] as? String else { return }
        if k == "btw", let th = o["thread"] as? String, let q = o["q"] as? String, btw[th]?.q == q { btw[th] = Btw(q: q, a: o["a"] as? String ?? ""); return }
        if k == "term" { terms.push(o); return }
        if k == "viewer.agent_activity" { agentLive.receive(o); return }
        if k == "clone" { if let j = WireJSON.decode(o["clone"], as: DCloneJob.self), !j.id.isEmpty { cloneJobs[j.id] = j }; return }
        if k == "clone.repos" { cloneReposGen += 1; return }
        if k == "clone.signin" { if let s = WireJSON.decode(o["signin"], as: DCloneSignin.self) { cloneSignin = s }; return }
        if k == "bots" { Task { await loadBots() }; return } // the bots or the home moved: read them again (an open uberbot chat follows it)
        if k == "secret" { let th = o["thread"] as? String ?? ""; Task { await refreshSecretAsks(th) }; return }
        // a null (`"subs":null` when a thread's work ends) or any non-JSON value decodes to nil instead of raising
        func decode<T: Decodable>(_ key: String, _ type: T.Type) -> T? { WireJSON.decode(o[key], as: type) }
        // a row that changed is held for one batch (flushLists): a burst (a 0.14 import writes thousands) is one sort and one redraw, not one per row,
        // so the socket's frames never queue up behind the list. Anything else first applies what is held, so the order stays the hub's
        if k == "thread", let t = decode("thread", DThread.self) { dueThreads.append(t); if pushSeq != nil { dueThreadsHadSeq = true }; dueLists(); return }
        if k == "project", let p = decode("project", DProject.self) { dueProjects.append(p); dueLists(); return }
        flushLists()
        switch k {
        case "thread.removed":
            flushText()
            if let id = o["id"] as? String { markThreadDeleted(id) }
        case "project.removed":
            if let id = o["id"] as? String { projects.removeAll { $0.id == id }; scheduleSave() }
        case "entry":
            flushText()
            if let tid = o["thread"] as? String, let e = decode("entry", DEntry.self) { put(e, in: tid); if e.kind == "user", queues[tid] != nil { Task { await self.loadQueue(tid) } } }
            live.push(o) // the message, and the rows it replaces gone: one change
        case "paras":
            live.push(o)
        // feature `delete`: the hub deleted a message of an open thread, or a room's post (the room's page reads its posts again)
        case "entry.removed":
            flushText()
            if let tid = o["thread"] as? String, let id = o["id"] as? String { dropEntry(tid, id) }
        case "room.post.removed":
            roomPostsMoved += 1
        case "work":
            if let tid = o["thread"] as? String { work[tid] = decode("subs", DWork.self) }
        case "sub":
            if let tid = o["thread"] as? String, let key = o["key"] as? String, subOpen == DSubRoute(thread: tid, key: key), let v = decode("view", DSubView.self) {
                subView = v; subGone = false
                subEntriesById = Dictionary(uniqueKeysWithValues: v.entries.map { ($0.id, $0) })
                subEntryIds = v.entries.map(\.id)
            }
        case "sub.d":
            if let tid = o["thread"] as? String, let key = o["key"] as? String, subOpen == DSubRoute(thread: tid, key: key) {
                if let es = decode("entries", [DEntry].self) { for e in es { subEntriesById[e.id] = e } }
                if let ids = o["ids"] as? [String] { subEntryIds = ids }
                if var base = decode("head", DSubView.self) ?? subView {
                    base.entries = subEntryIds.compactMap { subEntriesById[$0] }
                    subView = base; subGone = false
                }
            }
        case "queue":
            // the strip's rows changed with no line in the log (a message on its way to another machine): ask again
            if let tid = o["thread"] as? String { Task { await self.loadQueue(tid) } }
        case "locks":
            locks = decode("locks", [DLock].self) ?? []
        case "home":
            home = decode("home", DHome.self)
        case "fleet":
            fleet = decode("fleet", DFleet.self)
        case "memoryConflicts":
            heardMemoryConflicts(o)
        case "secondMachinePrompt":
            secondPrompt = decode("secondMachinePrompt", DSecondPrompt.self)
        case "presence":
            let was = presence?.revision
            presence = decode("presence", DPresence.self)
            if presence?.revision != was { presenceStale = false }
        case "text":
            if let tid = o["thread"] as? String, let eid = o["entry"] as? String, let add = o["append"] as? String, !add.isEmpty, entries[tid] != nil {
                queueText(tid, eid, add)
            }
        case "swarm":
            if let r = o["room"] as? String { swarmMoved[r, default: 0] += 1; swarmsMoved() }
        case "favorites":
            heardFavorites(o["favorites"])
        case "notifySound":
            if let s = o["notifySound"] as? Bool { notifySoundEnabled = s }
            if let v = o["notifySoundVolume"] as? Int { notifySoundVolume = max(0, min(100, v)) }
            else if let v = o["notifySoundVolume"] as? Double { notifySoundVolume = max(0, min(100, Int(v.rounded()))) }
        case "notify":
            notified(o); sectionsMoved()
        case "clear":
            let all = o["all"] as? Bool ?? false, source = hubKey
            // After Mark all as read, ask this same hub for any alerts that still count.
            Task {
                await self.cleared(o["keys"] as? [String] ?? [], badge: o["badge"] as? Int, hub: source)
                if all && self.hubKey == source { await self.syncPush() }
            }
            sectionsMoved()
        case "turn":
            flushText()
            if let tid = o["thread"] as? String, let s = o["state"] as? String, let i = threads.firstIndex(where: { $0.id == tid }) {
                threads[i].state = s
                if tid == open { Task { await self.loadQueue(tid) } }
            }
        default: break
        }
    }
    @ObservationIgnored private var dueText: [String: [String: String]] = [:]
    @ObservationIgnored private var dueTextTask: Task<Void, Never>?

    /// Coalesce streaming `text` deltas into a single array update (pure helper for unit tests).
    static func applyTextDeltas(_ entries: [DEntry], deltas: [String: String]) -> [DEntry] {
        guard !deltas.isEmpty, !entries.isEmpty else { return entries }
        var out = entries
        var changed = false
        for i in out.indices {
            if let add = deltas[out[i].id], !add.isEmpty {
                out[i].text += add
                out[i].live = true
                changed = true
            }
        }
        return changed ? out : entries
    }

    private func queueText(_ tid: String, _ eid: String, _ add: String) {
        dueText[tid, default: [:]][eid, default: ""] += add
        guard dueTextTask == nil else { return }
        dueTextTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(50))
            self?.flushText()
        }
    }

    func flushText() {
        dueTextTask?.cancel()
        dueTextTask = nil
        guard !dueText.isEmpty else { return }
        let batch = dueText
        dueText.removeAll(keepingCapacity: true)
        for (tid, deltas) in batch {
            guard let cur = entries[tid] else { continue }
            let next = Self.applyTextDeltas(cur, deltas: deltas)
            if next != cur { entries[tid] = next; dirtyThreads.insert(tid) }
        }
    }
    @ObservationIgnored private var dueThreads: [DThread] = []
    @ObservationIgnored private var dueThreadsHadSeq = false
    @ObservationIgnored private var dueProjects: [DProject] = []
    @ObservationIgnored private var dueTask: Task<Void, Never>?
    private func dueLists() {
        guard dueTask == nil else { return }
        dueTask = Task { [weak self] in try? await Task.sleep(for: .milliseconds(200)); self?.flushLists() }
    }
    /// the held rows, in the order they came: one sort and one change of each list
    func flushLists(refreshSections: Bool = true) {
        dueTask?.cancel(); dueTask = nil
        if !dueThreads.isEmpty {
            let due = dueThreads; dueThreads = []
            let hadSeq = dueThreadsHadSeq; dueThreadsHadSeq = false
            for t in due { deletedThreadsThisSync.remove(t.id) } // it is back: a linked machine's threads go and come with the link
            let merged = SnapshotReconcile.mergePushedThreads(existing: threads, pushed: due)
            if merged.changed { threads = merged.threads }
            if refreshSections && (merged.changed || hadSeq) && due.contains(where: \.history) { historyMoved() }
            if refreshSections && (merged.changed || hadSeq) { sectionsMoved() }
            if merged.changed { scheduleSave() }
        }
        if !dueProjects.isEmpty {
            let due = dueProjects; dueProjects = []
            var ps = projects; var at = Dictionary(ps.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { a, _ in a })
            for p in due { if let i = at[p.id] { ps[i] = p } else { at[p.id] = ps.count; ps.append(p) } }
            projects = ps.sorted { $0.updatedAt > $1.updatedAt }
            scheduleSave()
        }
    }
    private func upsert(_ t: DThread) {
        flushLists()
        deletedThreadsThisSync.remove(t.id)
        if let i = threads.firstIndex(where: { $0.id == t.id }) {
            threads[i] = t
        } else { threads.append(t) }
        threads.sort { $0.updatedAt > $1.updatedAt }
        scheduleSave()
    }
    private func put(_ e: DEntry, in tid: String) {
        guard let l = SnapshotReconcile.pushed(entries[tid] ?? [], e) else { return }
        entries[tid] = l; dropPosted(tid)
        dirtyThreads.insert(tid)
        scheduleSave()
    }

    // MARK: actions
    /// A message: message.send at once, whatever the thread is doing (the hub puts it into a running turn). With the socket down, or while older
    /// unsent ones wait, it goes to the outbox instead (a message with pictures is not kept there: it stays in the conversation with Retry).
    /// `voice`: dictated (what the hub tells the agent of it, voice/mark.rs). The message's client id.
    /// `reply`: the message this one answers (the composer's strip, feature `reply`); the strip is dropped once it is sent.
    /// `files`: uploaded already (attachFile); each goes as an `[attachment: <path>]` line under the words (DAttachedFile.join).
    /// `selections`: what was boxed in the viewer; each goes as lines under the words (DesignSelection.join), its picture among `images`.
    /// `refs`: what the composer knows of the text's reference words, so the message shows its pills before the hub's entry (which carries its own) is here.
    @discardableResult func send(_ tid: String, _ text: String, images: [Data] = [], voice: [String: Any]? = nil, reply: DReplyRef? = nil, files: [DAttachedFile] = [], selections: [DesignSelection] = [], refs: [DWordRef] = []) -> String {
        let words = DesignSelection.join(text.trimmingCharacters(in: .whitespacesAndNewlines), selections)
        let text = DAttachedFile.join(words, files)
        guard !text.isEmpty || !images.isEmpty else { return "" }
        markLocalAction("send"); SurfaceCenter.shared.voice.cut(usingKey, thread: tid)
        let cid = UUID().uuidString
        let rp = reply.flatMap { has("reply") && !text.isEmpty ? ReplyDraft.param($0) : nil }
        queueError[tid] = nil; replying[tid] = nil
        // (behind a message whose pictures still go up too: that may take minutes, and on disk it outlives the app)
        if images.isEmpty && (conn != .online || outbox.next(behind: [], going: going) != nil || lanes.busy.contains(tid)) {
            outbox.push(thread: tid, text: text, clientId: cid, replyTo: rp, voice: Self.voiceText(voice)); saveOutbox()
            setDraft(tid, "")
            if conn == .online { let g = gen; Task { await flushOutbox(g) } }
            return cid
        }
        let hub = hubKey, up = takeUploads(tid, images), older = outbox.items.filter { $0.thread == tid }.map(\.clientId)
        if !images.isEmpty { keepSent(hub, tid, cid, words, text, images, up, rp, Self.voiceText(voice), files, older) }
        else { going.insert(cid); outbox.push(thread: tid, text: text, clientId: cid, replyTo: rp, voice: Self.voiceText(voice)); saveOutbox() } // the app may end before the hub has answered
        var local = DEntry(id: "local:" + cid, kind: "user", text: words, at: Int(Date().timeIntervalSince1970 * 1000), clientId: cid)
        local.sending = true; local.localImages = images; local.attached = files; local.voice = voice.map(DVoiceMark.init); local.replyParam = rp; local.refs = refs
        if let r = reply, rp != nil { let c = ReplyDraft.chip(r); local.replyTo = DReplyTo(id: c.id, quote: c.quote) }
        entries[tid, default: []].append(local)
        setDraft(tid, "")
        if images.isEmpty { Task { await deliver(tid, text, cid, images, voice: voice, reply: rp, hub: hub) } }
        else {
            photoLane(tid, cid, up) { [unowned self] in
                await sendOlder(hub, older, wait: up != nil); await deliver(tid, text, cid, images, voice: voice, reply: rp, up: up, hub: hub)
            }
        }
        return cid
    }
    /// Reply on a message (feature `reply`): the composer's strip shows it until the send or its ×.
    func startReply(_ tid: String, _ r: DReplyRef) { replying[tid] = r; replyFocus = ReplyFocus(thread: tid, rev: replyFocus.rev + 1) }
    func dropReply(_ tid: String) { replying[tid] = nil }
    func hasActiveUploads(_ tid: String) -> Bool { !(uploadTasks[tid] ?? []).isEmpty }
    func hasPendingAttachments(_ tid: String) -> Bool {
        !(pendingImages[tid] ?? []).isEmpty || !(pendingFiles[tid] ?? []).isEmpty || !(pendingSelections[tid] ?? []).isEmpty || hasActiveUploads(tid)
    }
    var photoBatches: [String: PhotoBatch] = [:]
    func expirePhotos(_ tid: String) {
        guard let batch = photoBatches[tid], batch.busy else { return }
        photoBatches[tid]?.expire()
        for (ticket, task) in uploadTasks[tid] ?? [] where batch.jobs.contains(ticket) { task.cancel() }
        uploadTasks[tid]?.removeAll { batch.jobs.contains($0.0) }
    }
    func trackUpload(_ tid: String, token: UUID = UUID(), _ operation: @escaping @MainActor () async -> Void) {
        let task = Task { @MainActor [weak self] in
            defer {
                self?.uploadTasks[tid]?.removeAll { $0.0 == token }
                if self?.uploadTasks[tid]?.isEmpty == true { self?.uploadTasks.removeValue(forKey: tid) }
            }
            await operation()
        }
        uploadTasks[tid, default: []].append((token, task))
    }
    func awaitUploads(_ tid: String) async {
        while let tasks = uploadTasks[tid], !tasks.isEmpty {
            for (_, task) in tasks { await task.value }
        }
    }
    func takePendingAttachments(_ tid: String) -> ([Data], [DAttachedFile]) {
        let imgs = pendingImages[tid] ?? [], up = takeUploads(tid, imgs) // emptying the draft does not end them: the message is about to take them
        pendingImages[tid] = nil; uploads.giveBack(up ?? [])
        let files = pendingFiles.removeValue(forKey: tid) ?? []
        return (imgs, files)
    }
    /// These went with a command: what was attached since stays.
    func dropPending(_ tid: String, images: [Data], files: [DAttachedFile]) {
        var left = pendingImages[tid] ?? []
        for d in images { if let i = left.firstIndex(of: d) { left.remove(at: i) } }
        if !images.isEmpty { pendingImages[tid] = left.isEmpty ? nil : left }
        let kept = (pendingFiles[tid] ?? []).filter { !files.contains($0) }
        if !files.isEmpty { pendingFiles[tid] = kept.isEmpty ? nil : kept }
    }
    func restorePendingAttachments(_ tid: String, images: [Data], files: [DAttachedFile]) {
        if !images.isEmpty {
            pendingImages[tid] = Array(((pendingImages[tid] ?? []) + images).prefix(4))
        }
        if !files.isEmpty {
            var cur = pendingFiles[tid] ?? []
            for f in files where !cur.contains(where: { $0.path == f.path }) { cur.append(f) }
            pendingFiles[tid] = cur
        }
    }
    func retry(_ tid: String, _ entry: DEntry) {
        guard let cid = entry.clientId, var l = entries[tid], let i = l.firstIndex(where: { $0.id == entry.id }) else { return }
        l[i].failed = false; l[i].sending = true; entries[tid] = l
        let hub = hubKey
        if entry.localImages.isEmpty { Task { await deliver(tid, entry.text, cid, [], reply: entry.replyParam, hub: hub) } }
        else if let m = sentPhotos.one(cid) { notSent[cid] = nil; sentPhotos.notSent(cid, false); resume(m) }
        else {
            let text = DAttachedFile.join(entry.text, entry.attached), up = takeUploads(tid, entry.localImages)
            keepSent(hub, tid, cid, entry.text, text, entry.localImages, up, entry.replyParam, nil, entry.attached, [])
            photoLane(tid, cid, up) { [unowned self] in await deliver(tid, text, cid, entry.localImages, reply: entry.replyParam, up: up, hub: hub) }
        }
    }
    /// Pictures as `message.send` and `thread.create` take them: name, mime and the bytes in base64.
    static func attachmentsParam(_ images: [Data]) -> [[String: String]] {
        images.enumerated().map {
            let (ext, mime) = PictureUploads.kind($0.element)
            return ["name": PictureUploads.name($0.offset, ext), "mime": mime, "data": $0.element.base64EncodedString()]
        }
    }
    // MARK: pictures of a draft go up while it is written (feature `attachPictures`, PictureUploads.swift); an older hub gets them inside the message
    /// The piece on its way: a new socket ends it, on the old line it may hang there for long, and it is asked for anew.
    @ObservationIgnored private var pieceTask: Task<(Data, URLResponse), Error>?
    @ObservationIgnored private lazy var uploads = PictureUploads(line: .init(
        post: { [unowned self] u, at, piece, drop in
            guard let link, hubKey == u.hub, let url = Pairing.http(link, path: "/attach", query: [("thread", u.thread), ("key", u.key), ("name", u.name), ("mime", u.mime)].map { URLQueryItem(name: $0.0, value: $0.1) }
                + (drop ? [URLQueryItem(name: "drop", value: "1")] : [URLQueryItem(name: "of", value: String(u.bytes.count)), URLQueryItem(name: "at", value: String(at))])) else { throw DError(code: "OFFLINE", message: "Offline") }
            var req = URLRequest(url: url); req.httpMethod = "POST"; req.timeoutInterval = 60; req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            let t = Task { [req] in try await URLSession.shared.upload(for: req, from: piece) }
            if !drop { pieceTask = t }
            let (d, r) = try await withTaskCancellationHandler { try await t.value } onCancel: { t.cancel() }
            return .init(status: (r as? HTTPURLResponse)?.statusCode ?? 0, have: ((try? JSONSerialization.jsonObject(with: d)) as? [String: Any])?["have"] as? Int)
        },
        pause: { [unowned self] seconds in
            let g = gen, end = Date().addingTimeInterval(seconds)
            while Date() < end, !(g != gen && conn == .online) { try? await Task.sleep(for: .milliseconds(250)); if Task.isCancelled { return } }
        },
        now: { ProcessInfo.processInfo.systemUptime }), hub: { [unowned self] in hubKey })
    private var hubKey: String { link.flatMap { Pairing.key($0) } ?? "" }
    /// The composer's pictures changed (or its thread came up): new ones start, those taken out end.
    func picturesOfDraft(_ tid: String) { if has("attachPictures") { uploads.draft(tid, pendingImages[tid] ?? []) } }
    private func takeUploads(_ tid: String, _ images: [Data]) -> [PictureUpload]? { images.isEmpty || !has("attachPictures") ? nil : uploads.take(tid, images) }
    @ObservationIgnored private lazy var lanes: SendLanes = SendLanes { [unowned self] in
        let g = gen; Task { if conn == .online { await flushOutbox(g) }; awake.want(!lanes.busy.isEmpty) } // a text behind the photo goes too
    }
    @ObservationIgnored private let awake = AwakeTime { gone in
        let id = UIApplication.shared.beginBackgroundTask(withName: "photo.send", expirationHandler: gone)
        return { if id != .invalid { UIApplication.shared.endBackgroundTask(id) } }
    }
    // MARK: messages with pictures on disk until they are posted (SentPhotos.swift)
    @ObservationIgnored private let sentPhotos = SentPhotos(dir: FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("sent-photos"))
    /// The client ids whose lane is there in this run of the app, with their uploads.
    @ObservationIgnored private var inLane: [String: [PictureUpload]] = [:]
    /// "Not sent" and on disk: client id to thread. The person sends or removes them; if the hub turns out to have one, its folder goes.
    @ObservationIgnored private var notSent: [String: String] = [:]
    private func dropPosted(_ tid: String) {
        for (c, t) in notSent where t == tid && entries[tid]?.contains(where: { $0.id == c }) == true { notSent[c] = nil; sentPhotos.drop(c) }
    }
    /// Remove on a "Not sent" row.
    func removeNotSent(_ tid: String, _ e: DEntry) {
        if let cid = e.clientId { notSent[cid] = nil; sentPhotos.drop(cid) }
        entries[tid]?.removeAll { $0.id == e.id }
    }
    /// Undo of a message this phone has not handed over yet: it does not go. (One the hub has is the hub's to take back.)
    func takeBack(_ tid: String, _ cid: String) {
        if outbox.remove(cid) != nil { saveOutbox() }
        let up = inLane.removeValue(forKey: cid); guard up != nil || going.contains(cid) else { return }
        if let up { uploads.stop(up); sentPhotos.drop(cid) }
        entries[tid]?.removeAll { $0.clientId == cid && $0.sending }
    }
    private func photoLane(_ tid: String, _ cid: String, _ up: [PictureUpload]? = nil, _ send: @escaping @MainActor () async -> Void) {
        inLane[cid] = up ?? []
        lanes.add(tid, take: {}) { [unowned self] _ in if inLane[cid] != nil { await send() }; inLane[cid] = nil }
        awake.want(true)
    }
    private func keepSent(_ hub: String, _ tid: String, _ cid: String, _ words: String, _ text: String, _ images: [Data], _ up: [PictureUpload]?, _ reply: [String: String]?, _ voice: String?, _ files: [DAttachedFile], _ older: [String]) {
        let pics = images.enumerated().map { i, d in
            let k = PictureUploads.kind(d), u = up?[i]
            return SentPhotos.Picture(key: u?.key, name: u?.name ?? PictureUploads.name(i, k.ext), mime: u?.mime ?? k.mime, data: d)
        }
        sentPhotos.keep(.init(hub: hub, thread: tid, clientId: cid, words: words, text: text, at: Int(Date().timeIntervalSince1970 * 1000), pictures: pics, replyTo: reply, voice: voice, files: files.map { .init(name: $0.name, path: $0.path) }, older: older))
    }
    /// After a start, or back on a hub: what was sent and not posted stands in its thread again and goes on. The hub posts each once (same client id).
    private func resumeSent() {
        guard link != nil else { return }
        for m in sentPhotos.of(hubKey) {
            ensureThreadLoadedFromDisk(m.thread)
            let held = entries[m.thread] ?? []
            if held.contains(where: { $0.id == m.clientId }) { sentPhotos.drop(m.clientId); continue } // the hub has it
            if !held.contains(where: { $0.clientId == m.clientId }) {
                var e = DEntry(id: "local:" + m.clientId, kind: "user", text: m.words, at: m.at, clientId: m.clientId)
                e.sending = !m.notSent; e.failed = m.notSent; e.localImages = m.pictures.map(\.data); e.attached = m.files.map { DAttachedFile(name: $0.name, path: $0.path) }
                e.voice = Self.voiceJson(m.voice).map(DVoiceMark.init); e.replyParam = m.replyTo
                if let r = m.replyTo { let c = ReplyDraft.chip(DReplyRef(id: r["id"] ?? "", text: r["text"] ?? "", role: "assistant")); e.replyTo = DReplyTo(id: c.id, quote: c.quote) }
                entries[m.thread, default: []].append(e)
            }
            if m.notSent { notSent[m.clientId] = m.thread } else if inLane[m.clientId] == nil { resume(m) }
        }
    }
    private func resume(_ m: SentPhotos.Message) {
        photoLane(m.thread, m.clientId) { [unowned self] in
            var waits = 0
            while !at(m.hub) { guard links.contains(where: { Pairing.key($0) == m.hub }) else { return }; try? await Task.sleep(for: .milliseconds(waits < 40 ? 250 : 1000)); waits += 1 }
            if inLane[m.clientId] == nil { return } // taken back meanwhile
            let pics = m.pictures.compactMap { p in p.key.map { (key: $0, name: p.name, mime: p.mime, bytes: p.data) } }
            let up = has("attachPictures") && pics.count == m.pictures.count ? uploads.restore(hub: m.hub, thread: m.thread, pics) : nil
            inLane[m.clientId] = up ?? []
            await sendOlder(m.hub, m.older, wait: up != nil)
            await deliver(m.thread, m.text, m.clientId, m.pictures.map(\.data), voice: Self.voiceJson(m.voice), reply: m.replyTo, up: up, hub: m.hub)
        }
    }
    private static func voiceText(_ v: [String: Any]?) -> String? { v.flatMap { JSONSerialization.isValidJSONObject($0) ? try? JSONSerialization.data(withJSONObject: $0) : nil }.map { String(decoding: $0, as: UTF8.self) } }
    private static func voiceJson(_ s: String?) -> [String: Any]? { s.flatMap { (try? JSONSerialization.jsonObject(with: Data($0.utf8))) as? [String: Any] } }
    private func at(_ hub: String) -> Bool { conn == .online && hubKey == hub }
    /// Texts written before a message with pictures, still in the outbox: they go first. `wait`: false when the pictures travel inside the message, which
    /// does not wait for a line either.
    private func sendOlder(_ hub: String, _ ids: [String], wait: Bool) async {
        for id in ids {
            var again = SendAgain()
            while true {
                guard at(hub) else { if !wait || !links.contains(where: { Pairing.key($0) == hub }) { return }; try? await Task.sleep(for: .seconds(1)); continue }
                guard let it = outbox.items.first(where: { $0.clientId == id }) else { break }
                if inFlightTexts.contains(id) { try? await Task.sleep(for: .milliseconds(50)); continue } // on its way by itself
                if await sendKept(it, hub) { break }
                if at(hub) { guard let s = again.next() else { break }; try? await Task.sleep(for: .seconds(s)) }
            }
        }
    }
    /// `up`: the pictures by their keys; nil: inside the message. Only a message without picture bytes is sent again by itself.
    private func deliver(_ tid: String, _ text: String, _ cid: String, _ images: [Data], voice: [String: Any]? = nil, reply: [String: String]? = nil, up: [PictureUpload]? = nil, hub: String) async {
        var keys = up, gone = false, again = SendAgain()
        defer { if let up { uploads.release(up) } }
        while true {
            for u in keys ?? [] { await u.settled() }
            if keys?.contains(where: { $0.state == .gone }) == true { return } // its hub is forgotten
            if keys?.contains(where: { $0.state != .there }) == true { keys = nil }
            // never to another hub
            if keys == nil, hubKey != hub { return notDelivered(tid, text, cid, images, reply, DError(code: "OFFLINE", message: "Offline"), hub) }
            guard let error = await deliverOnce(tid, text, cid, images, voice: voice, reply: reply, keys: keys, hub: hub) else { return }
            guard let ks = keys else { return notDelivered(tid, text, cid, images, reply, error, hub) }
            if Self.socketGone(error) {
                if at(hub) { guard let s = again.next() else { return notDelivered(tid, text, cid, images, reply, error, hub) }; try? await Task.sleep(for: .seconds(s)) }
                while !at(hub), !ks.contains(where: { $0.state == .gone }) { try? await Task.sleep(for: .seconds(1)) }
            } else if !gone, (error as? DError)?.code == "attachment.gone" { gone = true; ks.forEach(uploads.again) } else { return notDelivered(tid, text, cid, images, reply, error, hub) }
        }
    }
    private func deliverOnce(_ tid: String, _ text: String, _ cid: String, _ images: [Data], voice: [String: Any]?, reply: [String: String]?, keys: [PictureUpload]?, hub: String) async -> Error? {
        do {
            var p: [String: Any] = ["thread": tid, "text": text, "clientId": cid]
            if let voice { p["voice"] = voice }
            if let reply { p["replyTo"] = reply }
            if let keys { p["attachments"] = Self.keysParam(keys) }
            else if !images.isEmpty { p["attachments"] = Self.attachmentsParam(images) }
            let r: DEntryReply = try await call("message.send", p)
            if !images.isEmpty { sentPhotos.drop(cid) } else { going.remove(cid); if hubKey == hub, outbox.remove(cid) != nil { saveOutbox() } }
            // the pictures sent stay on this phone under the hub's ids: no fetch for what we just sent
            for (i, a) in r.entry.attachments.enumerated() where i < images.count { Self.attachmentCache.setObject(images[i] as NSData, forKey: a.id as NSString) }
            put(r.entry, in: tid)
            await loadQueue(tid)
            return nil
        } catch { return error }
    }
    private func notDelivered(_ tid: String, _ text: String, _ cid: String, _ images: [Data], _ reply: [String: String]?, _ error: Error, _ hub: String) {
        if images.isEmpty {
            going.remove(cid)
            if var l = entries[tid], let i = SnapshotReconcile.waiting(l, cid) { l.remove(at: i); entries[tid] = l }
            // no answer (a hub on its way out refuses too, with whatever reason), or another hub is in use now: it stays in its own hub's outbox, here as a
            // row, and is sent again with the same clientId, so it posts once
            if Self.socketGone(error) || restarting != nil || hubKey != hub { return }
            // the hub said no: its words, and the text back into the draft (and what it answered back over it); taken back meanwhile, it is there already
            if outbox.remove(cid) != nil { saveOutbox(); refused(tid, text, error, reply: reply) }
            return
        }
        if var l = entries[tid], let i = SnapshotReconcile.waiting(l, cid) { l[i].sending = false; l[i].failed = true; entries[tid] = l }
        notSent[cid] = tid; sentPhotos.notSent(cid, true) // also when the hub said no: the row stands
    }
    /// The call never got the hub's answer (no socket, cut, or no reply): not a refusal, so the message is kept and sent again.
    nonisolated static func socketGone(_ e: Error) -> Bool { guard let d = e as? DError else { return true }; return d.code == "OFFLINE" || d.code == "TIMEOUT" }
    private func refused(_ tid: String, _ text: String, _ error: Error, reply: [String: String]? = nil) {
        queueError[tid] = (error as? DError)?.message ?? error.localizedDescription
        backToDraft(tid, text)
        if let r = reply, let id = r["id"], let t = r["text"], replying[tid] == nil { replying[tid] = DReplyRef(id: id, text: t, role: (entries[tid] ?? []).first { $0.id == id }?.kind ?? "assistant") }
    }
    /// A question with words typed for it is closed: they go, or to the message field, or stay with it (its card shows them).
    func askClosed(_ tid: String, _ box: String, _ answered: String?) {
        guard let words = drafts[box] else { return }
        let to = BoxDraft.closed(answered, field: drafts[tid] ?? "")
        if to == .stay { return }
        // one write takes them from the question and puts them in the field: they never come twice, and are never in neither
        if to == .field { voice.typed(tid, old: drafts[tid] ?? "", new: words) }
        var next = drafts; next[box] = nil; if to == .field { next[tid] = words }
        drafts = next; UserDefaults.standard.set(next, forKey: "data.drafts")
        if to == .field { draftBack = DraftBack(thread: tid, rev: draftBack.rev + 1) }
    }
    /// A thread's newest page is fresh from the hub (never the phone's own copy, never an older part): words typed for a question it no longer has go to the message field, or stay for a later page when that has words of its own.
    private func asksClosedAway(_ tid: String) {
        for box in BoxDraft.closedAway(hubKey, tid, shown: (entries[tid] ?? []).compactMap { $0.ask?.id }, drafts.keys) { askClosed(tid, box, nil) }
    }
    private func backToDraft(_ tid: String, _ text: String) {
        setDraft(tid, Outbox.draft(drafts[tid] ?? "", adding: text))
        draftBack = DraftBack(thread: tid, rev: draftBack.rev + 1)
    }

    // MARK: the strip over the composer (feature queue) and this phone's outbox
    /// What the strip shows: the hub's rows while connected (they are stale otherwise), then this phone's unsent ones.
    func queueRows(_ tid: String) -> [DQueueRow] { (conn == .online ? queues[tid] ?? [] : []) + outbox.rows(tid, going: inFlightTexts) }
    func loadQueue(_ tid: String) async {
        guard has("queue"), let r: DQueueReply = try? await call("thread.queue", ["thread": tid]) else { return }
        queues[tid] = r.rows.isEmpty ? nil : r.rows
    }
    /// A row's button. The outbox's own (u-edit, u-remove) stay on the phone; the hub's (q-*, o-*) go to queue.act, and q-edit / o-edit answer the text for the draft.
    func queueAct(_ tid: String, _ b: DQueueButton) async {
        queueError[tid] = nil
        switch b.action {
        case Outbox.edit: if let it = outbox.takeUnsent(b.value, thread: tid, going: inFlightTexts) { saveOutbox(); backToDraft(tid, it.text) }
        case Outbox.remove: if outbox.takeUnsent(b.value, thread: tid, going: inFlightTexts) != nil { saveOutbox() }
        default:
            do {
                let r: DQueueActReply = try await call("queue.act", ["thread": tid, "action": b.action, "value": b.value])
                // A far send's immediate reply can still be cached as a conversation entry.
                if b.action == "o-remove" || b.action == "o-edit" {
                    let msg = b.value.split(separator: "\u{1f}", maxSplits: 1).first.map(String.init) ?? b.value
                    dropEntry(tid, msg)
                }
                if (b.action == "q-edit" || b.action == "o-edit"), let t = r.text, !t.isEmpty { backToDraft(tid, t) }
            } catch { queueError[tid] = (error as? DError)?.message ?? error.localizedDescription }
            await loadQueue(tid)
        }
    }
    @ObservationIgnored private var flushing = false
    /// Connected again: each unsent message, oldest first, with its clientId; each leaves the outbox when the hub answers. A cut stops it (the next connect goes on).
    private func flushOutbox(_ g: Int) async {
        guard !flushing else { return }
        flushing = true; defer { flushing = false }
        while g == gen, conn == .online, let it = outbox.next(behind: lanes.busy, going: inFlightTexts) { if await !sendKept(it, hubKey) { return } }
    }
    /// One of the outbox to the hub. False: no answer, it stays.
    private func sendKept(_ it: Outbox.Item, _ hub: String) async -> Bool {
        guard replaying.insert(it.clientId).inserted else { return false }
        defer { replaying.remove(it.clientId) }
        if entries[it.thread]?.contains(where: { $0.id == it.clientId }) == true { outbox.sent(it.clientId); saveOutbox(); return true } // the hub has it
        do {
            let r: DEntryReply = try await call("message.send", it.request)
            guard hubKey == hub else { return false } // another hub's outbox is open now: sent again there, it posts once
            outbox.sent(it.clientId); saveOutbox()
            put(r.entry, in: it.thread)
            await loadQueue(it.thread)
        } catch {
            if Self.socketGone(error) || restarting != nil || hubKey != hub { return false } // (a hub on its way out: the next connect goes on)
            outbox.sent(it.clientId); saveOutbox()
            refused(it.thread, it.text, error, reply: it.replyTo)
        }
        return true
    }
    nonisolated static func outboxURL(_ hub: String) -> URL {
        let d = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        let safe = String(hub.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "." ? $0 : "_" })
        return d.appendingPathComponent("outbox-" + safe + ".json")
    }
    private func loadOutbox() {
        guard let hub = link.flatMap({ Pairing.key($0) }) else { outbox = Outbox(); return }
        outbox = Outbox.decoded(try? Data(contentsOf: Self.outboxURL(hub)))
    }
    private func saveOutbox() {
        guard let hub = link.flatMap({ Pairing.key($0) }) else { return }
        try? outbox.encoded().write(to: Self.outboxURL(hub), options: .atomic)
    }

    /// Choose a file: the picked document goes to the hub as it is (`POST /attach`, the hub's `files.max.mb` limit), into the thread's attachments
    /// folder; the answer is its path there. A refusal throws with the hub's words (over the limit: upload.cap).
    func attachFile(_ tid: String, url: URL) async throws -> DAttachedFile {
        let name = url.lastPathComponent.isEmpty ? "file" : url.lastPathComponent
        let key = String(UInt32.random(in: 0...UInt32.max), radix: 16)
        guard let link, let u = Pairing.http(link, path: "/attach", query: [URLQueryItem(name: "thread", value: tid), URLQueryItem(name: "key", value: key), URLQueryItem(name: "name", value: name)]) else { throw DError(code: "upload", message: Tr.k("upload.network")) }
        let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        var req = URLRequest(url: u); req.httpMethod = "POST"; req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        guard let (d, _) = try? await URLSession.shared.upload(for: req, fromFile: url) else { throw DError(code: "upload", message: Tr.k("upload.network")) }
        let j = (try? JSONSerialization.jsonObject(with: d)) as? [String: Any] ?? [:]
        if let p = j["attached"] as? String, !p.isEmpty { return DAttachedFile(name: name, path: p) }
        if (j["uiError"] as? String) == "upload.cap" { throw DError(code: "upload", message: Tr.upload_cap(mb: j["uiDetail"] as? String ?? "")) }
        throw DError(code: "upload", message: (j["text"] as? String).map { Tr.t($0) } ?? Tr.k("upload.failed"))
    }

    // MARK: pictures
    nonisolated(unsafe) static let attachmentCache = NSCache<NSString, NSData>()
    func blobBytes(_ path: String) async -> Data? {
        guard path.hasPrefix("/blob/"), let link, let u = Pairing.http(link, path: path, token: false) else { return nil }
        var req = URLRequest(url: u)
        if let tok = Pairing.token(link), !tok.isEmpty {
            req.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization")
        }
        guard let (d, r) = try? await URLSession.shared.data(for: req), (r as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return d
    }
    /// An image a reply names (feature replyImages): the hub's snapshot of it (`message.image`), so it reads the same over the relay as on the tailnet.
    /// Throws DPicturePending while the picture's file is not finished: not a failure, ask again (docs/message-images.md).
    func replyImage(entry: String, path: String) async throws -> Data? {
        let key = "mi:" + entry + "\n" + path
        if let d = Self.attachmentCache.object(forKey: key as NSString) { return d as Data }
        let r: DAttachmentData
        do { r = try await call("message.image", ReplyImages.request(entry: entry, path: path, blobs: has("blobs"))) }
        catch let e as DError where e.message == "image pending" { throw DPicturePending() }
        catch { return nil }
        let fetched: Data?
        if !r.blob.isEmpty { fetched = await blobBytes(r.blob) } else { fetched = nil }
        guard let d = fetched ?? (r.data.isEmpty ? nil : Data(base64Encoded: r.data)) else { return nil }
        Self.attachmentCache.setObject(d as NSData, forKey: key as NSString)
        return d
    }
    func attachmentData(_ id: String) async -> Data? {
        if let d = Self.attachmentCache.object(forKey: id as NSString) { return d as Data }
        var params: [String: Any] = ["id": id]
        if has("blobs") { params["metaOnly"] = true }
        guard let r: DAttachmentData = try? await call("attachment.get", params) else { return nil }
        let fetched: Data?
        if !r.blob.isEmpty { fetched = await blobBytes(r.blob) } else { fetched = nil }
        guard let d = fetched ?? (r.data.isEmpty ? nil : Data(base64Encoded: r.data)) else { return nil }
        Self.attachmentCache.setObject(d as NSData, forKey: id as NSString)
        return d
    }
    nonisolated static func imageExtension(_ data: Data) -> String {
        if AnimatedImage.isGIF(data) { return "gif" }
        if data.starts(with: [0x89, 0x50, 0x4e, 0x47]) { return "png" }
        if data.starts(with: "RIFF".utf8) && data.dropFirst(8).starts(with: "WEBP".utf8) { return "webp" }
        return "jpg"
    }
    nonisolated static func prepared(_ data: Data) -> Data? {
        guard data.count <= 32 * 1024 * 1024,
              let src = CGImageSourceCreateWithData(data as CFData, nil),
              let info = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let w = info[kCGImagePropertyPixelWidth] as? Int, let h = info[kCGImagePropertyPixelHeight] as? Int,
              w > 0, h > 0, w <= 48_000_000 / h else { return nil }
        if data.count <= AnimatedImage.maxUploadBytes && w * h <= 16_000_000 &&
           (data.starts(with: [0xff, 0xd8]) || imageExtension(data) != "jpg") { return data }
        guard let image = UIImage(data: data) else { return nil }
        let longest = max(image.size.width, image.size.height) * image.scale
        let factor = longest > 2048 ? 2048 / longest : 1
        let size = CGSize(width: image.size.width * image.scale * factor, height: image.size.height * image.scale * factor)
        let fmt = UIGraphicsImageRendererFormat(); fmt.scale = 1; fmt.opaque = true
        let out = UIGraphicsImageRenderer(size: size, format: fmt).image { _ in UIColor.white.setFill(); UIRectFill(CGRect(origin: .zero, size: size)); image.draw(in: CGRect(origin: .zero, size: size)) }
        return out.jpegData(compressionQuality: 0.8)
    }
    func answer(_ tid: String, ask: String, option: String) async {
        do {
            if let item = entries[tid]?.first(where: { $0.ask?.id == ask })?.ask,
               !item.authServer.isEmpty,
               let chosen = item.options.first(where: { $0.id == option }),
               !chosen.authAction.isEmpty {
                let r: McpReply = try await call("mcp.page.act", [
                    "action": chosen.authAction,
                    "value": item.authServer,
                    "ui": [:],
                    "fields": [:],
                    "callback_mode": "mobile",
                    "mobile_scheme": AppIdentity.scheme,
                ])
                if let authUrl = r.openUrl, !authUrl.isEmpty {
                    McpOAuthBrowser.shared.start(urlString: authUrl, scheme: AppIdentity.scheme) {}
                }
                return
            }
            let box = box(BoxDraft.ask(tid, ask))
            _ = try await call("ask.answer", ["thread": tid, "ask": ask, "answer": option], as: DEmpty.self)
            if drafts[box] != nil { putDraft(box, "") } // the words typed for it go with the hub's yes, not before
            // the card shows the answer at once; the hub's own push (same entry id, state answered) confirms it
            if var l = entries[tid], let i = l.firstIndex(where: { $0.ask?.id == ask }) {
                l[i].ask?.state = "answered"; l[i].ask?.answered = option; entries[tid] = l
            }
        } catch { failure = error.localizedDescription }
    }
    /// The hub removed a message (`entry.removed`, or this phone's own delete answered): it leaves the thread's entries and the cache.
    private func dropEntry(_ tid: String, _ id: String) {
        guard let l = entries[tid], let n = MessageDelete.without(l, id: id, idOf: { $0.id }) else { return }
        entries[tid] = n; dirtyThreads.insert(tid); scheduleSave()
    }
    /// Delete message, confirmed (feature `delete`): the hub deletes it everywhere and says why when it does not: its sentence is the note over the
    /// screen (`say`). `failure` is drawn only while offline, so a refusal put there was never seen.
    func deleteMessage(_ tid: String, _ id: String) async {
        do { _ = try await call("message.delete", MessageDelete.param(thread: tid, id: id), as: DEmpty.self); dropEntry(tid, id) } catch { say(MessageDelete.refusal(error.localizedDescription, post: false)) }
    }
    /// A send or deletion invalidated the open room's posts.
    private(set) var roomPostsMoved = 0
    func roomPostDelete(_ room: String, _ id: String) async {
        do { _ = try await call("room.post.delete", MessageDelete.postParam(room: room, id: id), as: DEmpty.self); roomPostsMoved += 1 } catch { say(MessageDelete.refusal(error.localizedDescription, post: true)) }
    }
    /// A user message's Restore to before this, confirmed: the hub restores the project and says so in the thread.
    func restore(_ tid: String, _ r: DRestore) async {
        do { _ = try await call("thread.restore", ["thread": tid, "turn": r.turn, "commit": r.commit], as: DEmpty.self) } catch { refused(error) }
    }
    func interrupt(_ tid: String) async { SurfaceCenter.shared.voice.cut(usingKey, thread: tid); _ = try? await call("turn.interrupt", ["thread": tid], as: DEmpty.self) }
    func addProject(path: String, title: String = "") async throws -> DProject {
        var p: [String: Any] = ["path": path]; if !title.isEmpty { p["title"] = title }
        let r: DProjectReply = try await call("project.add", p)
        flushLists()
        if let i = projects.firstIndex(where: { $0.id == r.project.id }) { projects[i] = r.project } else { projects.insert(r.project, at: 0) }
        // the home's Bench draws the hub's sections, not `projects`: ask for them again so the new project is listed at once
        await loadSections()
        return r.project
    }
    /// Boxes whose Start is on its way, also when their sheet was closed.
    private(set) var starting: Set<String> = []
    /// `images`: the pictures of the first message (New thread's Attach and Draw), sent with it as a reply's are (`attachments`).
    func createThread(project: String, text: String, choice: DNewThreadChoice = DNewThreadChoice(), images: [Data] = [], box: String = "") async throws -> DThread {
        let (id, samePics) = box.isEmpty ? (UUID().uuidString, true) : BoxDraft.start(box, pics: images.map(\.count), get: { drafts[$0] }, put: { putDraft($0, $1) }, fresh: { UUID().uuidString })
        var p: [String: Any] = ["project": project, "clientId": id]
        for (k, v) in choice.sent { p[k] = v }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty { p["text"] = t }
        if !images.isEmpty { p["attachments"] = Self.attachmentsParam(images) }
        if !box.isEmpty { starting.insert(box) }; defer { starting.remove(box) }
        let r: DThreadReply = try await call("thread.create", p)
        upsert(r.thread)
        if let first = r.text { // made at an earlier Start whose answer was lost: what was changed since is not in it, so it waits in the thread's composer
            let mine = BoxDraft.left(text, first: first)
            if let mine { backToDraft(r.thread.id, mine) }
            if mine != nil || !samePics, !images.isEmpty { pendingImages[r.thread.id, default: []] += images }
        }
        return r.thread
    }
    // MARK: New thread's Start, kept until the hub has answered it (StartWait): it goes at once, or when the phone is connected again
    @ObservationIgnored private var waitPics: [String: [Data]] = [:]
    /// How a Start ended, for its sheet: the thread, or the hub's refusal.
    struct StartEnd: Equatable { var box: String; var thread = ""; var refusal = "" }
    private(set) var startEnd: StartEnd?
    func waiting(_ box: String) -> StartWait? { StartWait.decoded(drafts[BoxDraft.waitKey(box)]) }
    func waitPictures(_ box: String) -> [Data] { waitPics[box] ?? [] }
    private func keepWait(_ box: String, _ w: StartWait?) { putDraft(BoxDraft.waitKey(box), w?.encoded ?? ""); if w == nil { waitPics[box] = nil } }
    private var pairingMark: String { SHA256.hash(data: Data((link.flatMap { Pairing.token($0) } ?? "").utf8)).prefix(8).map { String(format: "%02x", $0) }.joined() }
    private static func nowMs() -> Int { Int(Date().timeIntervalSince1970 * 1000) }
    /// The Start kept for this box goes by itself; false: there is none, or its sheet asks.
    func goesByItself(_ box: String) -> Bool {
        waiting(box)?.goes(Self.nowMs(), mark: pairingMark, pics: waitPictures(box).map(\.count), once: conn != .online || has("startOnce")) ?? false
    }
    /// The person takes a waiting Start back (Edit, or any change). One on its way is answered; it does not go again.
    func takeBack(_ box: String) { if drafts[BoxDraft.waitKey(box)] != nil { keepWait(box, nil) } }
    func startSeen(_ box: String) -> StartEnd? { guard let e = startEnd, e.box == box else { return nil }; startEnd = nil; return e }
    /// Start pressed: the box's text, with these.
    func start(_ box: String, project: String, choice: DNewThreadChoice, images: [Data]) {
        guard !starting.contains(box) else { return }
        _ = startSeen(box); waitPics[box] = images
        keepWait(box, StartWait(at: Self.nowMs(), mark: pairingMark, project: project, choice: choice.params.compactMapValues { $0 as? String }, pics: images.map(\.count)))
        Task { await runStart(box) }
    }
    /// Under the one id of this box, so it is one thread however often it goes. The client's own task: the sheet may be closed before the answer.
    private func runStart(_ box: String) async {
        while conn == .online, !starting.contains(box), !BoxDraft.of(hubKey, [box]).isEmpty {
            guard var w = waiting(box) else { return }
            let text = drafts[box] ?? "", images = waitPictures(box)
            w.left = true; keepWait(box, w)
            do {
                let t = try await createThread(project: w.project, text: text, choice: DNewThreadChoice(kept: w.choice), images: images, box: box)
                keepWait(box, nil); boxSent(box, text); startEnd = StartEnd(box: box, thread: t.id); return
            } catch {
                if Self.socketGone(error) || restarting != nil { // no answer: the next connect goes on; a line that stands is asked again
                    if (error as? DError)?.code == "TIMEOUT", goesByItself(box) { continue }
                    return
                }
                keepWait(box, nil); startEnd = StartEnd(box: box, refusal: error.localizedDescription); return
            }
        }
    }
    private func flushStarts() { for box in BoxDraft.waiting(hubKey, drafts.keys) where goesByItself(box) { Task { await runStart(box) } } }
    /// A clone.* answer that is a job (start, status, cancel, retry): kept as the pushes are, so a push and an answer land in one place.
    func cloneJob(_ m: String, _ p: [String: Any]) async throws -> DCloneJob {
        let j: DCloneJob = try await call(m, p)
        if !j.id.isEmpty, Clone.follow(cloneJobs[j.id], j, id: j.id) == j { cloneJobs[j.id] = j }
        return j
    }
    func cloneSignIn(restart: Bool = true) async throws { let s: DCloneSignin = try await call("clone.signin", restart ? ["restart": true] : [:]); cloneSignin = s }
    func dirs(_ path: String?) async throws -> DDirs { try await call("dirs.list", path.map { ["path": $0] } ?? [:]) }
    func setDraft(_ tid: String, _ text: String) {
        voice.typed(tid, old: drafts[tid] ?? "", new: text)
        putDraft(tid, text)
    }
    /// The draft key of a text field that belongs to no thread (a new thread's text): this computer's, so another one never shows it.
    func box(_ what: String) -> String { BoxDraft.key(hubKey, what) }
    /// Typed in New thread; `busy`: the sheet itself is starting one.
    func typedNew(_ box: String, _ old: String, _ new: String, busy: Bool) {
        if new != drafts[box] ?? "" { takeBack(box) } // (the sheet's own filling of the field changes nothing)
        if BoxDraft.emptied(old, new, starting: busy || starting.contains(box)), drafts[BoxDraft.idKey(box)] != nil { putDraft(BoxDraft.idKey(box), "") }
        putDraft(box, new)
    }
    /// A sent box is emptied, unless the person wrote on meanwhile; the next Start is a new one.
    func boxSent(_ box: String, _ text: String) { if drafts[BoxDraft.idKey(box)] != nil { putDraft(BoxDraft.idKey(box), "") }; if drafts[box] == text { putDraft(box, "") } }
    /// A draft the hub's dictation wrote (the mark was already placed by it).
    func putDraft(_ tid: String, _ text: String) {
        drafts[tid] = text.isEmpty ? nil : text
        UserDefaults.standard.set(drafts, forKey: "data.drafts")
    }

    // MARK: the composer's own commands (feature commands): the hub runs them, the draft stays until it said yes
    struct CommandResult: Decodable { let kind: String; var unsent: String?; var q: String?; var a: String?; var name: String?; var text: String?; var thread: String?; var path: String?; var error: String?; var note: String?; var repo: String? }
    private struct SecretAsks: Decodable { let asks: [SecretAsk] }
    /// The command this draft is, by the hub's own rule (session/composer.rs command_is): the word alone, or followed by a space or a new line.
    func commandOf(_ draft: String) -> Word? {
        let lead = String(draft.drop(while: { $0.isWhitespace }))
        return commands.first { w in
            guard lead.hasPrefix(w.word) else { return false }
            let r = lead.dropFirst(w.word.count)
            return r.isEmpty || r.first?.isWhitespace == true
        }
    }
    /// Runs it; throws the hub's plain words when it cannot. `kind` says what became of it.
    func runCommand(_ tid: String, _ text: String, images: [Data] = [], files: [DAttachedFile] = []) async throws -> CommandResult {
        // `exists`: this app offers Add existing on a folder /project found not empty (the answer's kind "exists")
        let p: [String: Any] = ["thread": tid, "text": DAttachedFile.join(text, files), "exists": true]
        let r: CommandResult = images.isEmpty ? try await call("composer.run", p) : try await runWithPictures(tid, p, images)
        if r.kind == "btw" { btw[tid] = Btw(q: r.q ?? "", a: (r.a?.isEmpty == false ? r.a! : "Thinking…")) }
        return r
    }
    /// Delete also closes the terminals open in the thread (feature `deleteTerms`); an older computer leaves them running.
    var deleteClosesTerms: Bool { has("deleteTerms") }
    /// Whether this command takes what is attached along: `/spawn`, on a hub that knows it.
    func takesFiles(_ draft: String) -> Bool { commandOf(draft)?.word == "/spawn" && has("spawnAttachments") }
    /// The draft's pictures by the keys they went up under, else inside the request. Refused, they are the draft's again.
    private func runWithPictures(_ tid: String, _ params: [String: Any], _ images: [Data]) async throws -> CommandResult {
        let up = conn == .online ? takeUploads(tid, images) : nil
        var p = params, again = false
        while true {
            for u in up ?? [] { await u.settled() }
            let keyed = up.flatMap { us in us.allSatisfy { $0.state == .there } ? us : nil }
            if let keyed { p["attachments"] = Self.keysParam(keyed) } else { p["attachments"] = Self.attachmentsParam(images) }
            do {
                let r: CommandResult = try await call("composer.run", p)
                if let up { uploads.release(up) }
                return r
            } catch {
                guard !again, let keyed, (error as? DError)?.code == "attachment.gone" else { uploads.giveBack(up ?? []); throw error }
                again = true; keyed.forEach(uploads.again)
            }
        }
    }
    private static func keysParam(_ keys: [PictureUpload]) -> [[String: Any]] { keys.map { ["key": $0.key, "name": $0.name, "mime": $0.mime, "bytes": $0.bytes.count] } }
    func closeBtw(_ tid: String) { btw[tid] = nil }
    func saveSecret(_ tid: String, name: String, value: String, purpose: String) async throws {
        let _: DEmpty = try await call("secret.set", ["name": name, "value": value, "purpose": purpose, "thread": tid])
        await refreshSecretAsks(tid)
    }
    func dismissSecret(_ tid: String, name: String) async { let _: DEmpty? = try? await call("secret.dismiss", ["name": name]); await refreshSecretAsks(tid) }
    func refreshSecretAsks(_ tid: String) async {
        guard has("commands"), !tid.isEmpty else { return }
        for attempt in 0...1 {
            if let r: SecretAsks = try? await call("secret.asks", ["thread": tid]) {
                if secretAsks[tid] != r.asks { secretAsks[tid] = r.asks }
                return
            }
            guard attempt == 0, (try? await Task.sleep(for: .milliseconds(350))) != nil, conn == .online else { return }
        }
    }

    // MARK: data/1 additions (features actions, search, models, mentions, bots, notify; the hub's native/host/src/data/ext.rs)
    func has(_ f: String) -> Bool { features.contains(f) }
    func threadAct(_ id: String, _ action: String, title: String = "", deleted: (() -> Void)? = nil) async {
        var accepted = false
        var p: [String: Any] = ["thread": id, "action": action]; if !title.isEmpty { p["title"] = title }
        do {
            let r: DThreadOpt = try await call("thread.act", p)
            flushLists()
            if action == "delete" { forgetThread(id); accepted = true }
            else if let t = r.thread { upsert(t) }
        } catch { refused(error) }
        if ConnectLifecycle.dismissDeleted(id, open: open, accepted: accepted) { deleted?() }
    }
    /// Fork thread (feature `fork`): the hub makes a thread that starts from this one's conversation; its id, to open it.
    func forkThread(_ id: String) async -> String? {
        do { let r: DThreadOpt = try await call("thread.act", ["thread": id, "action": "fork"]); flushLists(); if let t = r.thread { upsert(t); return t.id } }
        catch { failure = error.localizedDescription }
        return nil
    }
    /// Back to the original (a fork, data/1 `forkOf`): the hub hands the fork's work to the thread it came from, with that thread's next message.
    func backToOriginal(_ id: String) async -> Bool {
        do { let _: DThreadOpt = try await call("thread.act", ["thread": id, "action": "back"]); flushLists(); return true }
        catch { failure = error.localizedDescription; return false }
    }
    func badgeList() async -> DBadgeList? { try? await call("badge.list") }
    /// `refused`: where a refusal is shown instead of the note, for a sheet that would cover it.
    func projectAct(_ id: String, _ action: String, title: String = "", value: String = "", refused shown: ((String) -> Void)? = nil) async {
        var p: [String: Any] = ["project": id, "action": action]; if !title.isEmpty { p["title"] = title }; if !value.isEmpty { p["value"] = value }
        do {
            _ = try await call("project.act", p, as: DEmpty.self)
            flushLists()
            if action == "remove" { projects.removeAll { $0.id == id }; threads.removeAll { $0.project == id }; scheduleSave(); await loadSections() } else { await refresh() }
        } catch { if let shown { shown(why(error)) } else { refused(error) } }
    }
    func search(_ q: String) async -> DSearch? {
        #if DEBUG
        if fixtureActive { return HomePreviewFixtures.search(query: q, in: fixtureDataset) }
        #endif
        return try? await call("search", ["q": q])
    }
    func buyOf(_ thread: String) async -> DBuy? { guard has("buy") else { return nil }; return (try? await call("thread.buy", ["thread": thread], as: DBuyReply.self))?.buy }
    /// Buy it on a project's page: the hub's button for the project, naming the thread it buys from (`thread.buy {project}`); nil when there is nothing to buy.
    /// A project's goal and notes as written (`.backplane/intent.md`, feature `projecthome`'s `project.home`); "" when there are none.
    func projectIntent(_ project: String) async throws -> String {
        let r: DProjectHome = try await call("project.home", ["project": project])
        return r.intent
    }
    /// A project's board files (paths from its root, the project's own first; `project.home`), as the desktop's project page lists them.
    func projectBoards(_ project: String) async -> [String] {
        guard has("projecthome"), let r = try? await call("project.home", ["project": project], as: DProjectHome.self) else { return [] }
        return r.boards
    }
    func projectCard(_ project: String) async -> DProjectCard? { guard has("projectcard") else { return nil }; return try? await call("project.card", ["project": project], as: DProjectCard.self) }
    func buyOfProject(_ project: String) async -> DBuy? { guard has("buy"), let b = (try? await call("thread.buy", ["project": project], as: DBuyReply.self))?.buy, !b.thread.isEmpty else { return nil }; return b }
    func buy(_ thread: String) async throws -> String { try await call("order.buy", ["thread": thread], as: DThreadRef.self).thread }
    func find(_ thread: String, _ q: String) async -> DFind? { try? await call("find", ["thread": thread, "q": q]) }
    func searchIn(_ thread: String, _ q: String) async -> [DHit] { (try? await call("search", ["q": q, "thread": thread, "limit": 60], as: DHits.self))?.messages ?? [] }
    func order(_ thread: String) async throws -> DOrder? { (try await call("thread.order", ["thread": thread]) as DOrderReply).order }
    /// The order as it stands after Cancel: nil once it is gone. While Enterprise has not confirmed (`pending`) the card stays, with the hub's words.
    func cancelOrder(_ thread: String) async throws -> DOrder? {
        struct Answer: Decodable { var pending: Bool? }
        let a: Answer = try await call("order.cancel", ["thread": thread])
        return a.pending == true ? try await order(thread) : nil
    }
    /// The review bar (feature reviewmode, #1305), nil while the thread is no review; with `on`, the person's press first (the hub's `thread.review`), then the bar as it is now.
    func review(_ thread: String, on: Bool? = nil) async throws -> DReviewBar? {
        var p: [String: Any] = ["thread": thread]; if let on { p["on"] = on }
        return (try await call("thread.review", p) as DReviewReply).review.flatMap { $0.drawn ? $0 : nil }
    }
    func picker(thread: String?, _ choice: DNewThreadChoice = DNewThreadChoice()) async throws -> DPicker {
        var p = choice.params; if let thread { p["thread"] = thread }
        return (try await call("thread.picker", p) as DPickerReply).picker
    }
    func pick(_ id: String, action: String, value: String) async throws {
        let r: DThreadOpt = try await call("thread.pick", ["thread": id, "action": action, "value": value])
        if let t = r.thread { upsert(t) }
    }
    /// A model and its agent in one request: the same agent takes the model for its next turn, another one is a switch between turns (the hub refuses it
    /// while a turn runs, and its words are the error). Effort and account stay the hub's to settle, as with the full picker's presses.
    func switchModel(_ id: String, provider: String, model: String) async throws {
        let r: DThreadOpt = try await call("thread.model", ["thread": id, "provider": provider, "model": model])
        if let t = r.thread { upsert(t) }
    }
    /// The full picker's answer: every agent with its models, what is in force and the stars (ModelDeck.swift). Asking changes nothing.
    func modelDeck(thread: String?, _ choice: DNewThreadChoice = DNewThreadChoice()) async throws -> ModelDeck {
        struct Reply: Decodable { var picker: ModelDeck }
        var p = choice.params; if let thread { p["thread"] = thread }
        return (try await call("thread.picker", p) as Reply).picker
    }
    /// The picker's Set: agent, model, effort, speed and approvals in one request. An older hub takes the agent and its model in one, and then the rest.
    func setModel(_ id: String, _ deck: ModelDeck, _ to: DeckPick) async throws {
        let steps = deck.steps(to)
        if !steps.isEmpty, has("modelSet") {
            var p: [String: Any] = deck.request(to); p["thread"] = id
            let r: DThreadOpt = try await call("thread.model", p)
            if let t = r.thread { upsert(t) }
        } else {
            for s in steps {
                if s.action == "switch" { try await switchModel(id, provider: to.provider, model: s.value) } else { try await pick(id, action: s.action, value: s.value) }
            }
        }
        if to.provider == deck.now.provider, to.account != deck.now.account { try await pick(id, action: "account", value: to.account) }
    }
    // MARK: favorite models
    /// Whose models a thread runs on: this hub's, or the linked machine's it lives on (`<link>~<id>`).
    private func modelsPlace(_ id: String) -> String { usingKey + "|" + (id.contains("~") ? String(id.prefix { $0 != "~" }) : "") }
    /// The favorites for a thread as last listed, the model it is on now marked; nil before the hub has listed any.
    func favoriteRows(_ id: String) -> [FavoriteRow]? {
        guard let f = favorites[modelsPlace(id)] else { return nil }
        let t = threads.first { $0.id == id }
        return FavoriteRow.list(f, provider: t?.provider ?? "", model: t?.model ?? "")
    }
    func loadFavorites(_ id: String) async throws {
        let place = modelsPlace(id)
        favorites[place] = try await picker(thread: id).favorites ?? []
    }
    /// Starred or not, on every machine and client (`models.favorites`).
    func star(provider: String, model: String, on: Bool) async throws {
        let _: DEmpty = try await call("models.favorite", ["provider": provider, "model": model, "on": on])
    }
    /// The stars changed, here or on another client: a list with others is asked for again at the next hold.
    private func heardFavorites(_ keys: Any?) {
        guard let keys = keys as? [String] else { return }
        favorites = favorites.filter { $0.value.map(\.key) == keys }
    }
    func setPlanMode(_ id: String, target: DPlanMode.Target) async throws {
        let cur = threads.first(where: { $0.id == id })?.planMode
        switch target {
        case .off:
            if cur?.interaction == "plan" {
                try await pick(id, action: "interaction", value: "default")
            }
            let r: DThreadOpt = try await call("thread.planonce", ["thread": id, "on": false])
            if let t = r.thread { upsert(t) }
        case .once:
            if cur?.interaction == "plan" {
                try await pick(id, action: "interaction", value: "default")
            }
            let r: DThreadOpt = try await call("thread.planonce", ["thread": id, "on": true])
            if let t = r.thread { upsert(t) }
        case .always:
            if cur?.once == true {
                let r: DThreadOpt = try await call("thread.planonce", ["thread": id, "on": false])
                if let t = r.thread { upsert(t) }
            }
            try await pick(id, action: "interaction", value: "plan")
        }
    }
    #if DEBUG
    #if targetEnvironment(simulator)
    @ObservationIgnored weak var gatePosition: DPrependPosition?
    var gateInterrupted = false
    private(set) var gateReads = 0

    /// Three long threads whose agents write all the time: a message grows by a few words ten times a second, and every two seconds the next one begins.
    private func previewWriting() {
        let table = "\n\n| Net | Width |\n|---|---|\n| GND | 0.5 mm |\n| VCC | 0.3 mm |", code = "\n\n```\n" + String(repeating: "check(via, clearance: 0.2)\n", count: 9) + "```"
        let ids = ["open0", "open1", "open2"]
        threads = ids.map { DThread(id: $0, title: Tr.t("Thread"), state: "working") }
        for id in ids {
            entries[id] = (1...300).map { n in
                let words = String(repeating: "Routed the next net and checked its clearance. ", count: n % 6)
                return DEntry(id: "\(id)-\(n)", kind: n % 4 == 0 ? "user" : "assistant", text: "Message \(n). \(words)" + (n % 9 == 2 ? table : n % 9 == 6 ? code : ""), at: n)
            }
        }
        Task { @MainActor in
            for tick in 1... {
                guard (try? await Task.sleep(for: .milliseconds(100))) != nil else { return }
                for id in ids {
                    guard var list = entries[id], let last = list.last else { continue }
                    if tick % 20 == 0 { list.append(DEntry(id: "\(id)-\(300 + tick)", kind: "assistant", text: "Next.", at: 300 + tick)) }
                    else { list[list.count - 1] = DEntry(id: last.id, kind: last.kind, text: last.text + " and on to the next net", at: last.at) }
                    entries[id] = list
                }
            }
        }
    }

    // Drive the real conversation and tray on the Simulator. Feed completed
    // paragraphs through the same live subscription as a data/1 push.
    func streamGateLinks() async {
        let env = ProcessInfo.processInfo.environment
        let hub = env["BP_LINK_HUB"] == "1" && env["BACKPLANE_LINK"] != nil
        let idle = env["BP_LINK_IDLE"] == "1"
        if hub {
            openThread("preview")
            if conn == .offline { connect() }
            while paras("preview").isEmpty {
                guard !Task.isCancelled else { return }
                try? await Task.sleep(for: .milliseconds(100))
            }
        } else {
            features = ["reply", "skillrefs"]
            threads = [DThread(id: "preview", title: "Preview", state: idle ? "done" : "working")]
        }
        var skill = DEntry(id: "skill", kind: "user", text: "$pdf", at: 1)
        skill.refs = [DWordRef(word: "$pdf", kind: "skill", name: "pdf", state: "ok")]
        var fetch = DEntry(id: "fetch", kind: "tool", text: "https://tool.example.org", at: 2)
        fetch.tool = DTool(name: "Fetch", summary: fetch.text, state: "done")
        entries["preview"] = [
            DEntry(id: "old", kind: "assistant", text: "Select these words.\n\n[Older reply](https://example.org)\n\n[Other thread](backplane://thread/other)", at: 1),
            skill, fetch,
            DEntry(id: "note", kind: "note", text: "https://note.example.org", at: 3),
            DEntry(id: "mail", kind: "user", text: "person@example.org", at: 4),
        ]
        if !hub {
            let ask = live.ask("preview")
            live.answer(ask, sub: 1, rows: [LivePara(id: "reply", pieces: [
                "[Live file](file:///src/main.swift)", String(repeating: "More text in the reply. ", count: 80),
            ])])
        }
        var tick = 0
        while !Task.isCancelled {
            if idle && tick > 0 {
                try? await Task.sleep(for: .seconds(10))
                continue
            }
            tick += 1
            LinkGate.active?.tick = tick
            let row = DWorkRow(title: Tr.t("Working…"), kind: "task", state: "working", doing: "Step \(tick)",
                               act: "open-thread", value: "child", label: Tr.t("Open"))
            work["preview"] = DWork(word: "working", live: 1, rows: [row])
            if !hub && !idle && tick.isMultiple(of: 5) {
                live.push(["thread": "preview", "sub": 1, "id": "reply", "append": "Next paragraph \(tick)."])
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    func previewGate(_ scene: String) {
        previewWideThread()
        if scene == "scroll" {
            entries["preview"] = (1...60).map {
                DEntry(id: "row-\($0)", kind: "assistant", text: "Message \($0) with enough detail for a second line on a phone.", at: $0)
            }
        }
        if scene == "open" { previewWriting() }
        guard scene == "room" else { return }
        projects = [try! JSONDecoder().decode(DProject.self, from: Data(#"{"id":"p1","title":"Orchid"}"#.utf8))]
        features.insert("replyImages")
        let size = CGSize(width: 120, height: 64)
        let png = UIGraphicsImageRenderer(size: size).pngData { context in
            UIColor.red.setFill()
            context.fill(CGRect(origin: .zero, size: size))
        }
        Self.attachmentCache.setObject(png as NSData, forKey: "mi:post1\n/chart.png" as NSString)
        conn = .online
    }
    #endif

    func previewWideThread() {
        features = ["voice", "picker"]
        let memory = try? JSONDecoder().decode(DMemory.self, from: Data(#"{"line":"Memory on · view 40/48 KB","status":"1 message behind","state":"behind"}"#.utf8))
        threads = [DThread(id: "preview", title: "Preview", state: "working", memory: memory)]
        let wide = String(repeating: "abcdef", count: 45)
        var entry = DEntry(id: "reply", kind: "assistant", text: "[Release \(wide)](https://example.org)\n\n```\n\(wide)\n```\n\n- Inline `\(wide)`", at: 1)
        entry.launched = [DLaunchedThread(threadId: "linked", title: String(repeating: "Release and pin software ", count: 4))]
        entries["preview"] = [entry]
    }

    static func previewPlan(_ raw: Data) -> DataClient {
        let c = DataClient.shared
        c.mgmtDigest = "preview"
        c.mgmtProject = "/proj/ecc83-pp.kicad_pro"
        c.mgmt["mgmt.plan.preview"] = raw
        return c
    }

    /// Populate `DataClient` from `HomePreviewFixtures` for hub-free UI captures (`BACKPLANE_FIXTURE=stress300|compact`).
    func applyPreviewFixture(_ mode: String) {
        let ds = (mode.lowercased() == "compact") ? HomePreviewFixtures.compact : HomePreviewFixtures.stress300
        fixtureActive = true
        fixtureDataset = ds
        // Use the pairing parser just like a real switch. Neither fixture has a listening port.
        links = ["http://127.0.0.1:0", "http://127.0.0.2:0"]
        let keys = links.compactMap(Pairing.key)
        precondition(keys.count == 2 && keys[0] == usingKey && keys[0] != keys[1])
        pairingUnavailable = false
        needsRepair = false
        conn = .online
        hasAttemptedConnect = true
        listsLoaded = true
        failure = ""
        features = ["sections", "search", "models", "mentions", "bots", "cats", "swarm", "settled", "history", "picker", "fork", "find"]
        projects = ds.projects
        threads = ds.threads
        bots = ds.bots
        rooms = ds.rooms
        if let sec = try? JSONDecoder().decode(DSections.self, from: ds.sectionsJSON) {
            sections = sec.sections
            groupsTo = sec.groupsTo
            sideTabs = sec.tabs
            if let m = sec.machines { chips = m }
        }
        for tid in ["t-need-approval", "t-run-1"] {
            entries[tid] = HomePreviewFixtures.sampleEntries(for: tid, nowMs: ds.nowMs)
            loadedThreads.insert(tid)
        }
        cats.seedFixture(HomePreviewCatRigs.rigs())
        SurfaceCenter.shared.applyPreviewFixture(ds, hubKey: keys[0], labKey: keys[1])
    }
    #endif

    func mgmtRaw(_ id: String) -> Data? {
        guard !mgmtDigest.isEmpty else { return nil }
        return mgmt["mgmt.\(id).\(mgmtDigest)"]
    }
    func mgmtWatch(_ project: String) async {
        guard !project.isEmpty else { return }
        if project != mgmtAsked { mgmtAsked = project; mgmtDigest = ""; mgmtProject = "" }
        guard let raw = try? await callRaw("mgmt.watch", ["project": project]),
              let o = (try? JSONSerialization.jsonObject(with: raw)) as? [String: Any],
              let d = o["digest"] as? String, !d.isEmpty, project == mgmtAsked else { return }
        var next = mgmt
        if let state = o["state"] as? [String: Any], let sd = WireJSON.data(state) {
            next["mgmt.state.\(d)"] = sd
        }
        if let dataObj = o["data"] as? [String: Any] {
            for (k, v) in dataObj {
                if let vo = v as? [String: Any], let vd = WireJSON.data(vo) {
                    next["mgmt.\(k).\(d)"] = vd
                }
            }
        }
        mgmt = next
        mgmtDigest = d
        mgmtProject = (o["project"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? project
        mgmtRev += 1
    }
    func planGet(_ pro: String, board: Bool = true) async throws -> Data {
        let target = pro.isEmpty ? mgmtProject : pro
        return try await callRaw("plan.get", ["pro": target, "board": board])
    }
    func planApprove(_ pro: String, layer: String, ids: [String], approve: Bool) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.approve", ["pro": target, "layer": layer, "ids": ids, "approve": approve], as: DEmpty.self)
    }
    func planUpdate(_ pro: String, ops: [[String: Any]], base: Int?) async throws -> Int? {
        let target = pro.isEmpty ? mgmtProject : pro
        var p: [String: Any] = ["pro": target, "ops": ops]
        if let base { p["base"] = base }
        let raw = try await callRaw("plan.update", p)
        if let o = (try? JSONSerialization.jsonObject(with: raw)) as? [String: Any] {
            if let r = o["revision"] as? Int { return r }
            if let res = o["result"] as? [String: Any], let r = res["revision"] as? Int { return r }
        }
        return nil
    }
    func planVerify(_ pro: String) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.verify", ["pro": target], as: DEmpty.self)
    }
    func planStop(_ pro: String) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.stop", ["pro": target], as: DEmpty.self)
    }
    func planResume(_ pro: String) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.resume", ["pro": target], as: DEmpty.self)
    }
    func planEnable(_ pro: String, on: Bool) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.enable", ["pro": target, "on": on], as: DEmpty.self)
    }
    func planFocus(_ pro: String, id: String) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        _ = try await call("plan.focus", ["pro": target, "id": id], as: DEmpty.self)
    }
    func planSeed(_ pro: String, redo: Bool = false) async throws {
        let target = pro.isEmpty ? mgmtProject : pro
        var params: [String: Any] = ["pro": target]
        if redo { params["redo"] = true }
        _ = try await call("plan.seed", params, as: DEmpty.self)
    }
    // The BOM and Checks panels (DataMgmt.swift): the hub's own data, edit and fix, the calls Android's DataClient makes.
    func mgmtObject(_ id: String) -> [String: Any]? { mgmtRaw(id).flatMap { (try? JSONSerialization.jsonObject(with: $0)) as? [String: Any] } }
    /// A BOM line's MPN or DNP written as the person's own edit: into the open KiCad, else the saved schematic. The answer says where, and what it was.
    func bomEdit(refs: [String], field: String, value: String) async throws -> [String: Any] {
        let raw = try await callRaw("mgmt.bom.edit", ["project": mgmtProject, "refs": refs, "field": field, "value": value])
        return ((try? JSONSerialization.jsonObject(with: raw)) as? [String: Any]) ?? [:]
    }
    /// The message that asks the agent to fix a finding (the hub writes it; the app sends it to the thread).
    func checksFix(_ id: String) async throws -> String {
        let raw = try await callRaw("kicad.checks.fix", ["project": mgmtProject, "id": id])
        return (((try? JSONSerialization.jsonObject(with: raw)) as? [String: Any])?["text"] as? String) ?? ""
    }
    /// Shows a finding in the open KiCad, when there is one.
    func checksFocus(_ id: String) async { _ = try? await callRaw("kicad.checks.focus", ["project": mgmtProject, "id": id]) }
    /// `thread`: the thread the draft is for; the hub lists `$` skills as that thread's project and agent have them.
    func mentions(_ q: String, kind: String, thread: String = "", before: String = "") async -> [DMention] {
        var p: [String: Any] = ["q": q, "kind": kind, "limit": 8]
        if !thread.isEmpty { p["thread"] = thread }
        if (kind == "%" || kind == ">") && before.contains("~") { p["before"] = before }
        return ((try? await call("mentions.list", p) as DMentions)?.items) ?? []
    }
    /// The reference words of a draft's `text` (every sigil) as refs (`mentions.resolve`, feature `skillrefs`): the composer draws each as a pill. nil when the hub did not answer.
    func resolveRefs(_ thread: String, _ text: String) async -> [DWordRef]? {
        guard has("skillrefs") else { return nil }
        return (try? await call("mentions.resolve", ["thread": thread, "text": text]) as DWordRefs)?.refs
    }
    /// Open on a pill's card (docs/PHONE-DATA.md, Pills): what the word points at, as a link to it opens (DataLinks.swift): a thread, a project's page, a
    /// bot's chat (the thread `bots.list` names for it) or a room.
    func openRef(_ r: DWordRef) {
        guard r.opens else { return }
        if let target = DLinkTarget.reference(kind: r.kind, id: r.id, name: r.label) {
            linkTarget = target
        } else {
            Task {
                if !bots.contains(where: { $0.id == r.id && !$0.thread.isEmpty }) { await loadBots() }
                if let b = bots.first(where: { $0.id == r.id }), !b.thread.isEmpty { linkTarget = DLinkTarget(kind: .thread, id: b.thread) } else { say("This thread, bot or room is not on this hub: it was deleted, or it is on another machine.") }
            }
        }
    }
    func loadBots() async {
        guard has("bots"), let r: DDirectory = try? await call("bots.list") else { return }
        if let o = open, let b = bots.first(where: { $0.thread == o }) { openBot = b }
        var changed = false
        if bots != r.bots { bots = r.bots; changed = true }
        if rooms != r.rooms { rooms = r.rooms; changed = true }
        if changed { scheduleSave() }
        if uberAfterPair, let u = bots.first(where: { $0.uber && !$0.thread.isEmpty }) { uberAfterPair = false; pendingThread = u.thread }
        // the uberbot's chat follows a home move: the same row, the same thread, now drawn from the machine that holds it
        if let o = open { if let b = bots.first(where: { $0.thread == o }) { openBot = b } else if let to = DBot.followed(o, openBot, r.bots) { openBot = nil
            // the chat is re-pointed once its row is in: until then it would draw a thread with no name (Nov 11: "Thread" for two seconds)
            if threads.contains(where: { $0.id == to }) { pushThread = to } else { let g = gen; Task { try? await self.loadThreads(g); self.pushThread = to } } } }
    }
    /// Who does its long work (`bot.mode`), and the list is read again.
    func botMode(_ bot: String, own: Bool) async { _ = try? await call("bot.mode", ["bot": bot, "mode": own ? "coordinator" : "worker"]) as DEmpty; await loadBots() }
    /// Delete bot (`bot.delete`; the row asked first): the hub stops its chat, and the list is read again.
    func botDelete(_ bot: String) async { _ = try? await call("bot.delete", ["bot": bot]) as DEmpty; await loadBots() }
    /// Delete room (`room.delete`; the row asked first), and the list is read again.
    func roomDelete(_ room: String) async { _ = try? await call("room.delete", ["room": room]) as DEmpty; await loadBots() }
    // A failed read during reconnect tells us nothing about whether the room is empty,
    // whereas an explicit `ROOM_DELETED` reply confirms the room was deleted.
    func roomPosts(_ room: String) async -> RoomRefresh.Outcome<DPost> {
        #if DEBUG && targetEnvironment(simulator)
        // Supply only the transport result. Foreground refresh, retention and rendering run normally.
        if room == "preview-room", ProcessInfo.processInfo.environment["BP_GATE_SCENE"] == "room" {
            gateReads += 1
            if gateReads > 1 { return .transientFailure }
            let post = #"{"id":"post1","from":"bot","text":"Saved reply\n\n/chart.png\n\n%Orchid","images":["/chart.png"]}"#
            return .posts([try! JSONDecoder().decode(DPost.self, from: Data(post.utf8))])
        }
        #endif
        do {
            return .posts(try await call("room.posts", ["room": room, "limit": 60], as: DPosts.self).posts)
        } catch let e as DError where RoomRefresh.isRoomDeleted(code: e.code) {
            return .deleted
        } catch {
            return .transientFailure
        }
    }
    /// The rooms' composers (RoomPosting), by their draft key: a post on its way goes on when its room is left.
    @ObservationIgnored private var roomPostings: [String: RoomPosting] = [:]
    func roomPosting(_ room: String) -> RoomPosting {
        let key = box("room/" + room)
        if let kept = roomPostings[key] { return kept }
        let made = RoomPosting(box: key, get: { drafts[$0] }, put: { [weak self] in self?.putDraft($0, $1) })
        roomPostings[key] = made
        return made
    }
    func roomPost(_ room: String, _ post: RoomPosting.Post, swarm: Bool = false) async throws {
        var params: [String: Any] = ["room": room, "text": post.text, "clientId": post.id]
        if !post.images.isEmpty { params["attachments"] = Self.attachmentsParam(post.images) }
        _ = try await call(swarm ? "swarm.post" : "room.post", params, as: DEmpty.self)
        if !swarm { roomPostsMoved += 1 }
    }

    // MARK: swarms (feature swarm, docs/SWARM.md Client data)
    func loadSwarms() async { guard has("swarm"), let r: DSwarmList = try? await callHeld(heldSwarms, "swarm.list", ["project": ""]) else { return }; if swarmPlaces != r.machines { swarmPlaces = r.machines }; if swarms != r.swarms { swarms = r.swarms; scheduleSave() } }
    @ObservationIgnored private var swarmsDue = false
    /// a board, state or member turn changed: the list's rows again, once for a burst
    private func swarmsMoved() { guard !swarmsDue else { return }; swarmsDue = true; Task { try? await Task.sleep(nanoseconds: 400_000_000); swarmsDue = false; await loadSwarms() } }
    func swarmGet(_ room: String, since: String = "") async throws -> DSwarmBoard {
        var p: [String: Any] = ["room": room]; if !since.isEmpty { p["since"] = since }
        return try await call("swarm.get", p)
    }
    func swarmPost(_ room: String, _ post: RoomPosting.Post) async throws {
        try await roomPost(room, post, swarm: true)
    }
    func swarmAct(_ room: String, _ action: String, _ extra: [String: Any] = [:]) async throws {
        _ = try await call("swarm.act", extra.merging(["room": room, "action": action]) { _, b in b }, as: DEmpty.self)
        await loadSwarms()
    }
    /// A swarm need's button (DataSwarmNeed): `swarm.act` with its parameters (Swarm.press), then the sections and swarms again; where the reply sends
    /// the person (an account's sign-in, a thread) is returned. Throws the hub's refusal.
    func swarmNeedAct(_ p: [String: String]) async throws -> SwarmOpen? {
        let r: DSwarmActReply = try await call("swarm.act", p)
        await loadSections(); await loadSwarms()
        return Swarm.opened(r.open, room: p["room"] ?? "")
    }
    func swarmCreate(_ p: [String: Any]) async throws -> String {
        let r: DSwarmCreated = try await call("swarm.create", p)
        await loadSwarms(); return r.room
    }
    func modelsList() async throws -> [String: [DModelRow]] {
        guard has("models") else { return [:] }
        let r: DModelsList = try await call("models.list")
        return r.models
    }

    // MARK: alerts: only what the hub's gate lets through reaches here (native/host/src/push): an APNs push, or the same on the socket for a phone with no token
    private func notified(_ o: [String: Any]) {
        guard !streamer else {
            if UIApplication.shared.applicationState == .active { SurfaceCenter.shared.toast(SurfaceToast(info: o, title: "", body: "", category: Self.category(o))) }
            return
        }
        if let v = o["soundVolume"] as? Int { notifySoundVolume = max(0, min(100, v)) }
        else if let v = o["soundVolume"] as? Double { notifySoundVolume = max(0, min(100, Int(v.rounded()))) }
        let soundOn = notifySoundEnabled && notifySoundVolume > 0 && AppSettings.shared.alertSound && (o["sound"] as? Bool ?? true)
        if UIApplication.shared.applicationState == .active {
            if needsSoundTracker.takeSlot(enabled: soundOn) { NotifySound.play(volume: notifySoundVolume) }
            let t = SurfaceToast(info: o, title: o["title"] as? String ?? "", body: o["body"] as? String ?? "", category: Self.category(o))
            if t.thread != viewing || !t.target.sub.isEmpty { SurfaceCenter.shared.toast(t) }
            return
        }
        guard pushToken == nil else { return }
        guard AppSettings.shared.alerts || o["through"] as? Bool == true else { return }
        let n = UNMutableNotificationContent()
        n.title = (o["title"] as? String ?? "").isEmpty ? "Backplane" : o["title"] as? String ?? ""
        n.body = o["body"] as? String ?? ""
        let thread = o["thread"] as? String ?? "", key = o["key"] as? String ?? ""
        n.threadIdentifier = thread
        var info: [String: Any] = [
            "thread": thread,
            "ask": o["ask"] as? String ?? "",
            "key": key,
            "link": o["link"] as? String ?? "",
            "url": o["url"] as? String ?? "",
            "hub": hubKey,
        ]
        if let sub = (o["subKey"] as? String) ?? (o["sub"] as? String), !sub.isEmpty { info["sub"] = sub }
        if let room = o["room"] as? String, !room.isEmpty { info["room"] = room }
        if let kind = o["kind"] as? String, !kind.isEmpty { info["kind"] = kind }
        if let quick = o["quick"] as? String, !quick.isEmpty { info["quick"] = quick }
        n.userInfo = info
        n.categoryIdentifier = Self.category(o)
        n.interruptionLevel = o["kind"] as? String == "needs_you" ? .timeSensitive : o["kind"] as? String == "digest" ? .passive : .active
        if let b = o["badge"] as? Int { n.badge = NSNumber(value: b) }
        n.filterCriteria = FocusRule.criteria(needs: o["kind"] as? String == "needs_you", project: o["project"] as? String ?? "", hidden: false)
        if soundOn { n.sound = NotifySound.notificationSound }
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: key, content: n, trigger: nil))
    }
    /// Which buttons an alert that came on the socket has: the category APNs would have named (native/host/src/push/mod.rs `treat`).
    private static func category(_ o: [String: Any]) -> String {
        func s(_ k: String) -> String { o[k] as? String ?? "" }
        if let c = o["category"] as? String, !c.isEmpty { return c }
        if !s("ask").isEmpty { return s("quick").isEmpty ? "APPROVAL_REVIEW" : "APPROVAL_ASK" }
        if s("thread").isEmpty || s("kind") == "digest" { return "OPEN" }
        return s("kind") == "needs_you" ? "THREAD_REPLY" : "THREAD_DONE"
    }
    /// A clear from the hub: what was dealt with leaves this phone, by its key, by its request, or by its thread.
    /// A silent Mark all as read can also clear keys that didn't fit in the payload.
    func cleared(_ keys: [String], badge: Int?, ask: String = "", thread: String = "", all: Bool = false, hub: String) async {
        let alerts = HubAlerts(hub: hub, links: links)
        SurfaceCenter.shared.toastGone(thread: thread)
        await SurfaceCenter.shared.load()
        let c = UNUserNotificationCenter.current(), named = Set(keys)
        if let badge { try? await c.setBadgeCount(badge) }
        let gone = await c.deliveredNotifications().filter {
            alerts.clears($0.request.content.userInfo, keys: named, ask: ask, thread: thread, all: all)
        }.map(\.request.identifier)
        if !gone.isEmpty { c.removeDeliveredNotifications(withIdentifiers: gone) }
    }
    private struct PushState: Decodable { var keys: [String]; var badge: Int; var quiet: String; var urgent: Bool }
    /// What is waiting, on connect and on coming to the front: the badge, and whatever was dealt with while this phone slept leaves it.
    func syncPush() async {
        let alerts = HubAlerts(hub: hubKey, links: links)
        guard has("push"), let s = try? await call("push.state", as: PushState.self), alerts.hub == hubKey else { return }
        quiet = s.quiet; quietUrgent = s.urgent
        let c = UNUserNotificationCenter.current()
        try? await c.setBadgeCount(s.badge)
        let kept = Set(s.keys)
        let stale = await c.deliveredNotifications().filter { alerts.stale($0.request.content.userInfo, keeping: kept) }.map(\.request.identifier)
        if !stale.isEmpty { c.removeDeliveredNotifications(withIdentifiers: stale) }
    }
    /// Alerts not decided yet: DataAlertsBanner says why and offers them; the system's question comes only from its Allow alerts. Not now hides it for a week (alertsLater, alertsDue).
    var alertsAsk = false
    /// The banner's Not now: kept (seconds since 1970, key alerts.later.at), so the banner waits a week, not just until the next launch.
    func alertsLater() { alertsAsk = false; UserDefaults.standard.set(Date().timeIntervalSince1970, forKey: "alerts.later.at") }
    /// Launch, and once a hub can use it: take a token when alerts are allowed; when they are not decided yet, offer them (DataAlertsBanner) instead of asking at once.
    func enablePush(ask: Bool = false) async {
        guard has("push") else { return }
        let c = UNUserNotificationCenter.current()
        var status = await c.notificationSettings().authorizationStatus
        if status == .notDetermined, AppSettings.shared.alerts {
            if !ask { alertsAsk = alertsDue(now: Date().timeIntervalSince1970, laterAt: UserDefaults.standard.double(forKey: "alerts.later.at")); return }
            alertsAsk = false
            _ = try? await c.requestAuthorization(options: [.alert, .sound, .badge])
            status = await c.notificationSettings().authorizationStatus
        }
        if status == .authorized || status == .provisional || status == .ephemeral { UIApplication.shared.registerForRemoteNotifications() }
    }
    func tokenGot(_ token: String) {
        let previous = pushToken
        pushToken = token
        Task {
            if let old = previous, old != token, has("push") {
                _ = try? await call("device.drop", ["token": old], as: DEmpty.self)
            }
            await registerPush()
        }
    }
    /// The name the hub's Notifications page gives this phone (native/host/src/push/page.rs `handle`: twelve hex digits of the token's SHA-256); empty with no token.
    var pushHandle: String { pushToken.map { SHA256.hash(data: Data($0.utf8)).prefix(6).map { String(format: "%02x", $0) }.joined() } ?? "" }
    private func registerPush() async {
        await syncIslands()
        guard let t = pushToken else { return }
        let env = APNsEnv.current()
        let bundle = Bundle.main.bundleIdentifier ?? ""
        if has("push") {
            _ = try? await call("device.register", [
                "token": t,
                "platform": "ios",
                "kind": "alert",
                "env": env,
                "bundle": bundle,
                "name": UIDevice.current.name,
            ], as: DEmpty.self)
            await pushMute() // which also tells the Enterprise gateway
        } else {
            await registerEnterprise()
        }
    }
    /// The same token and switch, for the person's Enterprise push gateway (when signed in there).
    func registerEnterprise() async {
        guard let t = pushToken else { return }
        let env = APNsEnv.current()
        await EnterprisePush.shared.registerDevice(token: t, env: env, bundle: Bundle.main.bundleIdentifier ?? "", muted: !AppSettings.shared.alerts)
    }
    var apnsToken: String? { pushToken }
    /// Names this phone to a hub in place of a token, on every hub it is paired with.
    static var installation: String {
        let d = UserDefaults.standard, id = d.string(forKey: "island.installation") ?? UUID().uuidString
        d.set(id, forKey: "island.installation"); return id
    }
    /// What a hub needs to know to write this phone's pushes: whether it is muted, and whether its Focus hides names.
    func devicePrefs(hide: Bool) -> [String: Any] {
        var p: [String: Any] = ["installation": Self.installation, "private": hide, "mute": !AppSettings.shared.alerts]
        if let t = pushToken { p["token"] = t }
        return p
    }
    /// This phone's switch: off, only what the person let through reaches it.
    func pushMute() async {
        if !AppSettings.shared.alerts { await syncIslands() }
        guard has("push"), let t = pushToken else { return }
        _ = try? await call("device.prefs", devicePrefs(hide: focusHides).merging(["token": t]) { _, b in b }, as: DEmpty.self)
        await registerEnterprise()
    }
    func setQuiet(_ spec: String) async { quiet = spec; _ = try? await call("push.prefs", ["notify.quiet": spec], as: DEmpty.self) }
    func setQuietUrgent(_ on: Bool) async { quietUrgent = on; _ = try? await call("push.prefs", ["notify.quiet.urgent": on ? "on" : "off"], as: DEmpty.self) }
    /// A tapped notification opens its exact target: thread, sub-chat (subview), pending approval, swarm room, account, or settings.
    func openPush(_ target: PushTarget) {
        // a push from another hub on the list (its url in `hub`): that hub first, then what it links to
        if let k = links.compactMap(Pairing.key).first(where: { $0 == target.hub }) ?? Pairing.key(target.hub), !k.isEmpty, k != usingKey, links.contains(where: { Pairing.key($0) == k }) {
            if k == homeKey, links.first.flatMap(Pairing.key) != k { if !onHome { close(); onHome = true; reset(); loadCache(); loadOutbox(); connect() } }
            else { useHub(k) }
        }
        if !target.account.isEmpty || !target.settings.isEmpty || !target.room.isEmpty || !target.thread.isEmpty {
            pushTarget = target
            return
        }
        if target.link.hasPrefix("backplane://") || target.link.hasPrefix("bpgpui://"), let u = URL(string: target.link) {
            openLink(u, thread: "")
        }
    }
    /// Convenience overload for callers passing individual push fields.
    func openPush(thread: String, ask: String, link: String = "", hub: String = "") {
        openPush(PushTarget.parse(userInfo: ["thread": thread, "ask": ask, "link": link, "hub": hub]))
    }
    var viewing: String? { open }

    // MARK: cache (split per-hub disk snapshots: tiny shell.json + lazy per-thread files for <15 ms cold launch)
    private struct LegacyCache: Codable {
        var hub: String; var projects: [DProject]; var threads: [DThread]; var entries: [String: [DEntry]]; var older: [String: String]
        var features: [String]?; var sections: [DSection]?; var groupsTo: [DGroupTo]?; var bots: [DBot]?; var rooms: [DRoom]?; var swarms: [DSwarmRow]?; var shellHashes: [String: String]?
    }
    private static var legacyCacheURL: URL {
        let d = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        return d.appendingPathComponent("data-cache-v1.json")
    }
    private static func cacheURL(for hubKey: String) -> URL {
        let d = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        let safe = String(hubKey.map { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-") ? $0 : "_" })
        return d.appendingPathComponent("data-cache-v1-\(safe).json")
    }
    private func loadCache() { readCache(); resumeSent() }
    private func readCache() {
        #if DEBUG || BP_MEASURE
        let t0 = DispatchTime.now().uptimeNanoseconds
        #endif
        guard let hub = link.flatMap({ Pairing.key($0) }) else { return }
        if let s = snapshotStore.loadShell(hubKey: hub, as: ShellSnapshot<DSection, DGroupTo, DSwarmRow>.self) {
            hubEpoch = s.epoch; shellSeq = s.seq
            projects = s.projects; threads = s.threads
            features = Set(s.features); sections = s.sections; groupsTo = s.groupsTo; sideTabs = s.sideTabs
            bots = s.bots; rooms = s.rooms; swarms = s.swarms; home = s.home; shellHashes = s.shellHashes
            // the pick is not kept: every machine again. A snapshot from before the machines were kept asks for the sections once more
            if let saved = s.chips { chips = saved.map { var c = $0; c.on = c.value.isEmpty; return c } } else { shellHashes.removeValue(forKey: "@sections") }
            activeThreadId = s.activeThreadId
            if let active = s.activeThreadId, !active.isEmpty {
                restoredThreadId = active
                open = active
                ensureThreadLoadedFromDisk(active)
            }
            listsLoaded = !s.threads.isEmpty || !s.projects.isEmpty || !s.sections.isEmpty
            #if DEBUG || BP_MEASURE
            let ms = Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e6
            NSLog("BPWake cache_load v2=true threads=%d sections=%d active=%@ ms=%.1f", threads.count, sections.count, activeThreadId ?? "none", ms)
            #endif
            return
        }
        // Seamless one-time fallback from legacy monolithic v1 cache.
        let d = (try? Data(contentsOf: Self.cacheURL(for: hub))) ?? (try? Data(contentsOf: Self.legacyCacheURL))
        guard let d, let c = try? JSONDecoder().decode(LegacyCache.self, from: d), c.hub == hub else { return }
        projects = c.projects; threads = c.threads; entries = c.entries; older = c.older
        olderUnknown = Set(c.entries.keys)
        features = Set(c.features ?? []); sections = c.sections ?? []; groupsTo = c.groupsTo ?? []
        bots = c.bots ?? []; rooms = c.rooms ?? []; swarms = c.swarms ?? []; shellHashes = c.shellHashes ?? [:]
        shellHashes.removeValue(forKey: "@sections") // it kept no machines
        dirtyThreads = Set(c.entries.keys)
        listsLoaded = !c.threads.isEmpty || !c.projects.isEmpty || !sections.isEmpty
        #if DEBUG || BP_MEASURE
        let ms = Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e6
        NSLog("BPWake cache_load v2=false threads=%d sections=%d ms=%.1f", threads.count, sections.count, ms)
        #endif
    }
    /// Something kept on disk changed. Open threads are saved in a moment; the list is one file, rewritten whole whatever changed in it, so it is
    /// held back (ShellHold): what waits is written when the app leaves the front or another hub is used. What the hub cannot send again (the open
    /// thread) does not wait: SavedPlace.
    private func scheduleSave() {
        #if DEBUG
        if fixtureActive { return }
        #endif
        shellOwed = link.flatMap { Pairing.key($0) }
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(350))
            guard !Task.isCancelled, let self else { return }
            let wait = self.shellHold.wait(now: ProcessInfo.processInfo.systemUptime)
            self.save(shell: wait == 0)
            guard wait > 0, self.shellTask == nil else { return }
            self.shellTask = Task { [weak self] in
                try? await Task.sleep(for: .seconds(wait))
                guard !Task.isCancelled, let self else { return }
                self.save(shell: true)
            }
        }
    }
    private func shellSnapshot(_ hub: String) -> ShellSnapshot<DSection, DGroupTo, DSwarmRow> {
        ShellSnapshot(
            hub: hub,
            epoch: hubEpoch,
            seq: shellSeq,
            projects: projects,
            threads: threads,
            sections: sections,
            groupsTo: groupsTo,
            sideTabs: sideTabs,
            bots: bots,
            rooms: rooms,
            swarms: swarms,
            features: Array(features).sorted(),
            home: home,
            shellHashes: shellHashes,
            activeThreadId: activeThreadId,
            chips: chips
        )
    }
    func flushCacheNow() { save(shell: true) }
    /// Captures immutable snapshots on MainActor and writes them atomically on SnapshotStore's background queue.
    private func save(shell: Bool) {
        saveTask?.cancel(); saveTask = nil
        guard let hub = link.flatMap({ Pairing.key($0) }) else { return }
        if shell { shellTask?.cancel(); shellTask = nil; shellOwed = nil; shellHold.wrote(now: ProcessInfo.processInfo.systemUptime) }
        let keepIds = SnapshotReconcile.pinnedThreadIds(
            activeThreadId: activeThreadId,
            botThreadIds: bots.map(\.thread),
            recentThreadIds: threads.map(\.id),
            limit: 20
        )
        let toWriteIds = dirtyThreads.intersection(keepIds)
        dirtyThreads.removeAll(keepingCapacity: true)
        var threadSnaps: [ThreadSnapshot] = []
        threadSnaps.reserveCapacity(toWriteIds.count)
        for tid in toWriteIds {
            guard let list = entries[tid] else { continue }
            // Strip `live = false` on disk so offline cold launch after a mid-stream kill never paints a stuck streaming bubble.
            // Keep up to 128 recently loaded entries per conversation window with an exact resume cursor (#2432).
            let committedAll: [DEntry] = list.filter { !$0.sending && !$0.failed }.map { entry in
                var copy = entry
                if copy.live { copy.live = false }
                return copy
            }
            if let b = pageBoundaries[tid] {
                let held = Set(committedAll.map(\.id))
                pageBoundaries[tid] = b.filter { held.contains($0.firstEntryId) }
            }
            let trimmed = SnapshotReconcile.trimWindowForDisk(
                entries: committedAll,
                older: older[tid],
                boundaries: pageBoundaries[tid] ?? [],
                limit: SnapshotStore.maxSavedEntriesPerThread
            )
            let committed = trimmed.entries
            threadSnaps.append(ThreadSnapshot(
                hub: hub,
                threadId: tid,
                epoch: hubEpoch,
                seq: threadSeqs[tid] ?? 0,
                entries: committed,
                older: trimmed.older,
                hashes: threadHashes[tid] ?? [:],
                ids: threadIds[tid] ?? committed.map(\.id),
                exact: trimmed.exact && !olderUnknown.contains(tid)
            ))
        }
        let snapsToWrite = threadSnaps
        let place = SavedPlace(hub: hub, activeThreadId: activeThreadId), moved = place != placeSaved
        placeSaved = place
        guard shell || moved || !snapsToWrite.isEmpty else { return }
        let pinnedIds: Set<String> = Set([activeThreadId].compactMap { $0 })
        var bgTaskId = UIBackgroundTaskIdentifier.invalid
        bgTaskId = UIApplication.shared.beginBackgroundTask(withName: "BackplaneSnapshotSave") {
            if bgTaskId != .invalid {
                UIApplication.shared.endBackgroundTask(bgTaskId)
                bgTaskId = .invalid
            }
        }
        let endBg: @Sendable () -> Void = {
            DispatchQueue.main.async {
                if bgTaskId != .invalid {
                    UIApplication.shared.endBackgroundTask(bgTaskId)
                    bgTaskId = .invalid
                }
            }
        }
        // (one queue: the list or the place first, then the threads)
        if shell { snapshotStore.saveShellAsync(shellSnapshot(hub), onComplete: snapsToWrite.isEmpty ? endBg : nil) }
        else if moved { snapshotStore.savePlaceAsync(place, onComplete: snapsToWrite.isEmpty ? endBg : nil) }
        if !snapsToWrite.isEmpty { snapshotStore.saveThreadsAsync(hubKey: hub, snapshots: snapsToWrite, keepIds: keepIds, pinnedIds: pinnedIds, onComplete: endBg) }
    }
}

/// `project.home`'s goal and notes and its board files (the rest of its answer is read elsewhere or not on the phone).
struct DProjectHome: Decodable { var intent: String; var boards: [String]
    enum CodingKeys: String, CodingKey { case intent, boards }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); intent = (try? c.decode(String.self, forKey: .intent)) ?? ""; boards = (try? c.decode([String].self, forKey: .boards)) ?? [] } }

extension DataClient {
    private typealias Island = Activity<IslandAttributes>

    private func watchIslands() {
        #if DEBUG && targetEnvironment(simulator)
        if let scenario = ProcessInfo.processInfo.environment["BP_ISLAND_SCENARIO"] {
            Task { await exerciseIsland(scenario) }
        }
        #endif
        if #available(iOS 17.2, *) {
            Task {
                for await token in Island.pushToStartTokenUpdates {
                    await registerIsland(token, kind: "start", hub: usingKey)
                }
            }
        }
        Task {
            for await activity in Island.activityUpdates { observeIsland(activity) }
        }
        for activity in Island.activities { observeIsland(activity) }
    }

    private func observeIsland(_ activity: Island) {
        guard islandObservers.insert(activity.id).inserted else { return }
        let key = activity.attributes.hub
        Task {
            for await data in activity.pushTokenUpdates {
                await registerIsland(data, kind: "activity", hub: key)
            }
        }
        Task {
            for await state in activity.activityStateUpdates {
                if state == .stale {
                    // it says it is stale; asked now, the hub may answer, and a quarter of an hour of silence takes it away
                    SurfaceCenter.shared.refresh()
                    Task { try? await Task.sleep(for: .seconds(900)); if activity.activityState == .stale { await activity.end(nil, dismissalPolicy: .immediate) } }
                }
                if state == .ended || state == .dismissed {
                    islandObservers.remove(activity.id)
                    if let token = activity.pushToken {
                        let hex = token.map { String(format: "%02x", $0) }.joined()
                        await islandRPC("device.drop", ["token": hex], hub: key)
                    }
                    return
                }
            }
        }
    }

    private func syncIslands() async {
        let key = usingKey
        guard !key.isEmpty, has("push") else { return }
        if #available(iOS 17.2, *), let token = Island.pushToStartToken {
            await registerIsland(token, kind: "start", hub: key)
        }
        for activity in Island.activities where activity.attributes.hub == key {
            if !AppSettings.shared.alerts {
                await activity.end(nil, dismissalPolicy: .immediate)
            } else if let data = activity.pushToken {
                await registerIsland(data, kind: "activity", hub: key)
            }
        }
    }

    private func registerIsland(_ token: Data, kind: String, hub: String) async {
        guard !hub.isEmpty else { return }
        let hex = token.map { String(format: "%02x", $0) }.joined()
        if !ActivityAuthorizationInfo().areActivitiesEnabled || !AppSettings.shared.alerts {
            await islandRPC("device.drop", ["token": hex], hub: hub)
            return
        }
        let installation = Self.installation
        await islandRPC("device.register", [
            "token": hex, "platform": "ios", "kind": kind, "hubKey": hub,
            "installation": installation, "env": APNsEnv.current(),
            "bundle": Bundle.main.bundleIdentifier ?? "", "name": UIDevice.current.name
        ], hub: hub)
    }

    // A push-to-start can wake the app without a foreground socket, including
    // for a paired hub other than the one currently displayed.
    @discardableResult private func islandRPC(_ method: String, _ params: [String: String], hub: String) async -> Bool {
        guard let link = links.first(where: { Pairing.key($0) == hub }) else { return false }
        if hub == usingKey, conn == .online, has("push") {
            return (try? await call(method, params, as: DEmpty.self)) != nil
        }
        guard let base = Pairing.socket(link), var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return false }
        c.queryItems = (c.queryItems ?? []) + [URLQueryItem(name: "data", value: "1"), URLQueryItem(name: "enc", value: "json")]
        guard let url = c.url else { return false }
        let socket = wsSession.webSocketTask(with: url)
        let timeout = Task {
            try? await Task.sleep(for: .seconds(8))
            if !Task.isCancelled { socket.cancel(with: .goingAway, reason: nil) }
        }
        defer { timeout.cancel(); socket.cancel(with: .normalClosure, reason: nil) }
        socket.resume()
        do {
            let message = try JSONSerialization.data(withJSONObject: ["id": 1, "m": method, "p": params] as [String: Any])
            _ = try await socket.receive()
            try await socket.send(.string(String(decoding: message, as: UTF8.self)))
            while true {
                let data: Data
                switch try await socket.receive() {
                case .data(let bytes): data = bytes
                case .string(let text): data = Data(text.utf8)
                @unknown default: return false
                }
                if let reply = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                   reply["t"] as? String == "reply", reply["id"] as? Int == 1 {
                    return reply["ok"] as? Bool == true
                }
            }
        } catch { return false } // syncIslands replays current tokens on reconnect.
    }
}

#if DEBUG && targetEnvironment(simulator)
extension DataClient {
    // ActivityKit itself renders the test on Simulator, including timers and links.
    fileprivate func exerciseIsland(_ scenario: String) async {
        for a in Activity<IslandAttributes>.activities { await a.end(nil, dismissalPolicy: .immediate) }
        try? await Task.sleep(for: .seconds(1))
        do {
            let s = IslandPreview.state(["approval": "needs", "end": "done"][scenario] ?? scenario)
            let a = try Island.request(attributes: IslandAttributes(hub: IslandPreview.hub), content: ActivityContent(state: scenario == "end" ? IslandPreview.state("single") : s, staleDate: nil))
            if scenario == "stale" { try? await Task.sleep(for: .seconds(1)); await a.update(ActivityContent(state: s, staleDate: .now.addingTimeInterval(-60))) }
            if scenario == "end" { try? await Task.sleep(for: .seconds(4)); await a.end(ActivityContent(state: s, staleDate: nil), dismissalPolicy: .after(.now.addingTimeInterval(120))) }
            if scenario == "voice" {
                await a.end(nil, dismissalPolicy: .immediate)
                _ = try Activity.request(attributes: VoiceAttributes(name: "Bub"), content: ActivityContent(state: .init(phase: "speaking", since: .now, words: IslandPreview.state("done").summary ?? ""), staleDate: nil))
            }
        } catch { print("Simulator Live Activity failed: \(error)") }
    }
}
#endif
