package dev.backplane.mobile

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import okhttp3.*
import okio.source
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

/** What asks for a picture. A hub with `blobs` serves the file at its own address: without `metaOnly` it also sends the whole file as text, ahead of everything else on the socket. */
internal fun pictureAsk(p: JSONObject, features: Set<String>): JSONObject = if ("blobs" in features) p.put("metaOnly", true) else p

/** A picture for a row: asked for once on each connection until it is there. When the connection goes, the ask under way is given up, so two never run at once. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun <T : Any> untilThere(online: Flow<Boolean>, ask: suspend () -> T?): Flow<T?> =
    online.distinctUntilChanged().transformLatest { if (it) emit(ask()) }.transformWhile { emit(it); it == null }

/** The answer's bytes, null when it is not a good one. Cancelling (the row is gone, the connection changed) ends the download. */
internal suspend fun Call.goodBytes(): ByteArray? = suspendCancellableCoroutine { k ->
    k.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: java.io.IOException) = k.resume(null)
        override fun onResponse(call: Call, response: Response) = k.resume(runCatching { response.use { if (it.isSuccessful) it.body?.bytes() else null } }.getOrNull())
    })
}

// The phone's whole link to a hub, docs/PHONE-DATA.md (data/1): one WebSocket of plain JSON, typed values, a disk cache that paints at launch,
// deltas for the lists and the open thread only. No engine, no bridge, no server-drawn views. (Same protocol as iOS's DataClient.swift.)
object DataClient {
    enum class Conn { OFFLINE, CONNECTING, ONLINE }
    private lateinit var app: Context
    internal val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val http: OkHttpClient by lazy { OkHttpClient.Builder().pingInterval(20, TimeUnit.SECONDS).readTimeout(0, TimeUnit.SECONDS).build() }

    var conn by mutableStateOf(Conn.OFFLINE); private set
    var failure by mutableStateOf(""); private set
    var needsRepair by mutableStateOf(false); private set
    var projects by mutableStateOf<List<DProject>>(emptyList()); private set
    var threads by mutableStateOf<List<DThread>>(emptyList()); private set
    var entries by mutableStateOf<Map<String, List<DEntry>>>(emptyMap()); private set
    // the open thread's reply as far as it is written (LiveParas.kt): never in `entries`, so never saved, found or read aloud
    private val live = LiveParas()
    private var paras by mutableStateOf<Pair<String, List<LivePara>>>("" to emptyList())
    private fun showParas() { paras = live.thread to live.rows }
    fun paras(id: String): List<LivePara> = paras.let { (thread, rows) -> if (thread == id) rows else emptyList() }
    /** Mailroom push cards marked read or unread on this phone (by entry id), shown at once; the hub keeps it (`push.ack`, `push.ack_all`) and says the same in the entries it sends next. */
    val pushAcks = mutableStateMapOf<String, Boolean>()
    fun pushAcked(e: DEntry): Boolean = pushAcks[e.id] ?: (e.push?.acked ?: false)
    fun pushAck(e: DEntry, acked: Boolean) { pushAcks[e.id] = acked; scope.launch { runCatching { call("push.ack", JSONObject().put("id", e.id).put("acked", acked)) } } }
    fun pushAckAll(thread: String, list: List<DEntry>) { list.forEach { if (it.push != null) pushAcks[it.id] = true }; scope.launch { runCatching { call("push.ack_all", JSONObject().put("thread", thread)) } } }
    var older by mutableStateOf<Map<String, String>>(emptyMap()); private set
    /** Threads whose last older page could not be read: Retry shows until it is pressed or the hub is back. */
    var olderFailed by mutableStateOf<Set<String>>(emptySet()); private set
    /** Threads an older page is being read for. */
    var olderLoading by mutableStateOf<Set<String>>(emptySet()); private set
    var listsLoaded by mutableStateOf(false); private set
    var features by mutableStateOf<Set<String>>(emptySet()); private set
    var notice by mutableStateOf(HubNotice()); private set   // hello `notice`, newer from /hub/status: the banner
    /** The designated home machine for Bub and shared state (docs/PHONE-DATA.md, The home). */
    var home by mutableStateOf<DHome?>(null); private set
    /** The bot's presence (feature `presence`): null from a hub that sends none, and the home's own line is drawn as before. */
    var presence by mutableStateOf<DPresence?>(null); private set
    /** The fleet bar (feature `fleet`): null for one machine or from a hub that sends none. */
    var fleet by mutableStateOf<DFleet?>(null); private set
    /** The second-machine prompt (feature `secondmachine`): a Needs-you item on the list; null when the hub has none to ask. */
    var secondMachinePrompt by mutableStateOf<DSecondMachinePrompt?>(null); private set
    /** A press on it is on its way: its buttons wait for the answer. */
    var secondMachineBusy by mutableStateOf(false); private set
    /** memories edited on two machines (feature `memconflicts`): Needs-you items, one per key; [memConflictBusy] the key whose press is on its way */
    var memConflicts by mutableStateOf<List<DMemConflict>>(emptyList()); private set
    var memConflictBusy by mutableStateOf(""); private set
    var memConflictError by mutableStateOf(""); private set
    private var memoryConflictUid = "uber"
    private var memoryConflictPushes = false
    private var memoryConflictRead = 0
    var star by mutableStateOf<DStarOffer?>(null); private set
    // the hub's restart in the connection strip (feature "restarting", RestartStrip.kt): what it said as it went, its crash note as we join
    var restarting by mutableStateOf<RestartNote?>(null); private set
    var hubBack by mutableStateOf<RestartNote?>(null); private set
    private var stripNow by mutableStateOf(0L)
    private var stripJob: Job? = null
    private val backShown = HashSet<Long>()
    /** the strip's words (the hub's English) in place of its usual look, or null */
    val restartText: String? get() = RestartStrip.text(restarting, hubBack, conn == Conn.ONLINE, stripNow)
    var telemetryNotice by mutableStateOf<DTelemetryNotice?>(null); private set   // the one-time telemetry notice (feature "telemetryNotice"): shown while the hub says so
    /** Hub notice when zero AI providers / accounts are configured or signed in (`hello.noProvider` / `info["provider.notice"]`) */
    var noProvider by mutableStateOf<DNoProvider?>(null); private set
    var openAccounts by mutableStateOf(false)
    var openSettings by mutableStateOf(false)
    /** Alerts not allowed yet (Android 13+): AlertsBanner offers them, with the reason, instead of the system asking at start. Not now hides it until the next launch. */
    var alertsAsk by mutableStateOf(false)
    var migrating by mutableStateOf<DMigrateCard?>(null); private set   // a 0.14 home coming across: hello `migrating`, then each `migrating` frame (DataMigrate.kt)
    var migrateOpen by mutableStateOf(false)   // the GitHub star suggestion (feature "star"): shown while the hub says so
    // the composer's own commands (hello.commands): the hub's table; none of them is ever a message
    data class Word(val word: String, val label: String, val desc: String)
    var commands by mutableStateOf<List<Word>>(emptyList()); private set
    data class Btw(val q: String, val a: String)
    var btw by mutableStateOf<Map<String, Btw>>(emptyMap()); private set
    data class SecretAsk(val name: String, val purpose: String)
    var secretAsks by mutableStateOf<Map<String, List<SecretAsk>>>(emptyMap()); private set
    /** every hub this phone is paired with (HubList); the first is the one in use */
    var links by mutableStateOf<List<String>>(emptyList()); private set
    /** the hub being used: the first of the paired ones, or the home hub while that one cannot be reached (failover) */
    val link: String? get() = if (onHome) homeLink ?: links.firstOrNull() else links.firstOrNull()
    /** the home hub (docs/pairing.md, Home hub): added by its offer, used while the hub in use cannot be reached */
    var homeKey by mutableStateOf(""); private set
    var onHome by mutableStateOf(false); private set
    private val homeLink: String? get() = if (homeKey.isEmpty()) null else links.firstOrNull { Pairing.key(it) == homeKey }
    /** the key of the hub connected to now */
    val usingKey get() = link?.let { Pairing.key(it) } ?: ""
    private var downSince = 0L
    private var probing = false
    private var homeWatch: Job? = null
    private val offersDone = HashSet<String>()
    private var offerBusy = false
    /** the pairing screen is open over a paired hub, to add another (Settings → Add a hub) */
    var adding by mutableStateOf(false)
    var pairingError by mutableStateOf(""); var pairingBusy by mutableStateOf(false)
    /** a pairing link that came from outside the app: nothing happens until the person says so */
    var askLink by mutableStateOf<String?>(null)
    /** photos and videos handed over by Android Share (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`): wait for the open thread's composer */
    val incomingImages = androidx.compose.runtime.mutableStateListOf<ByteArray>()
    val incomingVideos = androidx.compose.runtime.mutableStateListOf<android.net.Uri>()
    /** the names the paired hubs gave in their hellos, by hub key (HubNames.kt): a hub paired by address is called by its own name once it has answered */
    private var hubNames by mutableStateOf<Map<String, String>>(emptyMap())
    private fun keepHubNames(next: Map<String, String>) {
        if (next == hubNames) return
        hubNames = next
        prefs().edit().putString("hub.names", HubNames.encode(next)).apply()
    }
    fun hubLabel(key: String): String = HubNames.title(key, EnterpriseAuth.displayNameForKey(key), hubNames)
    /** what the hub in use is called: its own name once known, else its address */
    val hubName get() = link?.let { Pairing.key(it)?.let(::hubLabel) } ?: ""
    /** the hub in use by its address (its key): what tells one hub from another, and what the Hub screen shows as where it is reached */
    val hubAddr get() = link?.let { Pairing.key(it) } ?: ""

    private var ws: WebSocket? = null
    private var inflater: java.util.zip.Inflater? = null
    private lateinit var snapCache: SnapshotCache
    var hubEpoch by mutableStateOf(""); private set
    var shellSeq by mutableStateOf(0L); private set
    private var shellSyncedThisGen = false
    private val threadSeqs = HashMap<String, Long>()
    private val deletedThreads = HashSet<String>()
    var closedDeletedThread by mutableStateOf<String?>(null)
    var threadBuys by mutableStateOf<Map<String, Buy>>(emptyMap()); private set
    var activeRoute by mutableStateOf(ActiveRoute()); private set
    private val scrollAnchors = HashMap<String, ScrollAnchor>()
    private val loadedThreadsFromDisk = HashSet<String>()
    private var shellHashes = HashMap<String, String>()
    private var threadHashes = HashMap<String, Map<String, String>>()
    private var threadIds = HashMap<String, List<String>>()
    private var subEntriesById = HashMap<String, DEntry>()
    private var subEntryIds = emptyList<String>()
    private var gen = 0
    private var nextId = 1
    private val calls = ConcurrentHashMap<Int, CompletableDeferred<JSONObject>>()
    /** The calls whose reply is wanted as its text too ([callText]), and that text once it is here */
    private val texts = ConcurrentHashMap<Int, String>()
    private val heldSections = HeldReply()
    private var backoff = 250L
    private var listSub = 0; private var threadSub = 0
    private var open: String? = null
    private var openBot: Bot? = null // the bot whose chat is open, as last listed (a home move follows it)
    private var heard = 0L
    private var watchdog: Job? = null
    private var reconnect: Job? = null
    private var saveJob: Job? = null
    private var saveThreadJob: Job? = null
    private val dirtyThreads = LinkedHashSet<String>()
    @OptIn(ExperimentalCoroutinesApi::class)
    private val cacheIo = Dispatchers.IO.limitedParallelism(1)
    internal var coldStartMs: Long = 0L
    internal var wakeStartMs: Long = 0L
    private var firstCachedPaintLogged = false
    private var firstLocalActionLogged = false

    fun wakeLog(event: String, detail: String = "") {
        if (BuildConfig.DEBUG) {
            val suffix = if (detail.isEmpty()) "" else " $detail"
            android.util.Log.i("BPWAKE", "$event$suffix")
        }
    }
    fun markFirstCachedPaint(page: String, itemCount: Int) {
        if (!firstCachedPaintLogged && coldStartMs > 0L) {
            firstCachedPaintLogged = true
            val dt = android.os.SystemClock.elapsedRealtime() - coldStartMs
            wakeLog("first_cached_paint", "ms=$dt page=$page items=$itemCount conn=$conn")
        }
    }
    fun markFirstLocalAction(action: String) {
        if (!firstLocalActionLogged) {
            firstLocalActionLogged = true
            val base = if (wakeStartMs > 0L) wakeStartMs else coldStartMs
            val dt = if (base > 0L) android.os.SystemClock.elapsedRealtime() - base else 0L
            wakeLog("first_local_action", "ms=$dt action=$action conn=$conn")
        }
    }
    fun setActiveRoute(kind: String, threadId: String = "", homeTab: String = "") {
        val next = ActiveRoute(kind, threadId, homeTab)
        if (next == activeRoute) return
        activeRoute = next
        save()
    }
    fun scrollAnchor(threadId: String): ScrollAnchor? = scrollAnchors[threadId]
    fun updateScrollAnchor(threadId: String, entryId: String, offsetPx: Int, stick: Boolean) {
        val next = ScrollAnchor(entryId, offsetPx.coerceAtLeast(0), stick)
        if (scrollAnchors[threadId] == next) return
        scrollAnchors[threadId] = next
        save()
    }

    private var deferredPostFrame: (() -> Unit)? = null
    private var postFrameDone = false

    fun runPostFirstFrame() {
        if (postFrameDone) return
        postFrameDone = true
        deferredPostFrame?.invoke()
        deferredPostFrame = null
        if (link != null && conn == Conn.OFFLINE) connect()
        scope.launch {
            var copied: Boolean? = null
            val disk = withContext(Dispatchers.IO) { Outbox.readFile(outboxFile()) { copied = it } }
            outboxWritable = disk != null && copied != false
            outbox = outbox.restored(disk ?: Outbox(), forgottenBeforeRead)
            forgottenBeforeRead.clear()
            if (copied == true || outbox != disk) writeOutbox()
            outboxRead.complete(Unit)
            if (conn == Conn.ONLINE) flushOutbox(gen)
        }
        // while threads work the process stays (LiveService): their alerts reach this phone with the app off screen
        scope.launch { androidx.compose.runtime.snapshotFlow { threads.filter { it.state == "working" && !it.archived && !it.history }.map { if (streamer) "•••" else it.title } to foreground }.collect { (w, front) -> LiveService.sync(app, w, front) } }
    }

    fun init(ctx: Context) {
        if (this::app.isInitialized) return
        PhonePush.schedule(ctx)
        coldStartMs = android.os.SystemClock.elapsedRealtime()
        wakeStartMs = coldStartMs
        app = ctx.applicationContext
        val saved = JSONObject(prefs().getString("privacy.streamer", "{}") ?: "{}")
        choices = saved.keys().asSequence().associateWith { key ->
            val value = saved.getJSONObject(key)
            StreamerChoice(value.optBoolean("on"), value.optBoolean("pending"))
        }
        snapCache = SnapshotCache(app.filesDir)
        MeshDisk.dir = java.io.File(app.cacheDir, "models")
        links = HubList.decode(prefs().getString("links", null), prefs().getString("link", null))
        homeKey = prefs().getString("home", "") ?: ""
        hubNames = HubNames.decode(prefs().getString("hub.names", null))
        settledOpen = prefs().getStringSet("settled.open", emptySet())!!.toSet(); historyOpen = prefs().getBoolean("history.open", false)
        System.getenv("BACKPLANE_LINK")?.let { links = it.split(' ').filter(String::isNotBlank) }
        loadCache()
        // If there is no cached content, connect immediately; otherwise let frame 0 paint uncontended and connect on first post-frame tick.
        if (link != null && !listsLoaded) connect()
    }
    private fun prefs() = app.getSharedPreferences("data", Context.MODE_PRIVATE)

    // ---- pairing
    fun pair(text: String) {
        val inv = Pairing.invitation(text)
        if (inv != null) {
            if (pairingBusy) return
            pairingBusy = true; pairingError = Msg.android_connecting
            scope.launch {
                try {
                    val tries = inv.routes.ifEmpty { listOf(inv.origin) }
                    if (HubList.local(tries)) { pairingError = HubList.LOCAL; pairingBusy = false; return@launch }
                    val l = Pairing.exchange(inv, tries); pairingError = ""; adopt(l)
                }
                catch (e: Exception) { pairingError = e.message ?: Msg.android_hub_unreachable }
                pairingBusy = false
            }
            return
        }
        if (Pairing.bareCode(text)) { pairingError = Msg.android_pair_code_address; return }
        if (Pairing.malformedInvitation(text)) { pairingError = Msg.android_pair_link_partial; return }
        adopt(text.trim())
    }
    fun connectEnterpriseHub(link: String) {
        pairingError = ""
        adopt(link)
    }
    fun forgetEnterpriseHubs(baseUrl: String) {
        val origin = HubList.origin(baseUrl) ?: return
        val toForget = links.filter { Pairing.isRelayHub(it) && HubList.origin(it) == origin }.mapNotNull { Pairing.key(it) }.distinct()
        toForget.forEach { forgetHub(it) }
    }
    private fun save(next: List<String>) { links = next; prefs().edit().putString("links", HubList.encode(next)).remove("link").apply(); keepHubNames(HubNames.kept(hubNames, next.mapNotNull { Pairing.key(it) })) }
    private fun adopt(l: String) {
        if (Pairing.key(l) == null) { pairingError = Msg.android_pair_link_none; return }
        val changed = Pairing.key(link ?: "") != Pairing.key(l)
        save(HubList.adopt(links, l) { Pairing.key(it) }); needsRepair = false; adding = false; uberAfterPair = true
        if (changed) { reset(); loadCache() }
        connect()
    }
    /** Switch to another paired hub: it goes first, its disk cache paints at once, and the socket moves. */
    fun useHub(key: String) {
        if (Pairing.key(link ?: "") == key) return
        val next = HubList.use(links, key) { Pairing.key(it) }; if (next == links) return
        close(); leaveHome(); save(next); reset(); loadCache(); needsRepair = false; pairingError = ""; failure = ""; connect()
    }
    /** Forget one hub; when it was the one in use, the next paired hub is used (none left: the pairing screen). */
    fun forgetHub(key: String) {
        val current = Pairing.key(link ?: "") == key
        cacheFile(key).delete(); forgetBoxes(key)
        if (this::snapCache.isInitialized) snapCache.deleteHub(key)
        save(HubList.forget(links, key) { Pairing.key(it) })
        if (!outboxRead.isCompleted) forgottenBeforeRead.add(key)
        uploads.forget(key); sentPhotos.forget(key); keepOutbox(outbox.forget(key))
        if (key == homeKey) { setHome(""); if (onHome) { leaveHome(); close(); reset(); loadCache(); connect() } }
        if (!current) return
        close(); reset(); loadCache(); needsRepair = false; pairingError = ""
        if (link != null) connect() else { conn = Conn.OFFLINE; askLink = null; pairEpoch++ }
    }
    /** bumped by unpair(): the pairing screen starts again with empty fields */
    var pairEpoch by mutableStateOf(0); private set
    // forgets the hub and everything a pairing attempt left: a revoked mark, the last message, a pending question
    fun unpair() {
        if (!outboxRead.isCompleted) links.mapNotNullTo(forgottenBeforeRead) { Pairing.key(it) }
        for (l in links) { Pairing.key(l)?.let { cacheFile(it).delete(); forgetBoxes(it); if (this::snapCache.isInitialized) snapCache.deleteHub(it) } }
        legacyCacheFile().delete()
        if (this::snapCache.isInitialized) snapCache.clearAll()
        uploads.forget(null); sentPhotos.forget(null)
        setHome(""); leaveHome(); keepOutbox(Outbox()); links = emptyList(); adding = false; prefs().edit().remove("link").remove("links").apply(); keepHubNames(emptyMap()); reset(clearDisk = true); close(); conn = Conn.OFFLINE; needsRepair = false; pairingError = ""; askLink = null; pairEpoch++
    }
    private var sectionsJson: JSONArray? = null
    private var groupsToJson: JSONArray? = null
    private var sideTabsJson: JSONArray? = null
    private var machinesJson: JSONArray? = null
    private var homeJson: JSONObject? = null
    private var presenceJson: JSONObject? = null
    private var fleetJson: JSONObject? = null

    private fun reset(clearDisk: Boolean = false) {
        saveJob?.cancel(); saveThreadJob?.cancel()
        hubEpoch = ""; shellSeq = 0L; shellSyncedThisGen = false; threadSeqs.clear(); deletedThreads.clear(); closedDeletedThread = null
        threadBuys = emptyMap(); activeRoute = ActiveRoute(); scrollAnchors.clear(); loadedThreadsFromDisk.clear()
        shellHashes.clear(); threadHashes.clear(); threadIds.clear(); subEntriesById.clear(); subEntryIds = emptyList()
        secondMachinePrompt = null; secondMachineBusy = false; memConflicts = emptyList(); memConflictBusy = ""; memConflictError = ""
        Swarms.reset(); restarting = null; hubBack = null; notice = HubNotice(); star = null; telemetryNotice = null; noProvider = null; migrating = null; migrateOpen = false
        projects = emptyList(); threads = emptyList(); entries = emptyMap(); older = emptyMap(); olderFailed = emptySet(); olderUnknown.clear(); pageStarts.clear(); emptyPages.clear(); listsLoaded = false; open = null
        sections = emptyList(); groupsTo = emptyList(); sideTabs = emptyList(); sectionsJson = null; groupsToJson = null; sideTabsJson = null
        chips = emptyList(); machine = ""; machinesJson = null // another hub's machines
        homeJson = null; presenceJson = null; fleetJson = null; features = emptySet(); bots = emptyList(); rooms = emptyList()
        needsSoundTracker.reset()
        sheetHierarchy = SheetHierarchyState()
        home = null; presence = null; fleet = null
        if (clearDisk) link?.let { Pairing.key(it) }?.let { cacheFile(it).delete(); if (this::snapCache.isInitialized) snapCache.deleteHub(it) }
    }

    // ---- connection
    fun connect() {
        val l = link ?: return
        val base = Pairing.socket(l) ?: return
        close()
        val g = ++gen
        conn = Conn.CONNECTING
        pillKnown.clear()
        heard = System.currentTimeMillis(); strip()
        val url = base + (if (base.contains("?")) "&" else "?") + "data=1&enc=json&z=deflate"
        val rb = Request.Builder().url(url)
        Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
        val req = rb.build()
        val listener = object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) { scope.launch { if (g == gen) { heard = System.currentTimeMillis(); handle(text, g) } } }
            override fun onMessage(webSocket: WebSocket, bytes: okio.ByteString) { val b = bytes.toByteArray(); scope.launch { if (g == gen) { heard = System.currentTimeMillis(); handleBinary(b, g) } } }
            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) { scope.launch { lost(g, "closed") } }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                val st = response?.code ?: 0
                // the words a person reads in Settings: not the socket's ("failed to connect to /192.168.77.2 (port 3871) from /10.0.2.16")
                val why = when {
                    st != 0 -> Msg.android_fail_http(st.toString())
                    t is java.net.ConnectException || t is java.net.NoRouteToHostException -> Msg.android_fail_reach(hubAddr)
                    t is java.net.SocketTimeoutException -> Msg.android_fail_timeout(hubAddr)
                    t is java.net.UnknownHostException -> Msg.android_fail_dns(hubAddr)
                    else -> t.message ?: Msg.android_offline_word
                }
                scope.launch { if (g == gen && (st == 401 || st == 403)) needsRepair = true; lost(g, why) }
            }
        }
        // Create OkHttpClient / open socket off the main thread so cold-launch frame 0 never stalls on TLS/SSLContext init.
        scope.launch(Dispatchers.IO) {
            val socket = http.newWebSocket(req, listener)
            withContext(Dispatchers.Main.immediate) {
                if (g == gen) ws = socket else socket.cancel()
            }
        }
        watchdog = scope.launch { while (isActive) { delay(10_000); if (g != gen) return@launch; if (System.currentTimeMillis() - heard > 40_000) { lost(g, "silent"); return@launch } } }
    }
    private fun close() {
        streamerSending = false
        gen++
        olderRequests.values.toList().forEach { it.cancel() }
        olderRequests.clear()
        watchdog?.cancel(); reconnect?.cancel()
        ws?.cancel(); ws = null; DataVoice.down()
        inflater?.end(); inflater = null
        calls.values.forEach { it.completeExceptionally(Exception(Msg.android_offline_cap)) }; calls.clear(); texts.clear()
        listSub = 0; threadSub = 0
        live.clear(); showParas()
    }
    private fun handleBinary(bytes: ByteArray, g: Int) {
        val inf = inflater
        if (inf == null) {
            if (PlotStore.isPlot(bytes)) plots.receive(bytes)
            return
        }
        val raw = try {
            inf.setInput(bytes)
            val out = java.io.ByteArrayOutputStream(minOf(bytes.size * 3, 16 shl 20))
            val buf = ByteArray(16384)
            while (true) {
                val n = inf.inflate(buf)
                if (n > 0) {
                    if (out.size() + n > (16 shl 20)) throw IllegalStateException("inflated frame exceeds 16 MiB")
                    out.write(buf, 0, n)
                } else {
                    if (inf.needsDictionary()) throw IllegalStateException("unexpected deflate dictionary")
                    if (inf.finished() || inf.needsInput()) break
                }
            }
            out.toByteArray()
        } catch (e: Exception) {
            lost(g, "deflate")
            return
        }
        if (PlotStore.isPlot(raw)) plots.receive(raw)
        else handle(String(raw, Charsets.UTF_8), g)
    }
    private var lastLookKey = ""
    private var lastLookAt = 0L
    private var lookBeatJob: Job? = null

    fun sendDeskLook(force: Boolean = false) {
        if (conn != Conn.ONLINE || !has("look")) return
        val thread = open ?: ""
        val focused = foreground
        val key = "${if (focused) "1" else "0"} $thread"
        val now = System.currentTimeMillis()
        if (!force && lastLookKey == key && (!focused || now < lastLookAt + 60_000L)) return
        lastLookKey = key; lastLookAt = now
        scope.launch { runCatching { call("desk.look", JSONObject().put("thread", thread).put("focused", focused)) } }
    }
    private fun startLookBeat() {
        lookBeatJob?.cancel()
        lookBeatJob = scope.launch {
            while (isActive) {
                delay(60_000L)
                if (!foreground || conn != Conn.ONLINE) return@launch
                sendDeskLook(force = false)
            }
        }
    }
    fun foreground() {
        wakeStartMs = android.os.SystemClock.elapsedRealtime()
        val silentMs = System.currentTimeMillis() - heard
        wakeLog("foreground", "conn=$conn silent_ms=$silentMs")
        // Do not tear down a WebSocket that init() just opened, or start a second connect before frame-0 post-frame finishes.
        if (!postFrameDone && listsLoaded) return
        if (conn == Conn.CONNECTING && silentMs < 5_000L) return
        if (link != null && (conn != Conn.ONLINE || silentMs > 15_000L && !DataVoice.dictating)) {
            connect()
        } else if (link != null) {
            sendDeskLook(force = false); startLookBeat()
            val g = gen
            scope.launch {
                // Fast liveness probe: detect silently suspended NAT/Tailscale sockets within 2.5s instead of waiting 40s for watchdog.
                val asked = async {
                    runCatching {
                        when {
                            has("look") -> call("desk.look", JSONObject().put("thread", open ?: "").put("focused", true))
                            has("push") -> call("push.state")
                            else -> null
                        }
                    }.isSuccess
                }
                val alive = ComeBack.answers({ ms -> withTimeoutOrNull(ms) { asked.join() } }, { asked.isCompleted }, { DataVoice.dictating }) && asked.await()
                asked.cancel()
                if (!alive && g == gen && conn == Conn.ONLINE) {
                    wakeLog("foreground_probe_timeout", "reconnecting")
                    connect()
                    return@launch
                }
                syncPush(); loadMemConflicts()
            }
        }
    }
    fun background() {
        foreground = false
        lookBeatJob?.cancel(); lookBeatJob = null
        sendDeskLook(force = false)
        flushCacheNow()
    }
    private fun lost(g: Int, why: String) {
        if (g != gen) return
        failure = why; close(); conn = Conn.OFFLINE; strip()
        lastLookKey = ""; lookBeatJob?.cancel(); lookBeatJob = null
        if (downSince == 0L) downSince = System.currentTimeMillis()
        if (onHome && needsRepair) { needsRepair = false; leaveHome(); reset(); loadCache(); connect(); return }   // the home refused this phone: back to the hub chosen
        if (link == null || needsRepair) return
        failover()
        val w = backoff; backoff = minOf(backoff * 2, 4000)
        reconnect = scope.launch { delay(w); connect() }
    }

    private fun handle(text: String, g: Int) {
        val o = runCatching { JSONObject(text) }.getOrNull() ?: return
        when (o.optString("t")) {
            "hello" -> {
                if (!o.optString("proto").startsWith("data/")) { failure = Msg.android_proto_old; lost(g, failure); return }
                inflater?.end()
                inflater = if (o.optString("z") == "deflate") java.util.zip.Inflater(true) else null
                val newEpoch = o.optString("epoch", "")
                if (SnapshotCache.isEpochChanged(hubEpoch, newEpoch)) {
                    wakeLog("epoch_mismatch", "old=$hubEpoch new=$newEpoch")
                    shellSeq = 0L; threadSeqs.clear(); shellHashes.clear(); threadHashes.clear()
                }
                if (newEpoch.isNotEmpty()) hubEpoch = newEpoch
                shellSyncedThisGen = false
                deletedThreads.clear()
                features = o.optJSONArray("features")?.let { a -> (0 until a.length()).map { a.getString(it) }.toSet() } ?: emptySet()
                keepHubNames(HubNames.heard(hubNames, hubKey(), o.opt("name") as? String))
                memoryConflictUid = "uber"
                memoryConflictPushes = false
                memConflicts = emptyList()
                acceptMemoryConflicts(o)
                memConflictBusy = ""
                memConflictError = ""
                homeJson = o.optJSONObject("home"); home = parseHome(homeJson)
                presenceJson = o.optJSONObject("presence"); presence = parsePresence(presenceJson)
                fleetJson = o.optJSONObject("fleet"); fleet = parseFleet(fleetJson)
                secondMachinePrompt = parseSecondMachinePrompt(o.optJSONObject("secondMachinePrompt")); secondMachineBusy = false
                notice = HubRescue.notice(o.optJSONObject("notice"))
                heardMigrating(o.optJSONObject("migrating"))
                commands = o.optJSONArray("commands")?.let { a -> (0 until a.length()).map { val w = a.getJSONObject(it); Word(w.optString("word"), w.optString("label"), w.optString("desc")) } } ?: emptyList()
                conn = Conn.ONLINE; hubLine.back(); uploads.wake(); olderFailed = emptySet(); failure = ""; backoff = 250; plots.reset(); sheetHierarchy = SheetHierarchyState(); DataVoice.connected()
                restarting = null; heardBack(o.optString("hubBack"))
                if (!onHome) downSince = 0L
                val wsMs = if (wakeStartMs > 0L) android.os.SystemClock.elapsedRealtime() - wakeStartMs else 0L
                wakeLog("ws_connected", "ms=$wsMs epoch=$hubEpoch hello_seq=${o.optLong("seq", 0L)} shell_seq=$shellSeq open=${open ?: ""}")
                scope.launch { synchronise(g) }
                scope.launch { Clones.reconcile() }   // a clone followed across the reconnect: its pushes meanwhile were missed
                heardOffer(o.optString("hubOffer"))
                heardFavorites(o.optJSONArray("favoriteModels"))
                noProvider = DNoProvider.of(o.opt("noProvider"))
                heardStreamer(o.opt("streamer") as? Boolean)
                if (o.has("notifySound")) notifySoundEnabled = o.optBoolean("notifySound", true)
                if (o.has("notifySoundVolume")) notifySoundVolume = o.optInt("notifySoundVolume", 100).coerceIn(0, 100)
                needsSoundTracker.reset()
            }
            "reply" -> {
                val id = o.optInt("id", -1); val d = calls.remove(id) ?: return
                if (texts.containsKey(id)) texts[id] = text
                if (o.optBoolean("ok")) d.complete(o.optJSONObject("result") ?: JSONObject())
                else { val e = o.opt("error"); d.completeExceptionally(Refused(if (e is JSONObject) e.optString("message", e.optString("code")) else e?.toString() ?: Msg.android_hub_refused, o.optString("errorCode"))) }
            }
            "streamer" -> heardStreamer(o.opt("on") as? Boolean)
            "d" -> push(o)
            "voice" -> DataVoice.frame(o)
            "plot" -> scope.launch(Dispatchers.Main) { plots.receiveJSON(o) } // why a view has nothing to show (plots themselves are binary)
            // a schematic's sheets (kicad/watch.rs `sheets`): the newest tree only (`gen` only grows per hub boot, scoped by root and empty slot)
            "sheets" -> {
                val slot = o.optString("slot")
                val root = o.optString("root")
                val genStr = o.optString("gen")
                val rows = o.optString("rows")
                val boxes = o.optString("boxes")
                val refs = o.optString("refs")
                scope.launch(Dispatchers.Main) {
                    sheetHierarchy = sheetHierarchy.receive(slot, root, genStr, rows, boxes, refs)
                }
            }
            "star" -> { star = DStarOffer.of(o.optJSONObject("offer")) }
            "hub.restarting" -> { o.optString("text").takeIf { it.isNotEmpty() }?.let { restarting = RestartNote(it, System.currentTimeMillis()); strip() } }
            "telemetry.notice" -> { telemetryNotice = DTelemetryNotice.of(o.optJSONObject("notice")) }
            "migrating" -> heardMigrating(o)
            "info" -> o.optJSONObject("info")?.let { info ->
                browserPanes.forEach { it.receive(info) }
                if (info.has("hub.offer")) heardOffer(info.optString("hub.offer"))
                if (info.has("hub.notice")) heardNotice(HubRescue.noticeInfo(info.optString("hub.notice")))
                if (info.has("hub.back")) heardBack(info.optString("hub.back"))
                if (info.has("provider.notice")) noProvider = DNoProvider.of(info.opt("provider.notice"))
                heardMgmt(info)
            }
            "shot" -> browserPanes.forEach { if (it.owner == o.optString("bot")) it.refresh() }
        }
    }

    /** a hub back from a crash: its note once per note (its `at`), for a few seconds */
    private fun heardBack(raw: String) {
        val (at, text) = RestartStrip.back(raw) ?: return strip()
        if (backShown.add(at)) hubBack = RestartNote(text, System.currentTimeMillis())
        strip()
    }
    /** the strip read now, and again at its next deadline: one delayed post, no loop */
    private fun strip() {
        val now = System.currentTimeMillis(); stripNow = now; stripJob?.cancel()
        stripJob = RestartStrip.next(restarting, hubBack, conn == Conn.ONLINE, now)?.let { at -> scope.launch { delay(at - now); strip() } }
    }

    // ---- the home hub (docs/pairing.md, Home hub): its offer, carried out with no dialog, and failing over to it
    private fun setHome(k: String) { homeKey = k; prefs().edit().putString("home", k).apply() }
    private fun leaveHome() { onHome = false; homeWatch?.cancel(); homeWatch = null; downSince = 0L }
    private fun log(what: String, text: String) { if (BuildConfig.DEBUG) android.util.Log.i("BPPAIR", "$what $text") }
    private fun heardOffer(text: String) {
        if (onHome || offerBusy) return
        val o = HubList.offer(text) ?: return
        val plan = HubList.plan(text, links, link?.let { Pairing.token(it) }, offersDone) { Pairing.key(it) }
        log("offer", "${o.url} ${plan::class.simpleName}")   // never the plan itself: Same holds the token
        when (plan) {
            is HubList.Plan.None -> {}
            is HubList.Plan.Known -> { if (o.why == "home") setHome(plan.key); offerDone(o.id, true) }
            is HubList.Plan.Same -> { offerBusy = true; scope.launch { tryOffer(o, plan.key) { takes(plan.link); plan.link } } }
            is HubList.Plan.Take -> { offerBusy = true; scope.launch { tryOffer(o, plan.key) {
                val l = call("hub.offer.take", JSONObject().put("id", o.id)).optString("link")
                val inv = Pairing.invitation(l) ?: throw Exception("not a pairing link")
                Pairing.exchange(inv, inv.routes.ifEmpty { listOf(inv.origin) })
            } } }
        }
    }
    /** a few tries with a longer wait each time; the hub added second (the one in use stays), the home when the offer says so, then hub.offer.done */
    private suspend fun tryOffer(o: HubList.Offer, k: String, get: suspend () -> String) {
        try {
            for (n in 0 until 3) {
                if (n > 0) delay(2000L shl n)
                try {
                    val l = get()
                    save(HubList.added(links, l) { Pairing.key(it) })
                    if (o.why == "home") setHome(Pairing.key(l) ?: k)
                    log("added", o.url); offerDone(o.id, true); return
                } catch (e: CancellationException) { throw e } catch (e: Exception) { log("offer-retry", e.message ?: "") }
            }
            offerDone(o.id, false)
        } finally { offerBusy = false }
    }
    private fun offerDone(id: String, ok: Boolean) { offersDone += id; scope.launch { runCatching { call("hub.offer.done", JSONObject().put("id", id).put("ok", ok)) } } }
    private val probe: OkHttpClient by lazy { OkHttpClient.Builder().callTimeout(6, TimeUnit.SECONDS).build() }
    /** the same device token at the offered hub: kept only once that hub takes it */
    private suspend fun takes(l: String) = withContext(Dispatchers.IO) {
        val r = probe.newCall(Request.Builder().url(Pairing.http(l, "/client/capabilities", token = false) ?: throw Exception("no address")).header("Authorization", "Bearer " + (Pairing.token(l) ?: "")).header("X-Backplane-Client", "native").build()).execute()
        r.use { if (it.code != 200) throw Exception("HTTP ${it.code}") }
    }
    /** whether a hub answers at all (/hello needs no credential on local/tailnet; Enterprise relay requires Bearer) */
    private suspend fun answers(l: String) = withContext(Dispatchers.IO) {
        runCatching {
            val u = Pairing.http(l, "/hello", token = false) ?: return@runCatching false
            val rb = Request.Builder().url(u)
            if (Pairing.isRelayHub(l)) Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
            probe.newCall(rb.build()).execute().use { it.code == 200 }
        }.getOrDefault(false)
    }
    /** the hub in use has not answered for a while: the home, when it answers (HubList.onHome decides) */
    private fun failover() {
        if (onHome || probing || downSince == 0L) return
        val home = homeLink ?: return; val main = links.firstOrNull()?.let { Pairing.key(it) } ?: return
        val outage = downSince
        val down = System.currentTimeMillis() - outage
        if (!HubList.onHome(main, homeKey, false, down, true, false)) return
        probing = true
        scope.launch {
            try {
                val up = answers(home)
                if (downSince != outage || homeLink != home || links.firstOrNull()?.let { Pairing.key(it) } != main) return@launch
                if (onHome || !HubList.onHome(main, homeKey, false, down, up, false)) return@launch
                log("home", homeKey)
                close(); onHome = true; reset(); loadCache(); connect()
                homeWatch = scope.launch {
                    while (isActive) {
                        delay(10_000)
                        if (!onHome) return@launch
                        val m = links.firstOrNull() ?: return@launch
                        val recovered = answers(m)
                        if (!isActive || !onHome || homeLink != home || links.firstOrNull() != m) return@launch
                        if (!HubList.onHome(Pairing.key(m) ?: "", homeKey, true, 0, true, recovered)) { log("back", Pairing.key(m) ?: ""); close(); leaveHome(); reset(); loadCache(); connect(); return@launch }
                    }
                }
            } finally { probing = false }
        }
    }
    /** a tapped alert from another hub on the list (its url in `hub`): that hub first, then what it links to */
    fun openHub(hub: String) {
        val k = (links.mapNotNull { Pairing.key(it) }.firstOrNull { it == hub } ?: Pairing.key(hub))?.takeIf { it.isNotEmpty() && it != usingKey } ?: return
        if (links.none { Pairing.key(it) == k }) return
        if (k == homeKey && links.firstOrNull()?.let { Pairing.key(it) } != k) { if (!onHome) { close(); onHome = true; reset(); loadCache(); connect() } } else useHub(k)
    }

    /** the hub answered ok:false: it said no (any other failure of a call is the socket's) */
    class Refused(message: String, val code: String = "") : Exception(message)
    suspend fun call(m: String, p: JSONObject = JSONObject()): JSONObject = call(nextId++, m, p)
    private suspend fun call(id: Int, m: String, p: JSONObject): JSONObject {
        val w = ws
        if (conn == Conn.OFFLINE || w == null) throw Exception(Msg.android_offline_cap)
        val d = CompletableDeferred<JSONObject>(); calls[id] = d
        w.send(JSONObject().put("id", id).put("m", m).put("p", p).toString())
        return try { withTimeout(ComeBack.callWaitMs(m, p.optString("page"))) { d.await() } } catch (e: TimeoutCancellationException) { calls.remove(id); throw Exception(Msg.android_hub_noanswer) }
    }
    /** [call], and the result's own text as the hub wrote it (null when the frame has another form). */
    private suspend fun callText(m: String, p: JSONObject): Pair<JSONObject, String?> {
        val id = nextId++; texts[id] = ""
        try { val r = call(id, m, p); return r to texts[id]?.let { BytePatch.result(it, id) } } finally { texts.remove(id) }
    }
    /** [call] for an answer read again and again: the hub may send what changed in the one [held] has. Main thread. */
    suspend fun callHeld(held: HeldReply, m: String, p: JSONObject): JSONObject = held.read { have -> callText(m, p.put("have", have)) }

    // ---- sync
    private fun handleDeletedActiveThread(id: String) {
        if (open == id) open = null
        live.leave(id); showParas()
        val s = threadSub; threadSub = 0
        if (s != 0 && conn == Conn.ONLINE) scope.launch { runCatching { call("unsubscribe", JSONObject().put("sub", s)) } }
        forgetThread(id)
        threadBuys = threadBuys - id
        if (activeRoute.threadId == id) activeRoute = ActiveRoute("home", "", activeRoute.homeTab)
        closedDeletedThread = id
    }

    private suspend fun synchronise(g: Int) {
        val syncT0 = android.os.SystemClock.elapsedRealtime()
        try {
            val activeTid = open
            if (has("shell") && machine.isEmpty()) {
                if (sectionsOpen.isEmpty()) sectionsOpen = prefs().getStringSet("sections.open", emptySet())?.toSet() ?: emptySet()
                // Pipeline shell.sync AND the active thread's thread.open concurrently in 1 RTT!
                coroutineScope {
                    launch { syncShell(g, syncT0) }
                    if (activeTid != null && activeTid !in deletedThreads) {
                        launch {
                            if (has("open")) openThreadBundled(activeTid, g)
                            else { subscribeThread(activeTid, g); refreshThread(activeTid) }
                        }
                    }
                }
                if (g != gen) return
                // Secondary/non-critical syncs run in background without blocking first catch-up.
                scope.launch {
                    if (g != gen) return@launch
                    coroutineScope {
                        launch { runCatching { if (has("bots")) loadBots() } }
                        launch { runCatching { loadLocks() } }
                        launch { runCatching { loadStar() } }
                        launch { runCatching { loadTelemetryNotice() } }
                        launch { loadHistory() }
                        launch { Swarms.load() }
                        launch { syncPush() }
                        launch { loadMemConflicts() }
                    }
                }
            } else {
                listSub = call("subscribe", JSONObject().put("topic", "lists")).optInt("sub")
                if (g != gen) return
                coroutineScope {
                    launch { loadProjects(g) }
                    launch { loadThreads(g) }
                    if (activeTid != null && activeTid !in deletedThreads) {
                        launch { if (has("open")) openThreadBundled(activeTid, g) else { subscribeThread(activeTid, g); refreshThread(activeTid) } }
                    }
                }
                if (g != gen) return
                scope.launch {
                    if (g != gen) return@launch
                    coroutineScope {
                        launch { runCatching { if (has("bots")) loadBots() } }
                        launch { runCatching { loadLocks() } }
                        launch { runCatching { loadStar() } }
                        launch { runCatching { loadTelemetryNotice() } }
                        launch { loadHistory() }
                        launch { Swarms.load() }
                        launch { loadSections() }
                        launch { syncPush() }
                        launch { loadMemConflicts() }
                    }
                }
            }
            sendDeskLook(force = true)
            if (foreground) startLookBeat()
            subOpen?.let { (t, k) -> subSub = 0; runCatching { readSub(t, k, g) } }
            flushStarts()
            flushOutbox(g)
        } catch (e: Exception) { if (g == gen) failure = e.message ?: "" }
    }

    private suspend fun syncShell(g: Int, syncT0: Long) {
        val have = JSONObject().also { h ->
            shellHashes.forEach { (k, v) ->
                if ((k == "@sections" && sections.isEmpty()) || (k.startsWith("p:") && projects.isEmpty())) return@forEach
                h.put(k, v)
            }
        }
        val params = JSONObject().put("have", have).put("settled", 25).put("open", openArr())
        val canSeq = shellSeq > 0L && hubEpoch.isNotEmpty() && (projects.isNotEmpty() || sections.isNotEmpty())
        if (canSeq) {
            params.put("sinceSeq", shellSeq).put("epoch", hubEpoch)
        }
        val r = call("shell.sync", params)
        if (g != gen) return
        listSub = r.optInt("sub")
        val prevShellSeq = shellSeq
        r.optLong("seq", 0L).takeIf { it > shellSeq }?.let { shellSeq = it }
        shellSyncedThisGen = true
        val unchanged = r.optBoolean("unchanged", false)
        if (!unchanged) {
            val removed = r.optJSONArray("removed")?.let { a -> (0 until a.length()).map { a.optString(it) }.toSet() } ?: emptySet()
            val removedThreads = r.optJSONArray("removedThreads")?.let { a -> (0 until a.length()).map { a.optString(it) }.toSet() } ?: emptySet()
            val gotProjs = parseProjects(r.optJSONArray("projects"))
            val changedPids = gotProjs.map { it.id }.toSet()
            val prevThreads = threads
            if (removed.isNotEmpty() || changedPids.isNotEmpty()) {
                projects = (projects.filter { it.id !in removed && it.id !in changedPids } + gotProjs).sortedByDescending { it.updatedAt }
                val gotThreads = parseThreads(r.optJSONArray("threads"))
                // Only treat explicit removedThreads or threads in a removed project as deleted (never infer deletion from settled window truncation).
                for (old in prevThreads) {
                    if (old.id in removedThreads || old.project in removed) {
                        deletedThreads.add(old.id)
                    }
                }
                threads = (threads.filter { it.project !in removed && it.project !in changedPids && it.id !in removedThreads } + gotThreads).sortedByDescending { it.updatedAt }
            } else if (r.has("threads") || removedThreads.isNotEmpty()) {
                val gotThreads = parseThreads(r.optJSONArray("threads"))
                val byId = threads.associateBy { it.id }.toMutableMap()
                for (rid in removedThreads) { byId.remove(rid); deletedThreads.add(rid) }
                for (t in gotThreads) byId[t.id] = t
                threads = byId.values.sortedByDescending { it.updatedAt }
            }
            if (removedThreads.isNotEmpty()) deletedThreads.addAll(removedThreads)
            if (machine.isEmpty()) r.optJSONObject("sections")?.let { s -> // (not when a machine was picked meanwhile)
                sectionsJson = s.optJSONArray("sections")
                groupsToJson = s.optJSONArray("groupsTo")
                sideTabsJson = s.optJSONArray("tabs") ?: s.optJSONArray("sideTabs")
                sections = DSection.list(sectionsJson)
                observeNeedsSound(sections)
                groupsTo = DSection.groups(groupsToJson)
                sideTabs = DSideTab.list(sideTabsJson)
                chipsOf(s)
            } ?: r.optJSONArray("sections")?.let { a ->
                sectionsJson = a
                sections = DSection.list(a)
                observeNeedsSound(sections)
            }
            if (machine.isEmpty()) r.optJSONObject("h")?.let { h ->
                val next = HashMap<String, String>()
                h.keys().forEach { k -> next[k] = h.optString(k) }
                shellHashes = next
            }
            listsLoaded = true; save()
            // Reconcile active thread if shell.sync revealed it was deleted while offline.
            val gone = deletedThreads.filter { it != open && it in entries }
            open?.let { activeId -> if (activeId in deletedThreads) handleDeletedActiveThread(activeId) }
            gone.forEach(::forgetThread)
        } else {
            listsLoaded = true
            if (shellSeq > prevShellSeq) save()
        }
        val catchupMs = if (wakeStartMs > 0L) android.os.SystemClock.elapsedRealtime() - wakeStartMs else android.os.SystemClock.elapsedRealtime() - syncT0
        wakeLog("catchup_done", "scope=shell ms=$catchupMs mode=${if (unchanged) "sinceSeq" else if (canSeq) "delta" else "have"} unchanged=$unchanged seq=$shellSeq")
    }
    suspend fun refresh() { if (conn == Conn.ONLINE) { val g = gen; runCatching { loadProjects(g); loadThreads(g); loadLocks(); loadHistory(); Swarms.load(); loadSections() } } }
    // ---- the sidebar's sections (feature sections, docs/ALWAYS-ON.md section 8): Needs you, Pinned, Active, the groups, Quiet, as the hub presents them
    var sections by mutableStateOf<List<DSection>>(emptyList()); private set
    private var choices by mutableStateOf<Map<String, StreamerChoice>>(emptyMap())
    private val choice get() = choices[usingKey] ?: StreamerChoice()
    val streamer get() = choice.on
    private var streamerSending = false
    private val masks = mutableStateMapOf<String, StreamerMask>()

    fun display(text: String): String {
        if (text.isEmpty() || !streamer) return text
        var result = masks[usingKey]?.shown(text) ?: "•••"
        for (asks in secretAsks.values) for (ask in asks) {
            if (ask.name.isNotEmpty()) result = result.replace(ask.name, "•••", ignoreCase = true)
        }
        return result
    }

    suspend fun loadStreamerNames() {
        if (!streamer) return
        val key = usingKey
        if (key.isEmpty()) return
        val slot = "streamer.ids.$key"
        if (key !in masks) prefs().getString(slot, null)?.let { raw ->
            runCatching { streamerInventory(JSONObject(raw)) }.getOrNull()?.let { masks[key] = it }
        }
        if (conn != Conn.ONLINE) return
        val ids = runCatching { call("privacy.ids") }.getOrNull() ?: return
        if (key != usingKey) return
        val mask = runCatching { streamerInventory(ids) }.getOrNull() ?: return
        prefs().edit().putString(slot, ids.toString()).apply()
        masks[key] = mask
    }

    private fun saveStreamer(next: StreamerChoice) {
        if (next.on && !streamer) {
            (app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager).cancelAll()
        }
        choices = choices + (usingKey to next)
        prefs().edit().putString("privacy.streamer", JSONObject().apply {
            choices.forEach { (key, value) ->
                put(key, JSONObject().put("on", value.on).put("pending", value.pending))
            }
        }.toString()).apply()
    }

    fun setStreamer(on: Boolean) {
        saveStreamer(choice.choose(on))
        flushStreamer()
    }

    private fun heardStreamer(value: Boolean?) {
        if (value == null) return
        saveStreamer(choice.receive(value))
        flushStreamer()
    }

    private fun flushStreamer() {
        if (streamerSending || !choice.pending || conn != Conn.ONLINE || !has("streamer")) return
        val g = gen
        val key = usingKey
        val value = streamer
        streamerSending = true
        scope.launch {
            val ok = runCatching { call("streamer.set", JSONObject().put("on", value)) }.isSuccess
            if (g != gen || key != usingKey) return@launch
            streamerSending = false
            if (ok) {
                saveStreamer(choice.acknowledged(value))
                flushStreamer()
            }
        }
    }

    var notifySoundEnabled = true
    var notifySoundVolume by mutableStateOf(100)
    fun playTestSound() { NotifySound.play(app, force = true, volume = notifySoundVolume) }
    private val needsSoundTracker = NeedsSoundTracker()
    private fun observeNeedsSound(list: List<DSection>) {
        val ids = list.filter { it.id == "needs" }.flatMap { s -> s.rows.map { it.id } }
        if (needsSoundTracker.observe(ids, notifySoundEnabled && notifySoundVolume > 0)) {
            NotifySound.play(app, volume = notifySoundVolume)
        }
    }
    var groupsTo by mutableStateOf<List<Pair<String, String>>>(emptyList()); private set
    var sideTabs by mutableStateOf<List<DSideTab>>(emptyList()); private set
    var sectionsOpen by mutableStateOf<Set<String>>(emptySet()); private set
    private fun openArr() = org.json.JSONArray().also { a -> sectionsOpen.forEach { a.put(it) } }
    suspend fun loadSections() {
        if (!has("sections")) return
        if (sectionsOpen.isEmpty()) sectionsOpen = prefs().getStringSet("sections.open", emptySet())?.toSet() ?: emptySet()
        val asked = machine
        // (on this thread to the end, as the whole reply always was: an older answer never overtakes a newer one)
        val r = runCatching { callHeld(heldSections, "sidebar.sections", machineQ(JSONObject().put("open", openArr()))) }.getOrNull() ?: return
        if (asked != machine) return // another machine was picked meanwhile: its own read is on the way
        chipsOf(r)
        sectionsJson = r.optJSONArray("sections"); groupsToJson = r.optJSONArray("groupsTo")
        sideTabsJson = r.optJSONArray("tabs") ?: r.optJSONArray("sideTabs")
        sections = DSection.list(sectionsJson); groupsTo = DSection.groups(groupsToJson)
        observeNeedsSound(sections)
        sideTabs = DSideTab.list(sideTabsJson)
        save()
    }
    fun toggleSection(t: String) { sectionsOpen = if (t in sectionsOpen) sectionsOpen - t else sectionsOpen + t; prefs().edit().putStringSet("sections.open", sectionsOpen).apply(); scope.launch { loadSections() } }
    fun sidebarAct(action: String, value: String) { scope.launch { runCatching { call("sidebar.act", JSONObject().put("action", action).put("value", value)) }; loadSections() } }
    /** Why a press did nothing, as the note over the screen (`say`): `failure` is drawn only while offline, so a refusal put there was never seen. */
    private fun refused(e: Exception) { if (e is kotlinx.coroutines.CancellationException) throw e; say(why(e)) }
    private fun why(e: Exception) = if (conn == Conn.ONLINE) e.message ?: "" else Msg.android_link_offline
    /** [sidebarAct] for a press in a row's menu, on its buttons or by a swipe: a refusal is shown. */
    fun rowAct(action: String, value: String) { scope.launch {
        try { call("sidebar.act", JSONObject().put("action", action).put("value", value)); if (action == "mark-all-read") syncPush() }
        catch (e: Exception) { refused(e) }
        loadSections()
    } }
    /** Snooze or wake a thread row using the hub's own `snooze[].value` (`<id>|1h|tomorrow|1w`) or `wake` (`<id>|off`). */
    fun snoozeRow(value: String) { if (value.isNotEmpty()) rowAct("row-snooze", value) }
    /** Record a project visit on the hub so the Recent bench order follows this phone too. */
    fun visitProject(key: String) { if (key.isNotEmpty()) sidebarAct("project-page", key) }
    /** A section row's menu item for a thread of this hub (the hub's `menu`: pin, unpin, settle, unsettle, archive): `thread.act`, then the sections as the hub has them now. */
    fun sectionThreadAct(tid: String, action: String) { scope.launch { try { call("thread.act", JSONObject().put("thread", tid).put("action", action)).optJSONObject("thread")?.let { upsert(parseThread(it)) } } catch (e: Exception) { refused(e) }; loadSections() } }
    suspend fun projectPage(key: String, done: Boolean, older: Boolean = false): List<DSection>? {
        if (!has("sections")) return null
        val open = openArr(); if (older) open.put("page-older")
        val r = runCatching { call("sidebar.sections", JSONObject().put("open", open).put("page", key).put("pageDone", done)) }.getOrNull() ?: return null
        DProjectUsage.of(r.optJSONObject("page")?.optJSONObject("project")?.optJSONObject("usage"))?.let { pageUsage[key] = it } ?: pageUsage.remove(key)
        pageRooms[key] = Room.list(r.optJSONObject("page")?.optJSONArray("rooms"))
        return DSection.list(r.optJSONObject("page")?.optJSONArray("sections"))
    }
    /** Each project page's plain rooms as its last read said them, by the page's key. */
    val pageRooms = androidx.compose.runtime.mutableStateMapOf<String, List<Room>>()
    /** Each project page's spend as its last read said it (the page head's `usage`, host present/tokstats.rs `project`), by the page's key. */
    val pageUsage = androidx.compose.runtime.mutableStateMapOf<String, DProjectUsage>()
    private var sectionsDue = false
    /** A thread or project moved (a push): ask for the sections again, once for a burst. */
    private fun sectionsMoved() { if (!has("sections") || sectionsDue) return; sectionsDue = true; scope.launch { kotlinx.coroutines.delay(400); sectionsDue = false; loadSections() } }
    // ---- Conversation history (feature history): the old Scratch chats, found and opened, never a place to start one
    var history by mutableStateOf(DHistory()); private set
    var historyOpen by mutableStateOf(false); private set
    fun showHistory(on: Boolean) { historyOpen = on; prefs().edit().putBoolean("history.open", on).apply() }
    suspend fun loadHistory(more: Boolean = false) {
        if (!has("history")) return
        val cursor = history.next; if (more && cursor == null) return
        val r = runCatching { call("history.list", JSONObject().put("limit", 50).also { if (more) it.put("before", cursor) }) }.getOrNull() ?: return
        history = DHistory.parse(r, if (more) history else null)
    }
    private var historyDue = false
    /** A chat of the group moved (a push): ask the hub for the group again, once for a burst. */
    private fun historyMoved() { if (historyDue) return; historyDue = true; scope.launch { kotlinx.coroutines.delay(300); historyDue = false; loadHistory() } }
    var work by mutableStateOf<Map<String, DWork>>(emptyMap()); private set
    // ---- a subagent's own view (feature subview): read whole, then pushed whole as it moves; one open at a time
    var subView by mutableStateOf<DSubView?>(null); private set
    var subGone by mutableStateOf(false); private set
    private var subOpen: Pair<String, String>? = null; private var subSub = 0
    fun openSub(thread: String, key: String) {
        closeSub(); subOpen = thread to key; subGone = false
        scope.launch { runCatching { readSub(thread, key, gen) } }
    }
    private suspend fun readSub(thread: String, key: String, g: Int) {
        val subParams = JSONObject().put("topic", "sub").put("thread", thread).put("key", key).put("parts", 1)
        val s = call("subscribe", subParams).optInt("sub")
        if (g != gen || subOpen != thread to key) { runCatching { call("unsubscribe", JSONObject().put("sub", s)) }; return }
        subSub = s
        val v = call("thread.sub", JSONObject().put("thread", thread).put("key", key)).optJSONObject("view")
        if (subOpen == thread to key) {
            val parsed = v?.let(::parseSubView)
            subView = parsed; subGone = parsed == null
            subEntriesById.clear()
            parsed?.entries?.forEach { subEntriesById[it.id] = it }
            subEntryIds = parsed?.entries?.map { it.id } ?: emptyList()
        }
    }
    fun closeSub() {
        subOpen = null; subView = null; subGone = false; subEntriesById.clear(); subEntryIds = emptyList()
        val s = subSub; subSub = 0
        if (s != 0 && conn == Conn.ONLINE) scope.launch { runCatching { call("unsubscribe", JSONObject().put("sub", s)) } }
    }
    var locks by mutableStateOf<List<DLock>>(emptyList()); private set
    private suspend fun loadStar() { if (has("star")) star = DStarOffer.of(call("star.offer").optJSONObject("offer")) }
    /** open (the banner also opens the page) or dismiss: final, the banner goes at once */
    fun starDecide(action: String) {
        val s = star ?: return; star = null
        scope.launch { runCatching { call("star.nudge", JSONObject().put("token", s.token).put("action", action)) } }
    }
    private suspend fun loadTelemetryNotice() { if (has("telemetryNotice")) telemetryNotice = DTelemetryNotice.of(call("telemetry.notice").optJSONObject("notice")) }
    private val noticeShown = mutableSetOf<String>()   // tokens whose "shown" went this app session
    /** The strip is on screen: "shown" once per token per app session (it lets the hub start sending). */
    fun telemetryShown(token: String) {
        if (token.isEmpty() || !noticeShown.add(token)) return
        scope.launch { if (runCatching { call("telemetry.notice.act", DTelemetryNotice.act(token, "shown")) }.isFailure) noticeShown.remove(token) }
    }
    /** close (✕) or off (turns telemetry off on the hub): the strip goes at once */
    fun telemetryAct(action: String) {
        val n = telemetryNotice ?: return; telemetryNotice = null
        scope.launch { runCatching { call("telemetry.notice.act", DTelemetryNotice.act(n.token, action)) } }
    }
    private suspend fun loadLocks() { if (has("work")) locks = parseLocks(call("locks.list").optJSONArray("locks")) }
    /** Move the designated home (Bub and shared state) onto this hub (`home.move {to:"back"}`). */
    /** The last press on the presence found it changed (`presence.act` answered `stale`): the fresh state is drawn with a quiet line saying so. */
    var presenceStale by mutableStateOf(false); private set
    /** A press on the bot's presence (`presence.act {id, revision}`): it is done only on the state it was pressed on; a stale press brings the fresh state. */
    fun presenceAct(id: String) { val p = presence ?: return; scope.launch { runCatching {
        val r = call("presence.act", JSONObject().put("id", id).put("revision", p.revision))
        presenceStale = r.optBoolean("stale"); parsePresence(r.optJSONObject("presence"))?.let { presence = it }
    } } }
    /** A press on the second-machine prompt (`prompt.second_machine.act {mid, action}`): the answer carries the next prompt, or none. */
    fun secondMachineAct(action: String) {
        val p = secondMachinePrompt ?: return; if (secondMachineBusy) return
        secondMachineBusy = true
        scope.launch {
            runCatching { call("prompt.second_machine.act", JSONObject().put("mid", p.targetMid).put("action", action)) }
                .onSuccess { r -> secondMachinePrompt = parseSecondMachinePrompt(r.optJSONObject("prompt")) }
            secondMachineBusy = false
        }
    }
    private fun acceptMemoryConflicts(o: JSONObject) {
        if (!o.has("memoryConflicts")) return
        memoryConflictPushes = true
        memoryConflictRead++
        memoryConflictUid = (o.opt("memoryConflictUid") as? String).orEmpty()
        memConflicts = DMemConflict.list(o.optJSONArray("memoryConflicts"))
        if (memConflicts.none { it.key == memConflictError }) memConflictError = ""
    }

    /** Older hubs have no inbox updates. Read their legacy namespace on connect and foreground. */
    suspend fun loadMemConflicts() {
        if (memoryConflictPushes || !has("memconflicts") || memConflictBusy.isNotEmpty()) return
        val g = gen
        val read = ++memoryConflictRead
        runCatching { call("bot.memory.conflicts", JSONObject().put("uid", memoryConflictUid)) }.onSuccess { r ->
            if (g == gen && read == memoryConflictRead) memConflicts = DMemConflict.list(r.optJSONArray("conflicts"))
        }
    }
    /** Keep the one from a machine (`bot.memory.resolve {uid, key, keep}`): the answer carries what is still in conflict, so the item leaves with it. */
    fun memConflictKeep(key: String, rn: String) {
        if (memoryConflictUid.isEmpty() || memConflictBusy.isNotEmpty()) return
        memConflictBusy = key; memConflictError = ""
        val read = ++memoryConflictRead
        val g = gen
        val uid = memoryConflictUid
        scope.launch {
            val result = runCatching { call("bot.memory.resolve", JSONObject().put("uid", uid).put("key", key).put("keep", rn)) }
            if (g != gen) return@launch
            memConflictBusy = ""
            if (read != memoryConflictRead) return@launch
            result.onSuccess { r -> memConflicts = DMemConflict.list(r.optJSONArray("conflicts")) }
                .onFailure { if (memConflicts.any { it.key == key }) memConflictError = key; loadMemConflicts() }
        }
    }
    fun moveHomeHere() { if (presence != null) presenceAct("move_here") else scope.launch { runCatching { call("home.move", JSONObject().put("to", "back")) } } }
    private suspend fun loadWork(id: String) { if (has("work")) setWork(id, call("thread.work", JSONObject().put("thread", id)).optJSONObject("subs")) }
    private fun setWork(id: String, o: JSONObject?) { work = if (o == null) work - id else work + (id to parseWork(o)) }
    /** A row's button; what it changes comes back as a push. */
    fun workAct(id: String, r: DWorkRow) { scope.launch { runCatching { call("work.act", JSONObject().put("thread", id).put("act", r.act).put("value", r.value)) } } }
    /** The machine switcher (docs/PHONE-DATA.md, Your machines): the chips the hub sends with the lists (none with no linked machine), and the one in force. */
    var chips by mutableStateOf<List<DChip>>(emptyList()); private set
    var machine by mutableStateOf(""); private set
    fun pickMachine(v: String) { if (v == machine) return; machine = v; forgetShell(); needsSoundTracker.reset(); scope.launch { refresh() } }
    private fun machineQ(q: JSONObject) = q.also { if (machine.isNotEmpty()) it.put("machine", machine) }
    /** The lists kept are one machine's now, or no longer: the next `shell.sync` must not say this phone holds every machine's. */
    private fun forgetShell() { shellHashes.clear(); shellSeq = 0L }
    private fun chipsOf(r: JSONObject) {
        val a = r.optJSONArray("machines") ?: return
        machinesJson = a; chips = parseChips(a)
        chips.firstOrNull { it.on }?.let { if (it.value != machine) { machine = it.value; forgetShell() } }
    }
    private suspend fun loadProjects(g: Int) {
        val r = call("projects.list", machineQ(JSONObject().put("limit", 100))); if (g != gen) return; chipsOf(r)
        projects = parseProjects(r.optJSONArray("projects")).sortedByDescending { it.updatedAt }; listsLoaded = true; save()
    }
    private suspend fun loadThreads(g: Int) {
        // a hub with `settled` sends the live threads alone, so settled ones never push them off the page; the settled ones come per project when its row opens
        val split = has("settled")
        val r = call("threads.list", machineQ(JSONObject().put("limit", 200).also { if (split) it.put("settled", false) })); if (g != gen) return; chipsOf(r)
        val live = parseThreads(r.optJSONArray("threads"))
        threads = live.sortedByDescending { it.updatedAt } + (if (split) threads.filter { old -> old.settled && live.none { it.id == old.id } } else emptyList())
        listsLoaded = true; save()
        if (split) for (p in settledOpen) loadSettled(p, g = g)
        parentsOf(g)
    }
    /** The parents of subagents and subthreads that are not in the list (a settled one the page left out): read concurrently in one round-trip, so a child sits under its parent, as on the
     *  desktop, and not on its own among the active threads. A few at most. */
    private suspend fun parentsOf(g: Int) {
        val have = threads.map { it.id }.toSet()
        val missing = threads.map { it.parent }.filter { it.isNotEmpty() && it !in have }.distinct().take(20)
        if (missing.isEmpty()) return
        val fetched = coroutineScope {
            missing.map { pid ->
                async {
                    runCatching { call("thread.entries", JSONObject().put("thread", pid).put("limit", 1)).optJSONObject("thread") }.getOrNull()
                }
            }.awaitAll().filterNotNull()
        }
        if (g != gen) return
        for (t in fetched) {
            val p = parseThread(t); if (threads.none { it.id == p.id }) threads = threads + p
        }
        save()
    }
    /** The projects whose "Settled (N)" row is open, kept on the device. */
    var settledOpen by mutableStateOf(emptySet<String>()); private set
    var settledMore by mutableStateOf<Map<String, String>>(emptyMap()); private set   // a project's next page of settled threads
    private val settledBusy = HashSet<String>()
    fun setSettledOpen(project: String, on: Boolean) {
        settledOpen = if (on) settledOpen + project else settledOpen - project
        prefs().edit().putStringSet("settled.open", settledOpen).apply()
        if (on && has("settled") && conn == Conn.ONLINE) { val g = gen; scope.launch { loadSettled(project, g = g) } }
    }
    /** The first page of a project's settled threads, or the next one. */
    suspend fun loadSettled(project: String, more: Boolean = false, g: Int = gen) {
        if (!has("settled") || !settledBusy.add(project)) return
        try {
            val cursor = settledMore[project]; if (more && cursor == null) return
            val q = machineQ(JSONObject().put("project", project).put("settled", true).put("limit", 50).also { if (more) it.put("before", cursor) })
            val r = runCatching { call("threads.list", q) }.getOrNull() ?: return; if (g != gen) return
            val got = parseThreads(r.optJSONArray("threads"))
            threads = threads.filter { t -> got.none { it.id == t.id } } + got
            settledMore = if (r.isNull("next") || !r.has("next")) settledMore - project else settledMore + (project to r.optString("next"))
            save()
        } finally { settledBusy.remove(project) }
    }
    fun ensureThreadLoaded(id: String) {
        if (entries[id] != null || id in loadedThreadsFromDisk) return
        val hub = hubKey() ?: return
        if (!this::snapCache.isInitialized) return
        loadedThreadsFromDisk.add(id)
        val snap = snapCache.loadThread(hub, id) ?: return
        applyThreadSnapshot(snap)
    }

    private fun applyThreadSnapshot(snap: ThreadSnapshot) {
        // all of it or none: a file read late says nothing of what the hub has sent since
        if (entries[snap.threadId] != null || snap.threadId in deletedThreads) return
        if (snap.entries.isNotEmpty()) entries = entries + (snap.threadId to snap.entries)
        if (!snap.exact) olderUnknown.add(snap.threadId)
        else {
            if (snap.older != null && snap.threadId !in older) older = older + (snap.threadId to snap.older)
            pageStart(snap.threadId, snap.entries.firstOrNull()?.id, snap.older)
        }
        if (snap.ids.isNotEmpty() && snap.threadId !in threadIds) threadIds[snap.threadId] = snap.ids
        if (snap.hashes.isNotEmpty() && snap.threadId !in threadHashes) threadHashes[snap.threadId] = snap.hashes
        if (snap.seq > 0L && (snap.epoch.isEmpty() || snap.epoch == hubEpoch)) {
            threadSeqs[snap.threadId] = maxOf(threadSeqs[snap.threadId] ?: 0L, snap.seq)
        }
    }

    /** Every page start among the entries held: its first entry, the cursor before it. */
    private val pageStarts = HashMap<String, HashMap<String, String?>>()
    /** Threads read from a file that does not say what comes before its first entry ([ThreadSnapshot.exact]), until the hub has. */
    private val olderUnknown = HashSet<String>()
    /** The cursor of a thread's newest page, while that page shows no entry ([SnapshotCache.sameEmptyPage]). */
    private val emptyPages = HashMap<String, String>()
    /** Everything held of a thread that is gone. What is still on its way for it is dropped as it lands ([deletedThreads]). */
    private fun forgetThread(id: String) {
        deletedThreads.add(id)
        olderRequests.remove(id)?.cancel()
        threads = threads.filter { it.id != id }
        entries = entries - id
        older = older - id
        olderFailed = olderFailed - id
        threadHashes.remove(id); threadIds.remove(id); threadSeqs.remove(id)
        olderUnknown.remove(id); pageStarts.remove(id); emptyPages.remove(id)
        scrollAnchors.remove(id)
        hubKey()?.let { h -> scope.launch(Dispatchers.IO) { if (this@DataClient::snapCache.isInitialized) snapCache.deleteThread(h, id) } }
        save()
    }
    private fun pageStart(id: String, first: String?, cursor: String?) { if (!first.isNullOrEmpty()) pageStarts.getOrPut(id) { HashMap() }[first] = cursor }

    fun openThread(id: String) {
        open = id
        setActiveRoute("thread", id, activeRoute.homeTab)
        ensureThreadLoaded(id)
        sendDeskLook(force = false)
        if (conn != Conn.ONLINE) return
        val g = gen
        if (has("push")) scope.launch { runCatching { call("push.seen", JSONObject().put("thread", id)) }; syncPush() }
        if (has("open")) {
            scope.launch { openThreadBundled(id, g) }
        } else {
            scope.launch { launch { runCatching { subscribeThread(id, g) } }; refreshThread(id) }
        }
    }
    private suspend fun openThreadBundled(id: String, g: Int) {
        val openT0 = android.os.SystemClock.elapsedRealtime()
        val have = JSONObject()
        threadHashes[id]?.forEach { (k, v) -> have.put(k, v) }
        (entries[id] ?: emptyList()).forEach { e -> if (e.h.isNotEmpty()) have.put(e.id, e.h) }
        val unknown = id in olderUnknown || threadIds[id].isNullOrEmpty()
        if (unknown) have.remove("@ids") // not held (or of no use): the reply then has the page's ids and its cursor
        val params = JSONObject().put("thread", id).put("limit", 40).put("have", have)
        val tSeq = threadSeqs[id] ?: 0L
        val canSeq = !unknown && tSeq > 0L && hubEpoch.isNotEmpty() && (entries[id]?.isNotEmpty() == true)
        if (canSeq) params.put("sinceSeq", tSeq).put("epoch", hubEpoch)
        val ask = if (has("paras")) live.ask(id).also { params.put("paras", 1); showParas() } else 0
        val r = try {
            call("thread.open", params)
        } catch (e: Refused) {
            live.failed(ask)
            // Active thread deleted while offline (Reply Order B): only close/purge on explicit unknown/deleted refusal.
            if (g == gen && open == id && SnapshotCache.isUnknownThreadError(e.message)) handleDeletedActiveThread(id)
            return
        } catch (_: Exception) {
            live.failed(ask)
            return
        }
        val sub = r.optInt("sub", 0)
        if (g != gen || open != id || id in deletedThreads) {
            live.failed(ask)
            if (sub != 0) runCatching { call("unsubscribe", JSONObject().put("sub", sub)) }
            return
        }
        if (sub != 0) threadSub = sub
        // with the entries below: no suspension between the two, so one frame shows both
        if (ask != 0) { live.answer(ask, sub, r.optJSONArray("paras")); showParas() }
        val prevThreadSeq = threadSeqs[id] ?: 0L
        r.optLong("seq", 0L).takeIf { it > 0L }?.let { s ->
            if (s > prevThreadSeq) threadSeqs[id] = s
        }
        val unchanged = r.optBoolean("unchanged", false)
        var deltaCount = 0
        if (!unchanged) {
            flushTextDeltas()
            val delta = parseEntries(r.optJSONArray("entries"))
            deltaCount = delta.size
            val ids = r.optJSONArray("ids")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: threadIds[id]
            if (ids != null) threadIds[id] = ids
            val existing = entries[id] ?: emptyList()
            val page = if (r.isNull("next")) null else r.optString("next")
            val same = r.has("next") && id !in olderUnknown && SnapshotCache.sameEmptyPage(ids, page, emptyPages[id])
            var reconciled = if (same) existing else SnapshotCache.reconcileThreadEntries(existing, delta, ids, unchanged = false)
            // entries kept with no certain cursor go above the page: its own cursor is the one to go on from
            if (id in olderUnknown && r.has("next") && ids != null) { val held = ids.toHashSet(); reconciled = reconciled.filter { it.id in held || it.sending || it.failed } }
            if (reconciled !== existing || id !in entries) entries = entries + (id to reconciled)
            dropPosted(id)
            if (r.has("next")) {
                val next = if (same) older[id] else SnapshotCache.olderAfterOpen(reconciled, ids, older[id], page)
                if (ids.isNullOrEmpty() && page != null) emptyPages[id] = page else emptyPages.remove(id)
                older = if (next == null) older - id else older + (id to next)
                olderUnknown.remove(id)
                pageStart(id, ids?.firstOrNull(), page)
            }
            r.optJSONObject("thread")?.let { upsert(parseThread(it)) }
            if (r.has("work")) {
                val w = r.optJSONObject("work")
                setWork(id, w?.optJSONObject("subs") ?: w)
            }
            if (r.has("queue")) {
                val rows = QRow.list(r.optJSONObject("queue")?.optJSONArray("rows"))
                updateQueue(id, rows)
            }
            if (r.has("buy")) {
                val bo = r.optJSONObject("buy")?.optJSONObject("buy") ?: r.optJSONObject("buy")
                val parsedBuy = bo?.takeIf { it.optString("label").isNotEmpty() || it.optString("tip").isNotEmpty() }?.let {
                    Buy(it.optString("label").ifEmpty { "Buy it" }, it.optString("tip"), it.optString("thread"), it.optInt("lead_days", 0).coerceAtLeast(0), it.optString("estimate_warnings"))
                }
                threadBuys = if (parsedBuy == null) threadBuys - id else threadBuys + (id to parsedBuy)
            }
            r.optJSONObject("h")?.let { h ->
                val next = HashMap<String, String>()
                h.keys().forEach { k -> next[k] = h.optString(k) }
                threadHashes[id] = next
            }
            saveThread(id)
        } else if ((threadSeqs[id] ?: 0L) > prevThreadSeq) {
            // Persist advanced thread cursor even on unchanged:true so it survives a process kill without onPause.
            saveThread(id)
        }
        asksClosedAway(id)
        val catchupMs = if (wakeStartMs > 0L) android.os.SystemClock.elapsedRealtime() - wakeStartMs else android.os.SystemClock.elapsedRealtime() - openT0
        wakeLog("catchup_done", "scope=thread id=$id ms=$catchupMs mode=${if (unchanged) "sinceSeq" else if (canSeq) "delta" else "have"} unchanged=$unchanged delta_entries=$deltaCount seq=${threadSeqs[id] ?: 0L}")
    }
    // cache-first, as the iOS app: a thread is read ahead when its row shows and again when a finger goes down on it, so opening it paints from memory
    private val prefetched = HashMap<String, Long>()
    private var prefetchBusy = 0
    fun prefetch(id: String, touch: Boolean = false) {
        if (conn != Conn.ONLINE || id == open || prefetchBusy >= 4) return
        val now = System.currentTimeMillis(); val last = prefetched[id]
        if (last != null && now - last < (if (touch) 10_000 else 60_000)) return
        prefetched[id] = now; prefetchBusy++
        val g = gen
        scope.launch {
            try {
                val r = runCatching { call("thread.entries", JSONObject().put("thread", id).put("limit", 40)) }.getOrNull() ?: return@launch
                if (g != gen || id == open || id in deletedThreads) return@launch
                val fresh = parseEntries(r.optJSONArray("entries"))
                val pending = SnapshotCache.unsent(entries[id] ?: emptyList(), fresh)
                entries = entries + (id to fresh + pending)
                older = if (r.isNull("next")) older - id else older + (id to r.optString("next"))
                olderUnknown.remove(id); pageStart(id, fresh.firstOrNull()?.id, older[id])
            } finally { prefetchBusy-- }
        }
    }
    fun closeThread(id: String) {
        olderRequests.remove(id)?.cancel()
        olderFailed = olderFailed - id
        if (open == id) open = null
        live.leave(id); showParas()
        saveThreadNow(id)
        sendDeskLook(force = false)
        val s = threadSub; threadSub = 0
        if (s != 0 && conn == Conn.ONLINE) scope.launch { runCatching { call("unsubscribe", JSONObject().put("sub", s)) } }
    }
    private suspend fun subscribeThread(id: String, g: Int) {
        val s = call("subscribe", JSONObject().put("topic", "thread").put("thread", id)); if (g == gen) threadSub = s.optInt("sub")
    }
    private val pendingText = LinkedHashMap<String, LinkedHashMap<String, StringBuilder>>()
    private var textFlushJob: Job? = null

    private fun queueTextDelta(tid: String, eid: String, add: String) {
        if (add.isEmpty()) return
        val byEntry = pendingText.getOrPut(tid) { LinkedHashMap() }
        byEntry.getOrPut(eid) { StringBuilder() }.append(add)
        if (textFlushJob == null) {
            textFlushJob = scope.launch {
                delay(33)
                flushTextDeltas()
            }
        }
    }

    internal fun flushTextDeltas() {
        textFlushJob?.cancel()
        textFlushJob = null
        if (pendingText.isEmpty()) return
        val batch = pendingText.mapValues { (_, m) -> m.mapValues { it.value.toString() } }
        pendingText.clear()
        var nextEntries = entries
        for ((tid, deltas) in batch) {
            val l = nextEntries[tid] ?: continue
            val updated = coalesceTextDeltas(l, deltas)
            if (updated !== l) nextEntries = nextEntries + (tid to updated)
        }
        if (nextEntries !== entries) entries = nextEntries
    }

    private suspend fun refreshThread(id: String) {
        flushTextDeltas()
        val g = gen
        val r = runCatching { call("thread.entries", JSONObject().put("thread", id).put("limit", 40)) }.getOrNull() ?: return
        if (g != gen || id in deletedThreads) return
        val fresh = parseEntries(r.optJSONArray("entries"))
        val pending = SnapshotCache.unsent(entries[id] ?: emptyList(), fresh)
        entries = entries + (id to fresh + pending)
        older = if (r.isNull("next")) older - id else older + (id to r.optString("next"))
        olderUnknown.remove(id); pageStart(id, fresh.firstOrNull()?.id, older[id])
        asksClosedAway(id)
        runCatching { loadWork(id) }
        r.optJSONObject("thread")?.let { upsert(parseThread(it)) }
        save()
    }
    // One request per thread; the cursor stays until its page lands.
    private val olderRequests = mutableMapOf<String, Job>()
    /** The page before what is held. After a failure only the person's own word ([retry]) asks for it again; so does the hub coming back. */
    fun loadOlder(id: String, retry: Boolean = false) {
        val cursor = older[id] ?: return
        if (id in olderFailed && !retry) return
        if (olderRequests[id]?.isActive == true) return
        if (conn != Conn.ONLINE) { if (conn == Conn.OFFLINE) olderFailed = olderFailed + id; return }
        olderFailed = olderFailed - id
        val g = gen
        val job = scope.launch(start = CoroutineStart.LAZY) {
            val r = runCatching { call("thread.entries", JSONObject().put("thread", id).put("limit", 40).put("before", cursor)) }.getOrNull()
            ensureActive() // the thread was left, or the socket went: neither is a failure to show
            if (g != gen || older[id] != cursor) return@launch
            if (r == null) { olderFailed = olderFailed + id; return@launch }
            val page = withContext(Dispatchers.Default) {
                parseEntries(r.optJSONArray("entries")).also { rows ->
                    for (row in rows) {
                        ensureActive()
                        if (row.kind == "assistant" && row.text.length in 64..32768) mdBlocks(row.text)
                    }
                }
            }
            if (g != gen || older[id] != cursor) return@launch
            flushTextDeltas()
            val current = entries[id].orEmpty()
            val have = current.mapTo(HashSet()) { it.id }
            entries = entries + (id to (page.filter { have.add(it.id) } + current))
            val next = r.optString("next").takeUnless { r.isNull("next") || it.isEmpty() || it == cursor }
            older = if (next == null) older - id else older + (id to next)
            pageStart(id, page.firstOrNull()?.id, next)
        }
        olderRequests[id] = job
        olderLoading = olderLoading + id
        job.invokeOnCompletion {
            if (olderRequests[id] === job) olderRequests.remove(id)
            if (id !in olderRequests) olderLoading = olderLoading - id
        }
        job.start()
    }

    // ---- pushes
    private fun push(o: JSONObject) {
        val pSeq = o.optLong("seq", 0L)
        val pushSub = o.optInt("sub", 0)
        val pushTid = o.optString("thread")
        // Advance each scope's cursor strictly from its own applied stream (never cross-contaminate shell vs thread seq).
        if (pSeq > 0L) {
            if (shellSyncedThisGen && pushSub != 0 && pushSub == listSub && pSeq > shellSeq) shellSeq = pSeq
            if (pushTid.isNotEmpty() && pushSub != 0 && pushSub == threadSub && pSeq > (threadSeqs[pushTid] ?: 0L)) threadSeqs[pushTid] = pSeq
        }
        when (o.optString("k")) {
            "thread" -> o.optJSONObject("thread")?.let { val t = parseThread(it); val changed = upsert(t); if ((changed || pSeq > 0L) && t.history) historyMoved(); if (changed || pSeq > 0L) sectionsMoved() }
            "btw" -> { val tid = o.optString("thread"); if (btw[tid]?.q == o.optString("q")) btw = btw + (tid to Btw(o.optString("q"), o.optString("a"))) }
            "secret" -> scope.launch { refreshSecretAsks(o.optString("thread")) }
            "bots" -> scope.launch { runCatching { loadBots() } } // the bots or the home moved: read them again (an open uberbot chat follows it)
            "thread.removed" -> {
                flushTextDeltas()
                val id = o.optString("id")
                if (open == id) {
                    handleDeletedActiveThread(id)
                } else {
                    forgetThread(id)
                }
            }
            "project.removed" -> { val id = o.optString("id"); projects = projects.filter { it.id != id }; save() }
            "project" -> o.optJSONObject("project")?.let { val p = parseProject(it); projects = (projects.filter { x -> x.id != p.id } + p).sortedByDescending { x -> x.updatedAt }; save() }
            "entry" -> { flushTextDeltas(); o.optJSONObject("entry")?.let { put(parseEntry(it), o.optString("thread")) }; live.push(o); showParas() } // the message, and the rows it replaces gone: one change
            "paras" -> { live.push(o); showParas() }
            // feature `delete`: the hub deleted a message of an open thread, or a room's post (the room's page reads its posts again)
            "entry.removed" -> { flushTextDeltas(); dropEntry(o.optString("thread"), o.optString("id")) }
            "room.post.removed" -> roomPostsMoved++
            "work" -> setWork(o.optString("thread"), o.optJSONObject("subs"))
            "sub" -> if (subOpen == o.optString("thread") to o.optString("key")) o.optJSONObject("view")?.let {
                val parsed = parseSubView(it)
                subView = parsed; subGone = false
                subEntriesById.clear(); parsed.entries.forEach { e -> subEntriesById[e.id] = e }
                subEntryIds = parsed.entries.map { e -> e.id }
            }
            "sub.d" -> if (subOpen == o.optString("thread") to o.optString("key")) {
                o.optJSONArray("entries")?.let { a -> parseEntries(a).forEach { e -> subEntriesById[e.id] = e } }
                o.optJSONArray("ids")?.let { a -> subEntryIds = (0 until a.length()).map { a.optString(it) } }
                val base = o.optJSONObject("head")?.let(::parseSubView) ?: subView
                if (base != null) {
                    subView = base.copy(entries = subEntryIds.mapNotNull { subEntriesById[it] })
                    subGone = false
                }
            }
            "queue" -> { val tid = o.optString("thread"); scope.launch { runCatching { loadQueue(tid) } } } // a far thread's held messages moved
            "term" -> Terms.push(o)
            "clone", "clone.repos", "clone.signin" -> Clones.pushed(o) // Clone from git (DataClone.kt): a job moved, the repository list was read again, GitHub's sign-in moved
            "locks" -> locks = parseLocks(o.optJSONArray("locks"))
            "home" -> { homeJson = o.optJSONObject("home"); home = parseHome(homeJson); save() }
            "fleet" -> { fleetJson = o.optJSONObject("fleet"); fleet = parseFleet(fleetJson); sheetHierarchy = sheetHierarchy.resetGenerations(); save() }
            "secondMachinePrompt" -> secondMachinePrompt = parseSecondMachinePrompt(o.optJSONObject("secondMachinePrompt"))
            "memoryConflicts" -> acceptMemoryConflicts(o)
            "presence" -> { val was = presence?.revision; presenceJson = o.optJSONObject("presence"); presence = parsePresence(presenceJson); if (presence?.revision != was) presenceStale = false; save() }
            "swarm" -> Swarms.pushed(o.optString("room")) // a swarm's board, state or member turns moved: its list again, and an open board reads what is newer
            "text" -> {
                val tid = o.optString("thread"); val eid = o.optString("entry"); val add = o.optString("append")
                if (entries[tid] != null) queueTextDelta(tid, eid, add)
            }
            "favorites" -> heardFavorites(o.optJSONArray("favorites"))
            "notifySound" -> {
                if (o.has("notifySound")) notifySoundEnabled = o.optBoolean("notifySound", true)
                if (o.has("notifySoundVolume")) notifySoundVolume = o.optInt("notifySoundVolume", 100).coerceIn(0, 100)
            }
            "notify" -> { notify(o); sectionsMoved() }
            "clear" -> {
                cleared(o.optJSONArray("keys")?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList())
                // Mark all as read: what the hub still counts is asked for, so everything else leaves this phone, named or not
                if (o.optBoolean("all")) scope.launch { syncPush() }
                sectionsMoved()
            }
            "turn" -> { flushTextDeltas(); val tid = o.optString("thread"); val s = o.optString("state"); threads = threads.map { if (it.id == tid) it.copy(state = s) else it } }
        }
    }
    private fun upsert(t: DThread): Boolean {
        deletedThreads.remove(t.id) // it is back: a linked machine's threads go and come with the link
        val (next, changed) = SnapshotCache.mergePushedThread(threads, t)
        if (!changed) return false
        threads = next; save()
        return true
    }
    private fun put(e: DEntry, tid: String) {
        val existing = entries[tid] ?: emptyList()
        val updated = SnapshotCache.reconcilePushedEntry(existing, e)
        if (updated !== existing) {
            entries = entries + (tid to updated)
            saveThread(tid)
        }
        dropPosted(tid)
    }

    // ---- actions
    val canSendImages get() = "images" in features
    /** `voice`: dictated (what the hub tells the agent of it, voice/mark.rs). The message's client id. */
    /** `reply`: the message this one answers (the composer's strip, feature `reply`); the strip goes once it is sent. */
    /** `files`: uploaded already (attachFile); each goes as an `[attachment: <path>]` line under the words (DAttachedFile.join). */
    fun send(tid: String, text: String, images: List<ByteArray> = emptyList(), voice: JSONObject? = null, reply: DReplyRef? = null, files: List<DAttachedFile> = emptyList()): String {
        val words = text.trim(); val t = DAttachedFile.join(words, files); if (t.isEmpty() && images.isEmpty()) return ""
        val cid = UUID.randomUUID().toString()
        val rp = reply?.takeIf { has("reply") && t.isNotEmpty() }?.let(ReplyDraft::param)
        sendError = sendError - tid
        // no socket (or older ones still waiting): into the outbox, in order behind them; a turn running is no reason to wait (the hub takes it at once)
        val hub = hubKey()
        // (behind a message whose pictures still go up too: that may take minutes, and on disk it outlives the app)
        if (images.isEmpty() && hub != null && (!outboxRead.isCompleted || conn != Conn.ONLINE || outbox.next(hub, going = going) != null || tid in lanes.busy)) {
            keepOutbox(outbox.push(hub, tid, t, cid, rp, voice?.toString()))
            if (conn == Conn.ONLINE) { val g = gen; scope.launch { flushOutbox(g) } }
            return cid
        }
        val up = takeUploads(tid, images); val older = outbox.items.filter { it.hub == hub && it.thread == tid }.map { it.clientId }
        if (images.isNotEmpty() && hub != null) keepSent(hub, tid, cid, words, t, images, up, rp, voice?.toString(), files, older)
        else if (hub != null) { going = going + cid; keepOutbox(outbox.push(hub, tid, t, cid, rp, voice?.toString())) } // the app may end before the hub has answered
        val local = DEntry("local:$cid", "user", words, System.currentTimeMillis(), clientId = cid, sending = true, localImages = images, attached = files, voice = voice?.let(::parseVoiceMark),
            replyTo = if (rp != null) reply?.let(ReplyDraft::chip) else null, replyParam = rp,
            refs = pillRefs(tid).let { known -> SkillPills.pillTokens(words).mapNotNull { known[it.word] }.distinct() })
        entries = entries + (tid to (entries[tid] ?: emptyList()) + local)
        if (images.isEmpty()) scope.launch { deliver(tid, t, cid, images, voice, rp) }
        else photoLane(tid, cid, up) { if (hub != null) sendOlder(hub, older, up != null); deliver(tid, t, cid, images, voice, rp, up, hub) }
        return cid
    }
    /** Reply on a message (feature `reply`): per thread, the message the composer's strip answers, until the send or its ×; `replyFocus` moves when one is picked */
    var replying by mutableStateOf<Map<String, DReplyRef>>(emptyMap()); private set
    var replyFocus by mutableStateOf(0); private set
    fun startReply(tid: String, r: DReplyRef) { replying = replying + (tid to r); replyFocus++ }
    fun dropReply(tid: String) { replying = replying - tid }
    /** the predicted next prompts put away on this phone (DThread.suggest) */
    var suggestAway by mutableStateOf(SuggestAway())
    private val pendingStore = PendingAttachmentStore()
    fun pendingImages(tid: String) = pendingStore.pendingImages(tid)
    fun pendingFiles(tid: String) = pendingStore.pendingFiles(tid)
    fun hasActiveUploads(tid: String) = pendingStore.hasActiveUploads(tid)
    fun hasPendingAttachments(tid: String) = pendingStore.hasPendingAttachments(tid)
    fun trackUpload(tid: String, job: Job) = pendingStore.trackUpload(tid, job)
    suspend fun awaitUploads(tid: String) = pendingStore.awaitUploads(tid)
    fun takePendingAttachments(tid: String) = pendingStore.takePendingAttachments(tid)
    fun restorePendingAttachments(tid: String, images: List<ByteArray>, files: List<DAttachedFile>) = pendingStore.restorePendingAttachments(tid, images, files)
    fun retry(tid: String, e: DEntry) {
        val cid = e.clientId ?: return
        entries = entries + (tid to (entries[tid] ?: emptyList()).map { if (it.id == e.id) it.copy(sending = true, failed = false) else it })
        val hub = hubKey()
        if (e.localImages.isEmpty()) scope.launch { deliver(tid, e.text, cid, e.localImages, reply = e.replyParam) }
        else sentPhotos.one(cid)?.let { m -> notSent -= cid; sentPhotos.notSent(cid, false); resume(m) } ?: run {
            val t = DAttachedFile.join(e.text, e.attached); val up = takeUploads(tid, e.localImages)
            if (hub != null) keepSent(hub, tid, cid, e.text, t, e.localImages, up, e.replyParam, null, e.attached, emptyList())
            photoLane(tid, cid, up) { deliver(tid, t, cid, e.localImages, reply = e.replyParam, up = up, hub = hub) }
        }
    }
    /** Pictures as `message.send` and `thread.create` take them: name, mime and the bytes in base64. */
    private fun attachmentsJson(images: List<ByteArray>) = JSONArray(images.mapIndexed { i, b ->
        val (ext, mime) = PictureUploads.kind(b)
        JSONObject().put("name", PictureUploads.name(i, ext)).put("mime", mime).put("data", android.util.Base64.encodeToString(b, android.util.Base64.NO_WRAP)) })
    // ---- pictures of a draft go up while it is written (feature `attachPictures`, PictureUploads.kt); an older hub gets them inside the message
    private val hubLine = object : PictureUploads.Line {
        private val client by lazy { http.newBuilder().callTimeout(60, TimeUnit.SECONDS).build() }
        private var piece: okhttp3.Call? = null
        /** a new socket: a piece still on the old line may hang there for long, it is asked for anew */
        fun back() { piece?.cancel() }
        override suspend fun post(u: PictureUpload, at: Int, piece: ByteArray, drop: Boolean): PictureUploads.Answer {
            val l = link?.takeIf { hubKey() == u.hub } ?: throw java.io.IOException("another hub")
            val e = { s: String -> android.net.Uri.encode(s) }
            val q = "thread=${e(u.thread)}&key=${u.key}&name=${e(u.name)}&mime=${e(u.mime)}" + if (drop) "&drop=1" else "&of=${u.bytes.size}&at=$at"
            val rb = Request.Builder().url(Pairing.http(l, "/attach", q, token = false) ?: throw java.io.IOException("no address"))
                .post(okhttp3.RequestBody.run { piece.toRequestBody() })
            Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
            val c = client.newCall(rb.build()); if (!drop) this.piece = c
            try {
                return withContext(Dispatchers.IO) { runInterruptible { c.execute().use { r ->
                    val j = runCatching { JSONObject(r.body?.string().orEmpty()) }.getOrNull()
                    PictureUploads.Answer(r.code, if (j?.has("have") == true) j.optInt("have") else null)
                } } }
            } catch (x: CancellationException) { c.cancel(); throw x }
        }
        override suspend fun pause(ms: Long) { val g = gen; val end = now() + ms; while (now() < end && !(gen != g && conn == Conn.ONLINE)) delay(250) }
        override fun now() = android.os.SystemClock.elapsedRealtime()
    }
    private val uploads by lazy { PictureUploads(scope, hubLine, { hubKey().orEmpty() }) }
    /** The composer's pictures changed: new ones start, those taken out end. */
    fun picturesOfDraft(tid: String, images: List<ByteArray>) { if (has("attachPictures")) uploads.draft(tid, images) }
    private fun takeUploads(tid: String, images: List<ByteArray>) = if (images.isNotEmpty() && has("attachPictures")) uploads.take(tid, images) else null
    private val lanes by lazy { SendLanes(scope) { if (conn == Conn.ONLINE) { val g = gen; scope.launch { flushOutbox(g) } } } }
    // ---- messages with pictures on disk until they are posted (SentPhotos.kt)
    private val sentPhotos by lazy { SentPhotos(java.io.File(app.noBackupFilesDir, "sent-photos")) }
    /** the client ids whose lane is there in this run of the app, with their uploads */
    private val inLane = HashMap<String, List<PictureUpload>?>()
    /** "Not sent" and on disk: client id to thread. The person sends or removes them; if the hub turns out to have one, its folder goes. */
    private val notSent = HashMap<String, String>()
    private fun dropPosted(tid: String) { if (notSent.isNotEmpty()) notSent.filter { (c, t) -> t == tid && entries[tid]?.any { it.id == c } == true }.keys.forEach { notSent -= it; sentPhotos.drop(it) } }
    /** Remove on a "Not sent" row. */
    fun removeNotSent(tid: String, e: DEntry) {
        val cid = e.clientId ?: return
        notSent -= cid; sentPhotos.drop(cid); entries = entries + (tid to (entries[tid] ?: emptyList()).filter { it.id != e.id })
    }
    /** Undo of a message this phone has not handed over yet: it does not go. (One the hub has is the hub's to take back.) */
    fun takeBack(tid: String, cid: String) {
        keepOutbox(outbox.remove(cid)); if (cid !in inLane && cid !in going) return
        inLane.remove(cid)?.let(uploads::stop); sentPhotos.drop(cid)
        entries = entries + (tid to (entries[tid] ?: emptyList()).filter { it.clientId != cid || !it.sending })
    }
    /** the outbox file was read: until then the texts before a picture are not known */
    private val outboxRead = CompletableDeferred<Unit>()
    private fun photoLane(tid: String, cid: String, up: List<PictureUpload>? = null, send: suspend () -> Unit) { inLane[cid] = up; lanes.add(tid, {}) { try { if (cid in inLane) send() } finally { inLane -= cid } } }
    private fun keepSent(hub: String, tid: String, cid: String, words: String, text: String, images: List<ByteArray>, up: List<PictureUpload>?, reply: Map<String, String>?, voice: String?, files: List<DAttachedFile>, older: List<String>) {
        val pics = images.mapIndexed { i, b -> val u = up?.get(i); val (ext, mime) = PictureUploads.kind(b); SentPhotos.Picture(u?.key, u?.name ?: PictureUploads.name(i, ext), u?.mime ?: mime, b) }
        sentPhotos.keep(SentPhotos.Message(hub, tid, cid, words, text, System.currentTimeMillis(), pics, reply, voice, files, older))
    }
    /** After a start, or back on a hub: what was sent and not posted stands in its thread again and goes on. The hub posts each once (same client id). */
    private fun resumeSent() {
        val hub = hubKey() ?: return
        for (m in sentPhotos.of(hub)) {
            val images = m.pictures.map { it.bytes }; val voice = voiceJson(m.voice)
            ensureThreadLoaded(m.thread)
            val held = entries[m.thread] ?: emptyList()
            if (held.any { it.id == m.clientId }) { sentPhotos.drop(m.clientId); continue } // the hub has it
            if (held.none { it.clientId == m.clientId }) entries = entries + (m.thread to held + DEntry("local:${m.clientId}", "user", m.words, m.at, clientId = m.clientId,
                sending = !m.notSent, failed = m.notSent, localImages = images, attached = m.files, voice = voice?.let(::parseVoiceMark), replyParam = m.replyTo,
                replyTo = m.replyTo?.let { r -> ReplyDraft.chip(DReplyRef(r["id"].orEmpty(), r["text"].orEmpty(), "assistant")) }))
            if (m.notSent) notSent[m.clientId] = m.thread else if (m.clientId !in inLane) resume(m)
        }
    }
    private fun resume(m: SentPhotos.Message) = photoLane(m.thread, m.clientId) {
        outboxRead.await()
        var waits = 0
        while (!at(m.hub)) { if (links.none { Pairing.key(it) == m.hub }) return@photoLane; delay(if (waits++ < 40) 250 else 1_000) }
        if (m.clientId !in inLane) return@photoLane // taken back meanwhile
        val up = if (has("attachPictures") && m.pictures.all { it.key != null }) uploads.restore(m) else null
        inLane[m.clientId] = up
        sendOlder(m.hub, m.older, up != null)
        deliver(m.thread, m.text, m.clientId, m.pictures.map { it.bytes }, voiceJson(m.voice), m.replyTo, up, m.hub)
    }
    private fun voiceJson(s: String?) = s?.let { runCatching { JSONObject(it) }.getOrNull() }
    private fun at(hub: String?) = conn == Conn.ONLINE && hubKey() == hub
    /** Texts written before a message with pictures, still in the outbox: they go first. `wait`: false when the pictures travel inside the message, which does not wait for a line either. */
    private suspend fun sendOlder(hub: String, ids: List<String>, wait: Boolean) {
        for (id in ids) { val again = SendAgain(); while (true) {
            if (!at(hub)) { if (!wait) return; delay(1_000); if (links.none { Pairing.key(it) == hub }) return; continue }
            val it = outbox.item(id) ?: break
            if (id in going || id in replaying) { delay(50); continue } // on its way by itself
            if (sendKept(it)) break
            if (at(hub)) delay(again.next() ?: break)
        } }
    }
    /** `up`: the pictures by their keys; null: inside the message. Only a message without picture bytes is sent again by itself. */
    private suspend fun deliver(tid: String, text: String, cid: String, images: List<ByteArray>, voice: JSONObject? = null, reply: Map<String, String>? = null, up: List<PictureUpload>? = null, hub: String? = hubKey()) {
        var keys = up; var gone = false; val again = SendAgain()
        try { while (true) { try {
            keys?.forEach { it.settled() }
            if (keys?.any { it.state == PictureUpload.State.GONE } == true) return // its hub is forgotten
            if (keys?.any { it.state != PictureUpload.State.THERE } == true) keys = null
            if (keys == null && hubKey() != hub) throw Exception(Msg.android_offline_cap) // never to another hub
            deliverOnce(tid, text, cid, images, voice, reply, keys); return
        } catch (e: Refused) {
            if (e.code == "attachment.gone" && !gone && keys != null) { gone = true; keys.forEach(uploads::again) } else throw e
        } catch (e: CancellationException) { throw e } catch (e: Exception) {
            if (keys == null) throw e
            if (at(hub)) delay(again.next() ?: throw e)
            while (!at(hub) && keys.none { it.state == PictureUpload.State.GONE }) delay(1_000)
        } } } catch (e: CancellationException) { throw e } catch (e: Exception) { notDelivered(tid, text, cid, images, voice, reply, e) } finally { up?.let(uploads::release) }
    }
    private suspend fun deliverOnce(tid: String, text: String, cid: String, images: List<ByteArray>, voice: JSONObject?, reply: Map<String, String>?, keys: List<PictureUpload>?) {
            val p = JSONObject().put("thread", tid).put("text", text).put("clientId", cid)
            if (voice != null) p.put("voice", voice)
            if (reply != null) p.put("replyTo", JSONObject(reply))
            if (keys != null) p.put("attachments", keysJson(keys))
            else if (images.isNotEmpty()) p.put("attachments", attachmentsJson(images))
            val r = call("message.send", p)
            if (images.isNotEmpty()) sentPhotos.drop(cid) else { keepOutbox(outbox.sent(cid)); going = going - cid }
            val e = r.optJSONObject("entry")?.let(::parseEntry)
            // the pictures sent stay on this phone under the hub's ids: no fetch for what we just sent
            e?.attachments?.forEachIndexed { i, a -> if (i < images.size) pictures.put(a.id, images[i]) }
            e?.let { put(it, tid) }
            if (has("queue")) runCatching { loadQueue(tid) } // a far thread's message may be held (Sending/Unsent)
    }
    private fun notDelivered(tid: String, text: String, cid: String, images: List<ByteArray>, voice: JSONObject?, reply: Map<String, String>?, e: Exception) {
        val ofText = cid in going; going = going - cid
        if (ofText && (e !is Refused || restarting != null)) {
            // no answer (a hub on its way out refuses too, with whatever reason): it stays in the outbox, now as a row, and is sent again with the same clientId, so it posts once
            entries = entries + (tid to (entries[tid] ?: emptyList()).filter { it.clientId != cid || !it.sending })
        } else if (e is Refused) {
            if (images.isNotEmpty()) sentPhotos.drop(cid)
            val taken = if (images.isNotEmpty()) cid !in inLane else ofText && outbox.item(cid) == null
            keepOutbox(outbox.remove(cid))
            // the hub said no: the words come back to the draft, with why
            entries = entries + (tid to (entries[tid] ?: emptyList()).filter { it.clientId != cid || !it.sending })
            if (!taken) {
                restorePendingAttachments(tid, images, emptyList())
                refused(tid, text, e.message ?: Msg.android_hub_refused, reply)
            }
        } else {
            notSent[cid] = tid; sentPhotos.notSent(cid, true)
            entries = entries + (tid to (entries[tid] ?: emptyList()).map { if (it.clientId == cid && it.sending) it.copy(sending = false, failed = true) else it })
        }
    }
    // ---- the outbox (Outbox.kt): what was written with the socket down, on disk, sent in order once connected
    var outbox by mutableStateOf(Outbox()); private set
    /** the hub's refusal of a message, shown over the composer until the next send */
    var sendError by mutableStateOf<Map<String, String>>(emptyMap()); private set
    /** texts of the outbox whose first send is on its way: client ids */
    private var going by mutableStateOf<Set<String>>(emptySet())
    private var replaying by mutableStateOf<Set<String>>(emptySet())
    private var flushing = false
    private fun hubKey() = link?.let { Pairing.key(it) }
    private fun outboxFile() = java.io.File(app.filesDir, "outbox-v1.json")
    private val forgottenBeforeRead = hashSetOf<String>()
    private var outboxWritable = false
    private fun keepOutbox(o: Outbox) {
        if (o == outbox) return
        outbox = o
        if (outboxRead.isCompleted) writeOutbox()
    }
    private fun writeOutbox() {
        if (!outboxWritable) return
        val o = outbox
        runCatching { val f = outboxFile(); val tmp = java.io.File(f.path + ".tmp"); tmp.writeText(o.encode()); tmp.renameTo(f) }
    }
    fun outboxRows(tid: String): List<QRow> = hubKey()?.let { outbox.rows(it, tid, going + replaying) } ?: emptyList()
    /** Edit or Remove on an Unsent row of this phone's: out of the outbox; Edit puts the text into the draft. */
    private fun outboxAct(tid: String, b: QButton) {
        val it = outbox.item(b.value) ?: return
        if (it.hub != hubKey() || it.thread != tid || b.value in going || b.value in replaying) return
        keepOutbox(outbox.remove(b.value))
        if (b.action == Outbox.EDIT) backToDraft(tid, it.text)
    }
    private fun refused(tid: String, text: String, why: String, reply: Map<String, String>? = null) {
        sendError = sendError + (tid to why)
        // what it answered comes back over the draft too
        val id = reply?.get("id"); val rt = reply?.get("text")
        if (id != null && rt != null && tid !in replying) replying = replying + (tid to DReplyRef(id, rt, (entries[tid] ?: emptyList()).firstOrNull { it.id == id }?.kind ?: "assistant"))
        backToDraft(tid, text)
    }
    /** Words come back into this thread's draft, whatever is on show. */
    internal fun backToDraft(tid: String, text: String) {
        val t = Outbox.draft(field(tid).text, text)
        setField(tid, TextFieldValue(t, androidx.compose.ui.text.TextRange(t.length)), typed = false)
    }
    /** One of the outbox to the hub. False: no answer, it stays. */
    private suspend fun sendKept(it: OItem): Boolean {
        if (it.clientId in replaying) return false
        replaying = replaying + it.clientId
        return try { replay(it) } finally { replaying = replaying - it.clientId }
    }
    private suspend fun replay(it: OItem): Boolean {
        if (entries[it.thread]?.any { e -> e.id == it.clientId } == true) { keepOutbox(outbox.sent(it.clientId)); return true } // the hub has it
        try {
            val r = call("message.send", it.request())
            keepOutbox(outbox.sent(it.clientId))
            r.optJSONObject("entry")?.let(::parseEntry)?.let { e -> put(e, it.thread) }
            if (has("queue")) runCatching { loadQueue(it.thread) }
        } catch (e: Refused) {
            if (restarting != null) return false // a hub on its way out: the next connect goes on
            keepOutbox(outbox.remove(it.clientId)); refused(it.thread, it.text, e.message ?: Msg.android_hub_refused, it.replyTo)
        } catch (e: CancellationException) { throw e } catch (e: Exception) { return false }
        return true
    }
    private suspend fun flushOutbox(g: Int) {
        if (!outboxRead.isCompleted || flushing) return
        flushing = true
        try {
            while (g == gen && conn == Conn.ONLINE) {
                val hub = hubKey() ?: break
                if (!sendKept(outbox.next(hub, lanes.busy, going) ?: break)) break // the socket went again: the rest waits for the next connect
            }
        } finally { flushing = false }
    }
    fun answer(tid: String, ask: String, option: String) = scope.launch {
        try {
            val item = (entries[tid] ?: emptyList()).firstOrNull { it.ask?.id == ask }?.ask
            val chosen = item?.options?.firstOrNull { it.id == option }
            if (item != null && item.authServer.isNotEmpty() && chosen != null && chosen.authAction.isNotEmpty()) {
                val r = call("mcp.page.act", JSONObject()
                    .put("action", chosen.authAction)
                    .put("value", item.authServer)
                    .put("ui", JSONObject())
                    .put("fields", JSONObject())
                    .put("callback_mode", "mobile")
                    .put("mobile_scheme", BuildConfig.URL_SCHEME))
                val authUrl = r.optString("open_url")
                if (authUrl.isNotEmpty() && PageRow.webUrl(authUrl) && ::app.isInitialized) {
                    val uri = android.net.Uri.parse(authUrl)
                    val customTab = android.content.Intent(android.content.Intent.ACTION_VIEW, uri).apply {
                        addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
                        putExtras(android.os.Bundle().apply { putBinder("android.support.customtabs.extra.SESSION", null) })
                    }
                    runCatching { app.startActivity(customTab) }.onFailure {
                        runCatching { app.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, uri).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) }
                    }
                }
                return@launch
            }
            val box = box(BoxDraft.ask(tid, ask))
            call("ask.answer", JSONObject().put("thread", tid).put("ask", ask).put("answer", option))
            setDraft(box, "") // the words typed for it go with the hub's yes, not before
            entries = entries + (tid to (entries[tid] ?: emptyList()).map { if (it.ask?.id == ask) it.copy(ask = it.ask.copy(state = "answered", answered = option)) else it })
        } catch (e: Exception) { failure = e.message ?: "" }
    }
    /** The hub removed a message (`entry.removed`, or this phone's own delete answered): it leaves the thread's entries and the cache. */
    private fun dropEntry(tid: String, id: String) {
        val l = entries[tid] ?: return; val n = MessageDelete.without(l, id) { it.id }
        if (n !== l) { entries = entries + (tid to n); save() }
    }
    /** Delete message, confirmed (feature `delete`): the hub deletes it everywhere and says why when it does not: its sentence is the note over the
     *  screen (`say`). `failure` is drawn only while offline, so a refusal put there was never seen. */
    fun deleteMessage(tid: String, id: String) = scope.launch {
        try { call("message.delete", JSONObject(MessageDelete.param(tid, id))); dropEntry(tid, id) } catch (e: Exception) { say(MessageDelete.refusal(e.message ?: "", post = false)) }
    }
    /** A room's posts changed by a delete: the open room reads them again. */
    var roomPostsMoved by mutableStateOf(0); private set
    /** Delete post, confirmed: the hub deletes it everywhere; a refusal is its sentence, in the note over the screen (`say`), as the desktop and the web show it. */
    suspend fun roomPostDelete(room: String, id: String) {
        try { call("room.post.delete", JSONObject(MessageDelete.postParam(room, id))); roomPostsMoved++ } catch (e: Exception) { say(MessageDelete.refusal(e.message ?: "", post = true)) }
    }
    /** A user message's Restore to before this, confirmed: the hub restores the project and says so in the thread. */
    fun restore(tid: String, r: DRestore) = scope.launch {
        try { call("thread.restore", JSONObject().put("thread", tid).put("turn", r.turn).put("commit", r.commit)) } catch (e: Exception) { refused(e) }
    }
    fun interrupt(tid: String) { scope.launch { runCatching { call("turn.interrupt", JSONObject().put("thread", tid)) } } }
    suspend fun addProject(path: String): DProject {
        val p = parseProject(call("project.add", JSONObject().put("path", path)).getJSONObject("project"))
        projects = (projects.filter { it.id != p.id } + p).sortedByDescending { it.updatedAt }
        // the Bench draws the hub's sections, not `projects`: ask for them again so the new project is listed at once
        scope.launch { loadSections() }
        return p
    }
    /** The place of the chats that belong to no project (the hub's `sidebar::CHATS`): `thread.create` with it starts one, in a folder of its own. */
    const val CHATS = "chats"
    /** `images`: the pictures of the first message (New thread's Attach and Draw), sent with it as a reply's are (`attachments`). */
    suspend fun createThread(project: String, text: String, choice: DNewThreadChoice = DNewThreadChoice(), images: List<ByteArray> = emptyList(), box: String = ""): DThread {
        val (id, samePics) = if (box.isEmpty()) UUID.randomUUID().toString() to true else BoxDraft.start(box, images.map { it.size }, ::draft, ::setDraft) { UUID.randomUUID().toString() }
        val p = choice.into(JSONObject().put("project", project).put("clientId", id), skipEmpty = true)
        if (text.isNotBlank()) p.put("text", text.trim())
        if (images.isNotEmpty()) p.put("attachments", attachmentsJson(images))
        if (box.isNotEmpty()) starting = starting + box
        val r = try { call("thread.create", p) } finally { starting = starting - box }
        val t = parseThread(r.getJSONObject("thread")); upsert(t)
        if (r.has("text")) { // made at an earlier Start whose answer was lost: what was changed since is not in it, so it waits in the thread's composer
            val mine = BoxDraft.left(text, r.optString("text")); val there = draft(t.id).trimEnd()
            if (mine != null) setField(t.id, TextFieldValue(if (there.isEmpty()) mine else there + "\n\n" + mine), typed = false)
            if (mine != null || !samePics) pendingImages(t.id).addAll(images)
        }
        return t
    }
    // ---- New thread's Start, kept until the hub has answered it (StartWait): it goes at once, or when the phone is connected again
    private var waitMoved by mutableStateOf(0)
    private val waitPics = HashMap<String, List<ByteArray>>()
    /** how a Start ended, for its page: the thread, or the hub's refusal */
    data class StartEnd(val box: String, val thread: String, val refusal: String)
    var startEnd by mutableStateOf<StartEnd?>(null); private set
    fun waiting(box: String): StartWait? { waitMoved; return StartWait.decode(draft(BoxDraft.waitKey(box))) }
    fun waitPictures(box: String): List<ByteArray> = waitPics[box] ?: emptyList()
    private fun keepWait(box: String, w: StartWait?) { setDraft(BoxDraft.waitKey(box), w?.encode() ?: ""); if (w == null) waitPics.remove(box); waitMoved++ }
    private fun pairingMark(): String = java.security.MessageDigest.getInstance("SHA-256").digest((link?.let { Pairing.token(it) } ?: "").toByteArray()).take(8).joinToString("") { "%02x".format(it) }
    /** the Start kept for this box goes by itself; false: there is none, or its page asks */
    fun goesByItself(box: String): Boolean = waiting(box)?.goes(System.currentTimeMillis(), pairingMark(), waitPictures(box).map { it.size }, once = conn != Conn.ONLINE || has("startOnce")) == true
    /** The person takes a waiting Start back (Edit, or any change). One on its way is answered; it does not go again. */
    fun takeBack(box: String) { if (waiting(box) != null) keepWait(box, null) }
    fun startSeen(box: String): StartEnd? = startEnd?.takeIf { it.box == box }?.also { startEnd = null }
    /** Start pressed: the box's text, with these. */
    fun start(box: String, project: String, choice: DNewThreadChoice, images: List<ByteArray>) {
        if (box in starting) return
        startSeen(box); waitPics[box] = images
        keepWait(box, StartWait(System.currentTimeMillis(), pairingMark(), project, choice, images.map { it.size }, left = false))
        scope.launch { runStart(box) }
    }
    /** Under the one id of this box, so it is one thread however often it goes. In the client's scope: the page may be left before the answer. */
    private suspend fun runStart(box: String) {
        while (conn == Conn.ONLINE && box !in starting && BoxDraft.of(hubKey() ?: "", listOf(box)).isNotEmpty()) {
            val w = waiting(box) ?: return; val text = draft(box); val images = waitPictures(box)
            keepWait(box, w.copy(left = true))
            try {
                val t = createThread(w.project, text, w.choice, images, box)
                keepWait(box, null); boxSent(box, text); startEnd = StartEnd(box, t.id, ""); return
            } catch (e: Refused) {
                if (restarting != null) return // a hub on its way out: the next connect goes on
                keepWait(box, null); startEnd = StartEnd(box, "", e.message ?: Msg.android_hub_refused); return
            } catch (e: CancellationException) { throw e } catch (e: Exception) {
                if (e.message != Msg.android_hub_noanswer || !goesByItself(box)) return // no line: the next connect goes on
            }
        }
    }
    private fun flushStarts() { for (box in BoxDraft.waiting(hubKey() ?: return, prefs().all.keys.map { it.removePrefix("draft.") })) if (goesByItself(box)) scope.launch { runStart(box) } }
    suspend fun dirs(path: String?): Triple<String, String?, List<String>> {
        val r = call("dirs.list", JSONObject().apply { if (path != null) put("path", path) })
        return Triple(r.optString("path"), if (r.isNull("parent")) null else r.optString("parent"), r.optJSONArray("dirs")?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList())
    }
    fun draft(tid: String) = prefs().getString("draft.$tid", "") ?: ""
    // the composer's text with its caret, kept per thread: dictation edits it from the hub's frames whether or not the thread is on screen
    private val fields = mutableStateMapOf<String, TextFieldValue>()
    fun field(tid: String): TextFieldValue = fields[tid] ?: TextFieldValue(draft(tid))
    /** some composer has words in it (the star card waits) */
    fun typing() = fields.values.any { it.text.isNotBlank() }
    fun setField(tid: String, v: TextFieldValue, typed: Boolean = true) {
        val old = field(tid).text; fields[tid] = v; setDraft(tid, v.text)
        if (typed && old != v.text) DataVoice.typed(tid, old, v.text)
    }
    /** The draft key of a text field that belongs to no thread (a new thread's text): this computer's, so another one never shows it. */
    fun box(what: String) = BoxDraft.key(hubKey() ?: "", what)
    /** boxes whose Start is on its way, also when their page was left */
    var starting by mutableStateOf(emptySet<String>()); private set
    /** Typed in New thread; `busy`: the page itself is starting one. */
    fun typedNew(box: String, old: String, new: String, busy: Boolean) {
        if (new != old) takeBack(box)
        if (BoxDraft.emptied(old, new, busy || box in starting)) setDraft(BoxDraft.idKey(box), "")
        setDraft(box, new)
    }
    /** A sent box is emptied, unless the person wrote on meanwhile; the next Start is a new one. */
    fun boxSent(box: String, text: String) { setDraft(BoxDraft.idKey(box), ""); if (draft(box) == text) setDraft(box, "") }
    /** A question with words typed for it is closed; answers the words that stay with it (""), which its card shows. */
    fun askClosed(tid: String, box: String, answered: String?): String {
        val words = draft(box); if (words.isBlank()) return ""
        val to = BoxDraft.closed(answered, field(tid).text)
        if (to == BoxDraft.Closed.STAY) return words
        // one write takes them from the question and puts them in the field: they never come twice, and are never in neither
        prefs().edit().apply { remove("draft.$box"); if (to == BoxDraft.Closed.FIELD) putString("draft.$tid", words) }.apply()
        if (to == BoxDraft.Closed.FIELD) setField(tid, TextFieldValue(words, androidx.compose.ui.text.TextRange(words.length)), typed = false)
        return ""
    }
    /** A thread's newest page is fresh from the hub (never the phone's own copy, never an older part): words typed for a question it no longer has go to the message field, or stay for a later page when that has words of its own. */
    private fun asksClosedAway(tid: String) {
        val keys = prefs().all.keys.filter { it.startsWith("draft.") }.map { it.removePrefix("draft.") }
        BoxDraft.closedAway(hubKey() ?: return, tid, entries[tid].orEmpty().mapNotNull { it.ask?.id }, keys).forEach { askClosed(tid, it, null) }
    }
    private fun forgetBoxes(hub: String) = prefs().edit().apply { BoxDraft.of(hub, prefs().all.keys.map { it.removePrefix("draft.") }).forEach { remove("draft.$it") } }.apply()
    fun setDraft(tid: String, t: String) { prefs().edit().apply { if (t.isEmpty()) remove("draft.$tid") else putString("draft.$tid", t) }.apply() }

    // ---- the Hub screen: plain HTTP from the pairing alone, whatever the socket is doing
    fun hubHttp(): HubHttp? { val l = link ?: return null; return HubHttp(Pairing.http(l, "", token = false) ?: return null, Pairing.token(l)) }
    fun heardNotice(n: HubNotice) { notice = n }
    // ---- the composer's own commands (feature commands): the hub runs them, the draft stays until it said yes
    /** The command this draft is, by the hub's own rule (session/composer.rs command_is): the word alone, or followed by a space or a new line. */
    fun commandOf(draft: String): Word? {
        val lead = draft.trimStart()
        return commands.firstOrNull { w -> lead.startsWith(w.word) && lead.substring(w.word.length).let { r -> r.isEmpty() || r[0].isWhitespace() } }
    }
    /** Runs it; throws the hub's plain words when it cannot. The answer's `kind` is what became of it. */
    suspend fun runCommand(tid: String, text: String, images: List<ByteArray> = emptyList(), files: List<DAttachedFile> = emptyList()): JSONObject {
        // `exists`: this app offers Add existing on a folder /project found not empty (the answer's kind "exists")
        val p = JSONObject().put("thread", tid).put("text", DAttachedFile.join(text, files)).put("exists", true)
        val r = if (images.isEmpty()) call("composer.run", p) else runWithPictures(tid, p, images)
        if (r.optString("kind") == "btw") btw = btw + (tid to Btw(r.optString("q"), r.optString("a").ifEmpty { Msg.android_thinking }))
        return r
    }
    /** Delete also closes the terminals open in the thread (feature `deleteTerms`); an older computer leaves them running. */
    fun deleteClosesTerms() = has("deleteTerms")
    /** Whether this command takes what is attached along: `/spawn`, on a hub that knows it. */
    fun takesFiles(word: Word?) = word?.word == "/spawn" && has("spawnAttachments")
    /** The draft's pictures by the keys they went up under, else inside the request. Refused, they are the draft's again. */
    private suspend fun runWithPictures(tid: String, p: JSONObject, images: List<ByteArray>): JSONObject {
        val up = if (conn == Conn.ONLINE) takeUploads(tid, images) else null
        var again = false
        try {
            while (true) {
                up?.forEach { it.settled() }
                val keyed = up?.takeIf { us -> us.all { it.state == PictureUpload.State.THERE } }
                p.put("attachments", keyed?.let(::keysJson) ?: attachmentsJson(images))
                try { return call("composer.run", p).also { up?.let(uploads::release) } }
                catch (e: Refused) { if (e.code != "attachment.gone" || again || keyed == null) throw e; again = true; keyed.forEach(uploads::again) }
            }
        } catch (e: Exception) { up?.let(uploads::giveBack); throw e }
    }
    private fun keysJson(keys: List<PictureUpload>) = JSONArray(keys.map { JSONObject().put("key", it.key).put("name", it.name).put("mime", it.mime).put("bytes", it.bytes.size) })
    fun closeBtw(tid: String) { btw = btw - tid }
    suspend fun saveSecret(tid: String, name: String, value: String, purpose: String) { call("secret.set", JSONObject().put("name", name).put("value", value).put("purpose", purpose).put("thread", tid)); refreshSecretAsks(tid) }
    suspend fun dismissSecret(tid: String, name: String) { call("secret.dismiss", JSONObject().put("name", name)); refreshSecretAsks(tid) }
    suspend fun refreshSecretAsks(tid: String) {
        if (!has("commands") || tid.isEmpty()) return
        val a = runCatching { call("secret.asks", JSONObject().put("thread", tid)).optJSONArray("asks") }.getOrNull() ?: return
        secretAsks = secretAsks + (tid to (0 until a.length()).map { val x = a.getJSONObject(it); SecretAsk(x.optString("name"), x.optString("purpose")) })
    }

    // ---- the hub's additions to data/1 (features actions, search, models, mentions, bots, notify)
    fun has(f: String) = f in features
    var openFromIntent by mutableStateOf<String?>(null)
    var openSubFromIntent by mutableStateOf<Pair<String, String>?>(null)
    var openRoomFromIntent by mutableStateOf<String?>(null)
    var openSettingsSection by mutableStateOf<String?>(null)
    var pushNavSeq by mutableStateOf(0)
    /** A tapped link the hub resolved (DataLinks.kt): the root screen opens it. A link that opens nothing leaves a short note; a project link scrolls the list to it. */
    var linkTarget by mutableStateOf<LinkTarget?>(null)
    /** `/project` alone in a composer: DataRoot opens the Add project screen. */
    var openAddProject by mutableStateOf(false)
    var linkNote by mutableStateOf("")
    /** New folder… waits for its name (DataSections.kt `NewFolderAsk`): the menu item's value, "" when nothing is asked */
    var folderAsk by mutableStateOf("")
    var focusProject by mutableStateOf("")
    /** An account whose sign-in an alert's tap (or backplane://account/<id>) opens. */
    var openAccount by mutableStateOf<String?>(null)
    // a tapped notification's approval: the thread scrolls to it once it is loaded
    var pendingAsk by mutableStateOf("")
    /** Debug builds: the viewer tab the opened thread's viewer starts on (the intent's `vtab`). */
    var openViewerTab: String? = null
    val plots = PlotStore()
    internal val browserPanes = mutableSetOf<BrowserPane>()
    internal val browserGeneration get() = gen
    var foreground by mutableStateOf(true)
    fun threadAct(tid: String, action: String, title: String = "") = scope.launch {
        try {
            val p = JSONObject().put("thread", tid).put("action", action); if (title.isNotEmpty()) p.put("title", title)
            val r = call("thread.act", p)
            if (action == "delete") forgetThread(tid)
            else r.optJSONObject("thread")?.let { upsert(parseThread(it)) }
        } catch (e: Exception) { refused(e) }
    }
    /** Fork thread (feature `fork`): the hub makes a thread that starts from this one's conversation; `opened` gets it, to go there. */
    fun forkThread(tid: String, opened: (String) -> Unit) = scope.launch {
        try { call("thread.act", JSONObject().put("thread", tid).put("action", "fork")).optJSONObject("thread")?.let { val t = parseThread(it); upsert(t); opened(t.id) } }
        catch (e: Exception) { failure = e.message ?: "" }
    }
    /** Back to the original (a fork, data/1 `forkOf`): the hub hands the fork's work to the thread it came from, with that thread's next message; `done` then opens it. */
    fun backToOriginal(tid: String, done: () -> Unit) = scope.launch {
        try { call("thread.act", JSONObject().put("thread", tid).put("action", "back")); done() } catch (e: Exception) { failure = e.message ?: "" }
    }
    suspend fun badgeList(): JSONObject = call("badge.list", JSONObject())
    /** [shown]: where a refusal is shown instead of the note, for a sheet that would cover it. */
    fun projectAct(id: String, action: String, title: String = "", value: String = "", shown: ((String) -> Unit)? = null) = scope.launch {
        try {
            call("project.act", JSONObject().put("project", id).put("action", action).apply { if (title.isNotEmpty()) put("title", title); if (value.isNotEmpty()) put("value", value) })
            if (action == "remove") { projects = projects.filter { it.id != id }; threads = threads.filter { it.project != id }; loadSections() } else refresh()
        } catch (e: Exception) { if (shown != null && e !is kotlinx.coroutines.CancellationException) shown(why(e)) else refused(e) }
    }
    // `search`: threads and projects by title, and what was said (`messages`, newest first, at most 3 a thread; an older hub sends none)
    data class MsgHit(val thread: String, val title: String, val project: String, val msg: String, val role: String, val text: String, val at: Long)
    data class Found(val threads: List<DThread>, val projects: List<DProject>, val messages: List<MsgHit>)
    suspend fun search(q: String): Found {
        val r = call("search", JSONObject().put("q", q))
        val a = r.optJSONArray("messages")
        val msgs = if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { MsgHit(it.optString("thread"), it.optString("title"), it.optString("project"), it.optString("msg"), it.optString("role"), it.optString("text"), it.optLong("at")) }
        return Found(parseThreads(r.optJSONArray("threads")), parseProjects(r.optJSONArray("projects")), msgs)
    }
    /** A message the thread screen goes to once it opens (a tapped message hit on the home search), marked there. */
    var pendingMsg by mutableStateOf("")
    // `find` (feature find): every message of one thread with every word of `q`, oldest first, for the find bar
    data class FindRes(val q: String, val matches: List<Hit>, val total: Int, val more: Boolean)
    suspend fun find(tid: String, q: String): FindRes {
        val r = call("find", JSONObject().put("thread", tid).put("q", q)); val a = r.optJSONArray("matches")
        val m = if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Hit(it.optString("msg"), it.optString("role"), it.optString("text"), it.optLong("at")) }
        return FindRes(r.optString("q", q), m, r.optInt("total", m.size), r.optBoolean("more"))
    }
    // "Search in thread" (feature search): what was said in one thread with every word of `q`, newest first; `msg` is the entry it is in
    data class Hit(val msg: String, val role: String, val text: String, val at: Long)
    suspend fun searchIn(tid: String, q: String): List<Hit> {
        val a = call("search", JSONObject().put("q", q).put("thread", tid).put("limit", 60)).optJSONArray("messages") ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Hit(it.optString("msg"), it.optString("role"), it.optString("text"), it.optLong("at").let { t -> if (t in 1 until 100_000_000_000) t * 1000 else t }) } // an older hub said seconds
    }
    // Buy it (feature buy): the desktop header's button for this thread (the hub's words), null when there is nothing to buy; a press makes the buy thread, which the app opens
    data class Buy(val label: String, val tip: String, val thread: String = "", val leadDays: Int = 0, val estimateWarnings: String = "")
    /** Buy it on a project's page: the hub's button for the project, naming the thread it buys from (`thread.buy {project}`); null when there is nothing to buy. */
    /** The top of a project's page (feature "projectcard"): its goal and its boards by name; null from a hub without it. */
    data class ProjectCard(val goal: String, val boards: List<String>, val leadDays: Int = 0, val estimateWarnings: String = "")
    /** A project's goal and notes as written (`.backplane/intent.md`, feature `projecthome`'s `project.home`); "" when there are none. */
    suspend fun projectIntent(project: String): String = if (!has("projecthome")) "" else call("project.home", JSONObject().put("project", project)).optString("intent")
    /** A project's board files (paths from its root, the project's own first; `project.home`), as the desktop's project page lists them. */
    suspend fun projectBoards(project: String): List<String> = if (!has("projecthome")) emptyList() else
        call("project.home", JSONObject().put("project", project)).optJSONArray("boards")?.let { a -> (0 until a.length()).map { a.optString(it) }.filter { it.isNotEmpty() } }.orEmpty()
    suspend fun projectCard(project: String): ProjectCard? {
        if (!has("projectcard")) return null
        val o = call("project.card", JSONObject().put("project", project))
        return ProjectCard(
            o.optString("goal"),
            o.optJSONArray("boards")?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty().filter { it.isNotEmpty() },
            o.optInt("lead_days", 0).coerceAtLeast(0),
            o.optString("estimate_warnings"),
        )
    }
    suspend fun buyOfProject(project: String): Buy? {
        if (!has("buy")) return null
        val o = call("thread.buy", JSONObject().put("project", project)).optJSONObject("buy") ?: return null
        val th = o.optString("thread"); if (th.isEmpty()) return null
        return Buy(o.optString("label").ifEmpty { "Buy it" }, o.optString("tip"), th, o.optInt("lead_days", 0).coerceAtLeast(0), o.optString("estimate_warnings"))
    }
    suspend fun buyOf(tid: String): Buy? {
        if (!has("buy")) return null
        val o = call("thread.buy", JSONObject().put("thread", tid)).optJSONObject("buy") ?: return null
        return Buy(o.optString("label").ifEmpty { "Buy it" }, o.optString("tip"), "", o.optInt("lead_days", 0).coerceAtLeast(0), o.optString("estimate_warnings"))
    }
    suspend fun buy(tid: String): String = call("order.buy", JSONObject().put("thread", tid)).optString("thread")
    // what waits for the agent (feature queue): the desktop's strip over the composer, rows and buttons as the hub has them; read again on the thread's pushes and after a send
    var queues by mutableStateOf<Map<String, List<QRow>>>(emptyMap()); private set
    suspend fun loadQueue(tid: String) {
        if (!has("queue")) return
        val rows = QRow.list(call("thread.queue", JSONObject().put("thread", tid)).optJSONArray("rows"))
        updateQueue(tid, rows)
    }
    private fun updateQueue(tid: String, rows: List<QRow>) {
        queues = if (rows.isEmpty()) queues - tid else queues + (tid to rows)
    }
    /** why a queue row's button did nothing, shown under the strip until the next press */
    var queueError by mutableStateOf<Map<String, String>>(emptyMap()); private set
    /** A queue row's button. In the client's own scope: the hub takes the message out before it answers, and the person may have left the thread by then. */
    fun queuePress(tid: String, b: QButton) {
        queueError = queueError - tid
        if (Outbox.isOwn(b.action)) return outboxAct(tid, b)
        scope.launch { try { queueAct(tid, b) } catch (e: Exception) { queueError = queueError + (tid to (e.message ?: "")) } }
    }
    /** q-edit and o-edit answer the message's text (it left the queue, or the far outbox): into this thread's draft at once, before anything else is asked. */
    private suspend fun queueAct(tid: String, b: QButton) {
        val row = queues[tid]?.firstOrNull { b in it.buttons }
        val r = call("queue.act", JSONObject().put("thread", tid).put("action", b.action).put("value", b.value))
        // (a null `text` is a message that was no longer there)
        val words = if (r.isNull("text")) "" else r.optString("text")
        if (b.action.endsWith("-edit") && words.isNotEmpty()) backToDraft(tid, words)
        if (row != null && (b.action == "o-remove" || b.action == "o-edit")) {
            entries = entries + (tid to entries[tid].orEmpty().filterNot { it.id == row.msg || it.clientId == row.msg })
            updateQueue(tid, queues[tid].orEmpty().filterNot { it.msg == row.msg })
            save()
        }
        runCatching { loadQueue(tid) }
    }
    // a buy thread's Order card (feature order): the hub's, drawn as it says; null for any other thread
    data class OrderStep(val label: String, val mark: String)
    // a board's specs as the hub says them before Buy now: its name and (label, value) rows, English words drawn through Tr.t
    data class OrderSpec(val name: String, val rows: List<Pair<String, String>>)
    data class Order(
        val name: String,
        val steps: List<OrderStep>,
        val line: String,
        val waiting: Boolean,
        val total: String,
        val customs: String,
        val pay: String,
        val label: String,
        val leadDays: Int = 0,
        val estimateWarnings: String = "",
        val specs: List<OrderSpec> = emptyList(),
        val requote: Boolean = false,
        val stale: Boolean = false,
        val requoteText: String = "",
        val cancellable: Boolean = false,
        val dismissable: Boolean = false
    ) {
        val canPay: Boolean get() = pay.startsWith("https://") || pay.startsWith("http://")
        val canCancelOrDismiss: Boolean get() = cancellable || dismissable
        val cancelNeedsConfirm: Boolean get() = cancellable
        fun requotePrompt(): String = requoteText.ifEmpty { if (stale) REQUOTE_STALE_TEXT else REQUOTE_UNAVAILABLE_TEXT }
        /** Ordered action buttons for the card: Re-quote comes first as primary ahead of Buy when stale. */
        fun actions(): List<Pair<String, Boolean>> = buildList {
            if (requote) add("requote" to true)
            if (canPay) add("pay" to !requote)
        }
        companion object {
            const val REQUOTE_UNAVAILABLE_TEXT = "Make a new quote: the parts could not be priced a moment ago (sourcing was unavailable); nothing needs to change on the board."
            const val REQUOTE_STALE_TEXT = "Export the latest design files and make a new quote: the design changed after the last quote."
            fun of(o: JSONObject): Order {
                val st = o.optJSONArray("steps")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { OrderStep(it.optString("label"), it.optString("mark")) } } ?: emptyList()
                val warns = o.optString("estimate_warnings").ifEmpty {
                    o.optJSONArray("warnings")?.let { a ->
                        (0 until a.length()).mapNotNull { a.optString(it).trim().takeIf(String::isNotEmpty) }.distinct().joinToString("; ")
                    } ?: ""
                }
                val specs = o.optJSONArray("specs")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { b ->
                    OrderSpec(b.optString("name"), b.optJSONArray("rows")?.let { r -> (0 until r.length()).mapNotNull { r.optJSONObject(it) }.map { x -> x.optString("label") to x.optString("value") } } ?: emptyList())
                } } ?: emptyList()
                return Order(
                    o.optString("name"), st, o.optString("line"), o.optBoolean("waiting"), o.optString("total"), o.optString("customs"), o.optString("pay"), o.optString("label"),
                    o.optInt("lead_days", 0).coerceAtLeast(0), warns, specs,
                    o.optBoolean("requote", false), o.optBoolean("stale", false), o.optString("requote_text"),
                    o.optBoolean("cancellable", false), o.optBoolean("dismissable", false)
                )
            }
        }
    }
    suspend fun order(tid: String): Order? {
        val o = call("thread.order", JSONObject().put("thread", tid)).optJSONObject("order") ?: return null
        return Order.of(o)
    }
    suspend fun cancelOrder(tid: String) {
        call("order.cancel", JSONObject().put("thread", tid))
    }
    // the review bar (feature reviewmode, #1305): the hub's, drawn as it says; null while the thread is no review. The button is the same `thread.review` with `on`
    suspend fun review(tid: String): DReviewBar? = DReviewBar.of(call("thread.review", JSONObject().put("thread", tid)).optJSONObject("review"))
    suspend fun reviewSet(tid: String, on: Boolean): DReviewBar? = DReviewBar.of(call("thread.review", JSONObject().put("thread", tid).put("on", on)).optJSONObject("review"))
    suspend fun picker(thread: String?, choice: DNewThreadChoice = DNewThreadChoice()): DPicker {
        val p = choice.into(JSONObject()); if (thread != null) p.put("thread", thread)
        return parsePicker(call("thread.picker", p).getJSONObject("picker"))
    }
    suspend fun pick(tid: String, action: String, value: String) { call("thread.pick", JSONObject().put("thread", tid).put("action", action).put("value", value)).optJSONObject("thread")?.let { upsert(parseThread(it)) } }
    /** A model and its agent in one request: the same agent takes the model for its next turn, another one is a switch between turns (the hub refuses it
     *  while a turn runs, and its words are the error). Effort and account stay the hub's to settle, as with the full picker's presses. */
    suspend fun switchModel(tid: String, provider: String, model: String) { call("thread.model", JSONObject().put("thread", tid).put("provider", provider).put("model", model)).optJSONObject("thread")?.let { upsert(parseThread(it)) } }
    /** The full picker's answer: every agent with its models, what is in force and the stars (ModelDeck.kt). Asking changes nothing. */
    suspend fun modelDeck(thread: String?, choice: DNewThreadChoice = DNewThreadChoice()): ModelDeck {
        val p = choice.into(JSONObject()); if (thread != null) p.put("thread", thread)
        return parseDeck(call("thread.picker", p).getJSONObject("picker"))
    }
    /** The picker's Set: agent, model, effort, speed and approvals in one request. An older hub takes the agent and its model in one, and then the rest. */
    suspend fun setModel(tid: String, deck: ModelDeck, to: DeckPick) {
        val steps = deck.steps(to)
        if (steps.isNotEmpty() && has("modelSet")) {
            val p = JSONObject().put("thread", tid); deck.request(to).forEach { (k, v) -> p.put(k, v) }
            call("thread.model", p).optJSONObject("thread")?.let { upsert(parseThread(it)) }
        } else for ((action, value) in steps) { if (action == "switch") switchModel(tid, to.provider, value) else pick(tid, action, value) }
        if (to.provider == deck.now.provider && to.account != deck.now.account) pick(tid, "account", to.account)
    }
    // the starred models as last listed, by whose models a thread runs on: this hub's, or the linked machine's it lives on (`<link>~<id>`)
    private val favorites = HashMap<String, List<DFavorite>>()
    private fun modelsPlace(tid: String) = usingKey + "|" + if ('~' in tid) tid.substringBefore('~') else ""
    /** The favorites for a thread as last listed, the model it is on now marked; null before the hub has listed any. */
    fun favoriteRows(tid: String): List<FavoriteRow>? {
        val t = threads.firstOrNull { it.id == tid }
        return favorites[modelsPlace(tid)]?.let { FavoriteRow.list(it, t?.provider ?: "", t?.model ?: "") }
    }
    suspend fun loadFavorites(tid: String) { val place = modelsPlace(tid); favorites[place] = picker(tid).favorites ?: emptyList() }
    /** Starred or not, on every machine and client (`models.favorites`). */
    suspend fun star(provider: String, model: String, on: Boolean) { call("models.favorite", JSONObject().put("provider", provider).put("model", model).put("on", on)) }
    /** The stars changed, here or on another client: a list with others is asked for again at the next hold. */
    private fun heardFavorites(a: org.json.JSONArray?) { if (a == null) return; val keys = (0 until a.length()).map { a.optString(it) }; favorites.values.removeAll { l -> l.map { it.key } != keys } }
    suspend fun setPlanMode(tid: String, target: PlanModeTarget) {
        val cur = threads.firstOrNull { it.id == tid }?.planMode
        when (target) {
            PlanModeTarget.OFF -> {
                if (cur?.interaction == "plan") pick(tid, "interaction", "default")
                call("thread.planonce", JSONObject().put("thread", tid).put("on", false)).optJSONObject("thread")?.let { upsert(parseThread(it)) }
            }
            PlanModeTarget.ONCE -> {
                if (cur?.interaction == "plan") pick(tid, "interaction", "default")
                call("thread.planonce", JSONObject().put("thread", tid).put("on", true)).optJSONObject("thread")?.let { upsert(parseThread(it)) }
            }
            PlanModeTarget.ALWAYS -> {
                if (cur?.once == true) {
                    call("thread.planonce", JSONObject().put("thread", tid).put("on", false)).optJSONObject("thread")?.let { upsert(parseThread(it)) }
                }
                pick(tid, "interaction", "plan")
            }
        }
    }
    /** `word`: what goes in the draft, the desktop's word (`>bom-review`, `%demo`), which /give and the reference cards read; "" from an older hub. */
    data class Mention(val sigil: String, val id: String, val label: String, val detail: String, val word: String = "", val online: Boolean? = null, val local: Boolean = false)
    /** `thread`: whose skills a `$` word is looked up in (the hub's list is the thread's agent's). */
    suspend fun mentions(q: String, kind: String, thread: String = "", before: String = ""): List<Mention> {
        val a = call("mentions.list", JSONObject().put("q", q).put("kind", kind).put("limit", 8).also {
            if (thread.isNotEmpty()) it.put("thread", thread)
            if ((kind == "%" || kind == ">") && '~' in before) it.put("before", before)
        }).optJSONArray("items") ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Mention(it.optString("sigil"), it.optString("id"), it.optString("label"), it.optString("detail"), it.optString("word"), it.opt("online") as? Boolean, it.optBoolean("local")) }
    }
    // ---- pills (feature skillrefs; docs/PHONE-DATA.md, Pills)
    /** The reference words of `text` (every sigil) as the hub resolves them in this thread (`mentions.resolve`): each once, in a sent message's `refs` shape. */
    suspend fun mentionsResolve(tid: String, text: String): List<DPillRef> =
        parsePillRefs(call("mentions.resolve", JSONObject().put("thread", tid).put("text", text)).optJSONArray("refs"))
    // what the hub said of a draft's reference words, per thread: the word's ref, or null when it gave none (the word stays text). Forgotten
    // when the thread's screen closes and with the connection, so a skill installed or a thread named since is found.
    private val pillKnown = mutableStateMapOf<String, Map<String, DPillRef?>>()
    fun pillRefs(tid: String): Map<String, DPillRef?> = pillKnown[tid] ?: emptyMap()
    fun pillLearn(tid: String, refs: Map<String, DPillRef?>) { if (refs.isNotEmpty()) pillKnown[tid] = pillRefs(tid) + refs }
    fun pillForget(tid: String) { pillKnown.remove(tid) }
    /**
     * Asks the hub about the draft's reference words it has no answer for yet: only those words go (a long draft costs nothing), and a word
     * the hub gives no ref for (`$HOME`, `#5`, `@nobody`) is kept as null so it is not asked again.
     */
    suspend fun pillResolve(tid: String, tokens: List<PillToken>, ask: List<String>) {
        if (!has("skillrefs") || tid.isEmpty() || ask.isEmpty()) return
        val query = if (tokens.any { it.word.startsWith('~') }) tokens.joinToString(" ") { it.word } else ask.joinToString(" ")
        val got = mentionsResolve(tid, query).associateBy { it.word }
        pillLearn(tid, ask.associateWith { got[it] })
    }
    /**
     * A word picked from the mention bar is a pill at once: the hub offered it, so it names something. What it is known by until the hub's own
     * word about it is in (asked here: its id, its line) is the row's name; a skill's row is the skill itself.
     */
    fun pillPicked(tid: String, m: Mention) {
        val kind = m.sigil.firstOrNull()?.let(DPillRef::kindOf).orEmpty()
        if (!has("skillrefs") || tid.isEmpty() || kind.isEmpty() || m.word.length < 2 || !m.word.startsWith(m.sigil) || SkillPills.pillTokens(m.word).singleOrNull()?.word != m.word) return
        pillLearn(tid, mapOf(m.word to if (kind == "skill") DPillRef(m.word, kind, "", m.word.drop(1), m.detail, "ok") else DPillRef(m.word, kind, if (kind == "project" || kind == "thread") m.id else "", m.label)))
        // Scoped picks are resolved together by the field. An individual reply could overwrite a later machine choice.
        if (m.sigil == "%" || m.sigil == ">") return
        val g = gen
        scope.launch { runCatching { mentionsResolve(tid, m.word) }.onSuccess { got -> if (g == gen) got.firstOrNull { it.word == m.word }?.let { pillLearn(tid, mapOf(m.word to it)) } } }
    }
    /** `mark`: the short name of the linked machine a bot or room is on ("" for this hub's own) */
    /** `delete`: the hub offers Delete bot for it (a bot of this hub that is not the uberbot). */
    /** `look` (0..72) and `color` ("#rrggbb", "" the coat's own): its cat (feature cats). */
    data class Bot(val id: String, val name: String, val thread: String, val uber: Boolean, val mark: String = "", val note: String = "", val delete: Boolean = false, val look: Int = 0, val color: String = "", val ask: Ask = Ask(), val work: Work = Work(),
        /** who does its long work: "coordinator" hands it to threads of its own, "worker" does it in its chat; "" for a linked machine's bot or an older hub */
        val mode: String = "")
    /** The threads a bot owns, as the hub lists them under it (`bots.list` `work`, docs/BOT-THREADS.md): `few` show, `more` on a press; `key` is what its fold is kept by. */
    data class Work(val rows: List<DSecRow> = emptyList(), val few: Int = 0, val more: Int = 0, val key: String = "", val folded: Boolean = false, val running: Int = 0, val needs: Int = 0, val failed: Int = 0) {
        /** the rows to draw; `all`: "n more" was pressed */
        fun shown(all: Boolean) = if (all) rows else rows.take(few)
        companion object {
            fun of(o: JSONObject?) = if (o == null) Work() else Work(DSecRow.list(o.optJSONArray("rows")), o.optInt("few"), o.optInt("more"), o.optString("key"), o.optBoolean("folded"), o.optInt("running"), o.optInt("needs"), o.optInt("failed"))
        }
    }
    /** Delete bot's confirm as the hub words it (`ask`: the bot by name and what goes with it); empty from an older hub. */
    data class Ask(val title: String = "", val body: String = "", val yes: String = "")
    /** The open chat `open` after a home move: the same bot's thread on its new home (`<link>~<id>` there, or the plain id back here); null when it did not move. */
    /** `known`: the bot that chat was last seen to be (a move lists it gone for a moment between the old home letting go and the new one showing it). */
    fun followed(open: String, known: Bot?, now: List<Bot>): String? {
        val local = { s: String -> s.substringAfterLast('~') }
        val b = known?.takeIf { it.thread == open } ?: return null
        if (now.any { it.thread == open }) return null
        return now.firstOrNull { local(it.id) == local(b.id) && local(it.thread) == local(open) }?.thread
    }
    /** `delete`: the hub offers Delete room for it (a room of this hub). */
    data class Room(val id: String, val name: String, val mark: String = "", val delete: Boolean = false,
        /** the one project it belongs to, whose row lists it; "" for a room of no one project (an older hub sends none) */
        val project: String = "") {
        companion object {
            /** A row of `bots.list`, or of a project's `rooms` in the sections (its id there is `<hub>|<room>`). */
            fun of(o: JSONObject) = Room(o.optString("id").substringAfterLast('|'), o.optString("name"), o.optJSONObject("mark")?.optString("short") ?: "", o.optBoolean("delete"), o.optString("project"))
            fun list(a: JSONArray?): List<Room> = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }.map(::of)
            /** The Crew list's rooms: those of no one project. A project's are under its row ([DSecRow.shownRooms]). */
            fun crew(rooms: List<Room>): List<Room> = rooms.filter { it.project.isEmpty() }
        }
    }
    /** Just paired: once the hub's bots are in, its uberbot's chat opens (phones have no setup; docs/ALWAYS-ON.md, D9). */
    private var uberAfterPair = false
    var bots by mutableStateOf<List<Bot>>(emptyList()); private set
    var rooms by mutableStateOf<List<Room>>(emptyList()); private set
    suspend fun loadBots() {
        val r = call("bots.list")
        open?.let { o -> bots.firstOrNull { it.thread == o }?.let { b -> openBot = b } }
        val nextBots = r.optJSONArray("bots")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Bot(it.optString("id"), it.optString("name"), it.optString("thread"), it.optBoolean("uber"), it.optJSONObject("mark")?.optString("short") ?: "", it.optString("note"), it.optBoolean("delete"), it.optInt("look"), it.optString("color"), it.optJSONObject("ask")?.let { a -> Ask(a.optString("title"), a.optString("body"), a.optString("yes")) } ?: Ask(), Work.of(it.optJSONObject("work")), it.optString("mode")) } } ?: emptyList()
        var changed = false
        if (nextBots != bots) { bots = nextBots; changed = true }
        // the uberbot's chat follows a home move: the same row, the same thread, now drawn from the machine that holds it
        val o = open
        if (o != null) {
            val here = bots.firstOrNull { it.thread == o }
            if (here != null) openBot = here
            else followed(o, openBot, bots)?.let { openBot = null; linkTarget = LinkTarget(LinkTarget.Kind.THREAD, it) }
        }
        val nextRooms = Room.list(r.optJSONArray("rooms"))
        if (nextRooms != rooms) { rooms = nextRooms; changed = true }
        if (uberAfterPair) bots.firstOrNull { it.uber && it.thread.isNotEmpty() }?.let { uberAfterPair = false; linkTarget = LinkTarget(LinkTarget.Kind.THREAD, it.thread) }
        if (changed) save()
    }
    data class Post(val from: String, val text: String, val at: Long, val copy: List<CopyPiece>? = null, val id: String = "", val images: List<String> = emptyList(), val links: List<DNamedLink> = emptyList())
    suspend fun roomPosts(room: String): List<Post> = call("room.posts", JSONObject().put("room", room).put("limit", 60)).optJSONArray("posts")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Post(it.optString("from"), it.optString("text"), it.optLong("at"), parseCopy(it.optJSONArray("copy")), it.optString("id"), SwarmParse.images(it), parseNamedLinks(it.optJSONArray("links"))) } } ?: emptyList()
    suspend fun roomPost(room: String, text: String, images: List<ByteArray> = emptyList(), swarm: Boolean = false) {
        val p = JSONObject().put("room", room).put("text", text).put("clientId", UUID.randomUUID().toString())
        if (images.isNotEmpty()) p.put("attachments", withContext(Dispatchers.Default) { attachmentsJson(images) })
        call(if (swarm) "swarm.post" else "room.post", p)
    }
    /** Delete bot (`bot.delete`; the row asked first): the hub stops its chat, and the list is read again. */
    /** Who does its long work (`bot.mode`), and the list is read again. */
    suspend fun botMode(bot: String, own: Boolean) { call("bot.mode", JSONObject().put("bot", bot).put("mode", if (own) "coordinator" else "worker")); loadBots() }
    suspend fun botDelete(bot: String) { call("bot.delete", JSONObject().put("bot", bot)); loadBots() }
    /** Delete room (`room.delete`; the row asked first), and the list is read again. */
    suspend fun roomDelete(room: String) { call("room.delete", JSONObject().put("room", room)); loadBots() }

    // alerts: only what the hub's gate lets through reaches here (native/host/src/push): all transports share one renderer
    private val alertTag get() = PhonePush.tag(usingKey)
    private fun heardMigrating(m: JSONObject?) { migrating = DMigrateCard.of(m); if (migrating == null) migrateOpen = false }
    /** A press on the card's button: the hub's own onboard.act (setup's buttons). Once the hub has taken a press on a finished card (Continue, Not now, Retry)
     *  that card is over; a running import's frames bring the next one. */
    suspend fun migrateAct(card: DMigrateCard, b: DMigrateButton) {
        call("onboard.act", JSONObject().put("action", b.action).put("value", b.value))
        if (!card.running && migrating == card) { migrating = null; migrateOpen = false }
    }
    /** The notification channels, named in the app's language (again when it changes: a channel keeps its id, its name follows). */
    fun channels() = PhonePush.channels(app)
    private fun notify(o: JSONObject) {
        if (streamer) return
        if (o.has("soundVolume")) notifySoundVolume = o.optInt("soundVolume", notifySoundVolume).coerceIn(0, 100)
        val soundOn = notifySoundEnabled && notifySoundVolume > 0 && o.optBoolean("sound", true)
        if (foreground) {
            if (needsSoundTracker.takeSlot(soundOn)) NotifySound.play(app, volume = notifySoundVolume)
            PhonePush.mark(app, usingKey, o.optString("key"))
            return
        }
        PhonePush.show(app, usingKey, o.put("sound", soundOn))
    }
    /** Apply a parsed notification tap target: switch hub if needed and navigate to the exact feature (thread, sub-chat, approval, room, account, or settings). */
    fun applyPushTarget(target: PushTarget) {
        if (target.hub.isNotEmpty()) openHub(target.hub)
        openFromIntent = null
        openRoomFromIntent = null
        openSubFromIntent = null
        openSettingsSection = null
        pendingAsk = ""
        pushNavSeq += 1
        when {
            target.account.isNotEmpty() -> openAccount = target.account
            target.settings == "accounts" -> openAccounts = true
            target.settings.isNotEmpty() -> openSettingsSection = target.settings
            target.room.isNotEmpty() -> openRoomFromIntent = target.room
            target.thread.isNotEmpty() -> {
                pendingAsk = target.ask
                if (target.sub.isNotEmpty()) openSubFromIntent = target.thread to target.sub
                else openFromIntent = target.thread
            }
            target.botId.isNotEmpty() -> bots.firstOrNull { it.id == target.botId }?.let { openFromIntent = it.thread }
            target.link.startsWith("backplane://") || target.link.startsWith("bpgpui://") -> openLink(target.link, "")
        }
    }
    // what was dealt with leaves this phone, by its key
    private fun cleared(keys: List<String>) { val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager; keys.forEach { nm.cancel(alertTag, it.hashCode()) } }
    var quiet by mutableStateOf(""); private set
    var quietUrgent by mutableStateOf(false); private set
    // what is waiting, on connect and on coming to the front: whatever was dealt with while this phone slept leaves it
    private suspend fun syncPush() {
        if (!has("push")) return
        PhonePush.register(app)?.let { runCatching { call("device.register", it.put("hubKey", usingKey)) } }
        val r = runCatching { call("push.state") }.getOrNull() ?: return
        quiet = r.optString("quiet"); quietUrgent = r.optBoolean("urgent")
        val keys = r.optJSONArray("keys")?.let { a -> (0 until a.length()).map { a.getString(it).hashCode() }.toSet() } ?: emptySet()
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        nm.activeNotifications.filter { it.tag == alertTag && it.id !in keys }.forEach { nm.cancel(alertTag, it.id) }
    }
    fun putQuiet(spec: String) { quiet = spec; scope.launch { runCatching { call("push.prefs", JSONObject().put("notify.quiet", spec)) } } }
    fun putQuietUrgent(on: Boolean) { quietUrgent = on; scope.launch { runCatching { call("push.prefs", JSONObject().put("notify.quiet.urgent", if (on) "on" else "off")) } } }

    // ---- management panels and checks (feature "mgmt"; docs/MANAGEMENT.md): the hub's info `mgmt.*` and `kicad.checks.*`, drawn by DataMgmt.kt
    /** every management info the hub sent, by key (`mgmt.state.<digest>`, `mgmt.bom.<digest>`, `kicad.checks.<digest>`…) */
    var mgmt by mutableStateOf<Map<String, JSONObject>>(emptyMap()); private set
    /** the project the viewer shows: its digest (the keys' end) and path, from `mgmt.watch` */
    var mgmtDigest by mutableStateOf(""); private set
    var mgmtProject by mutableStateOf(""); private set
    private var mgmtAsked = ""
    /** the parts a management row asks the board or schematic to light (a BOM line's references, a finding's parts) */
    var lightRefs by mutableStateOf<List<String>>(emptyList())
    /** Bumped by a BOM row's tap: the board view goes to the parts [lightRefs] lights (a tap on the board itself lights without moving it). */
    var goToRefs by mutableStateOf(0)
    /** the thread the viewer is open on ("Fix with agent" sends there) */
    var viewerThread = ""
    private fun heardMgmt(info: JSONObject) {
        val keys = info.keys().asSequence().filter { it.startsWith("mgmt.") || it.startsWith("kicad.checks.") || it.startsWith("review.") }.toList()
        if (keys.isEmpty()) return
        val m = mgmt.toMutableMap()
        for (k in keys) { val t = info.optString(k); if (t.isEmpty()) m.remove(k) else runCatching { JSONObject(t) }.getOrNull()?.let { m[k] = it } }
        mgmt = m
    }
    fun setPreviewPlan(obj: JSONObject) {
        mgmt = mapOf("mgmt.plan.preview" to obj)
        mgmtDigest = "preview"
        mgmtProject = "/proj/ecc83-pp.kicad_pro"
    }
    fun mgmtData(id: String): JSONObject? = if (mgmtDigest.isEmpty()) null else mgmt["mgmt.$id.$mgmtDigest"]
    /** `mgmt.watch`: the project's digest, its panels' state and what they have published (the info frames follow it). */
    suspend fun mgmtWatch(project: String) {
        // another project (a board picked in the viewer): the last one's panels are not drawn while this one's come, or if it has none
        if (project != mgmtAsked) { mgmtAsked = project; mgmtDigest = ""; mgmtProject = "" }
        val r = call("mgmt.watch", JSONObject().put("project", project))
        val d = r.optString("digest"); if (d.isEmpty() || project != mgmtAsked) return
        val m = mgmt.toMutableMap()
        r.optJSONObject("state")?.let { m["mgmt.state.$d"] = it }
        r.optJSONObject("data")?.let { data -> data.keys().forEach { k -> data.optJSONObject(k)?.let { m["mgmt.$k.$d"] = it } } }
        mgmt = m; mgmtDigest = d; mgmtProject = r.optString("project", project)
    }
    suspend fun bomEdit(refs: List<String>, field: String, value: String): JSONObject =
        call("mgmt.bom.edit", JSONObject().put("project", mgmtProject).put("refs", org.json.JSONArray(refs)).put("field", field).put("value", value))
    suspend fun checksFix(id: String): String = call("kicad.checks.fix", JSONObject().put("project", mgmtProject).put("id", id)).optString("text")
    suspend fun checksFocus(id: String) { call("kicad.checks.focus", JSONObject().put("project", mgmtProject).put("id", id)) }
    suspend fun planGet(pro: String, board: Boolean = true): JSONObject =
        call("plan.get", JSONObject().put("pro", pro.ifEmpty { mgmtProject }).put("board", board))
    suspend fun planApprove(pro: String, layer: String, ids: List<String>, approve: Boolean) {
        call("plan.approve", JSONObject().put("pro", pro.ifEmpty { mgmtProject }).put("layer", layer).put("ids", JSONArray(ids)).put("approve", approve))
    }
    suspend fun planUpdate(pro: String, ops: List<JSONObject>, base: Int? = null): JSONObject {
        val p = JSONObject().put("pro", pro.ifEmpty { mgmtProject }).put("ops", JSONArray(ops))
        if (base != null) p.put("base", base)
        return call("plan.update", p)
    }
    suspend fun planVerify(pro: String) { call("plan.verify", JSONObject().put("pro", pro.ifEmpty { mgmtProject })) }
    suspend fun planStop(pro: String) { call("plan.stop", JSONObject().put("pro", pro.ifEmpty { mgmtProject })) }
    suspend fun planResume(pro: String) { call("plan.resume", JSONObject().put("pro", pro.ifEmpty { mgmtProject })) }
    suspend fun planEnable(pro: String, on: Boolean) { call("plan.enable", JSONObject().put("pro", pro.ifEmpty { mgmtProject }).put("on", on)) }
    suspend fun planFocus(pro: String, id: String) { call("plan.focus", JSONObject().put("pro", pro.ifEmpty { mgmtProject }).put("id", id)) }
    suspend fun planSeed(pro: String, redo: Boolean = false) {
        val p = JSONObject().put("pro", pro.ifEmpty { mgmtProject })
        if (redo) p.put("redo", true)
        call("plan.seed", p)
    }

    // ---- viewers, files, browser (features viewers, files, browser; native/host/src/data/ext.rs)
    /** A board of the viewer's picker (the hub's `boards`): `pcb` and `sch` are the paths its pages watch, "" for the project's own board (`default`), whose pages follow the project. */
    /** `project`: what the panels beside this board are of (`mgmt.watch`), from the hub; an older hub sends none, and the board's file (or the root) stands in. */
    data class BoardRow(val label: String, val value: String, val default: Boolean, val pcb: String, val sch: String, val project: String = "")
    data class ProjectFiles(val root: String, val pcb: String, val sch: String, val boards: List<BoardRow> = emptyList(), val cad: String = "", val edaBackends: List<String> = emptyList(), val activeBoard: String = "", val sexcrandr: Boolean = false, val systems: List<BoardSystem> = emptyList()) {
        /** The board on show: the one picked, else the active board, else the project's own, else the first listed; null when the hub lists no picker (one board or none). */
        fun board(picked: String): BoardRow? {
            val key = BoardPreference.resolve(
                choices = boards.map { it.value },
                explicit = picked,
                saved = "",
                active = activeBoard,
                projectDefault = boards.firstOrNull { it.default }?.value.orEmpty(),
            )
            return boards.firstOrNull { it.value == key }
        }
    }
    private fun parseProjectFiles(r: JSONObject): ProjectFiles {
        val boards = r.optJSONArray("boards")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { BoardRow(it.optString("label"), it.optString("value"), it.optBoolean("default"), it.optString("pcb"), it.optString("sch"), it.optString("project")) } }.orEmpty()
        val edaBackends = r.optJSONArray("edaBackends")?.let { a -> (0 until a.length()).mapNotNull { a.optString(it).takeIf { s -> s.isNotEmpty() } } }.orEmpty()
        return ProjectFiles(r.optString("root"), r.optString("pcb"), r.optString("sch"), boards, r.optString("cad"), edaBackends, r.optString("activeBoard"), r.optBoolean("sexcrandr", false), ViewerSystem.parse(r.optJSONArray("systems")))
    }
    suspend fun viewerFiles(tid: String): ProjectFiles = parseProjectFiles(call("viewer.files", JSONObject().put("thread", tid)))
    suspend fun setViewerEda(tid: String, backend: String): ProjectFiles = parseProjectFiles(call("viewer.eda", JSONObject().put("thread", tid).put("backend", backend)))
    data class EditorsConfig(val edaBackend: String, val tscircuitCli: String)
    suspend fun editorsConfig(): EditorsConfig {
        val r = call("limits.get", JSONObject().put("editors", true))
        return EditorsConfig(r.optString("edaBackend").ifEmpty { "auto" }, r.optString("tscircuitCli"))
    }
    /** Labs: the second router, as the hub says it stands (`state`: off, working, ready, failed, unsupported). */
    data class Bloodroute(val supported: Boolean, val on: Boolean, val state: String, val note: String)
    data class LabsConfig(val kicadCodeSupported: Boolean, val kicadCode: Boolean, val blood: BloodOffer?, val bloodroute: Bloodroute? = null)
    private fun parseBloodButtons(arr: org.json.JSONArray?): List<BloodButton> {
        if (arr == null) return emptyList()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            BloodButton(o.optString("label"), o.optString("action"), o.optString("value"))
        }
    }
    private fun parseBloodOffer(o: JSONObject?): BloodOffer? {
        if (o == null) return null
        val conf = o.optJSONObject("confirmation")
        val confBtns = parseBloodButtons(conf?.optJSONArray("buttons"))
        val installBtn = confBtns.firstOrNull { it.action == "kicad-blood-install" }
        return BloodOffer(
            label = o.optString("label"),
            note = o.optString("note"),
            active = o.optBoolean("active", false),
            running = o.optBoolean("running", false),
            buttons = parseBloodButtons(o.optJSONArray("buttons")),
            confirmNote = conf?.optString("note").orEmpty(),
            confirmVersion = installBtn?.value.orEmpty(),
            confirmLabel = installBtn?.label.orEmpty(),
        )
    }
    suspend fun labsConfig(): LabsConfig {
        val r = call("limits.get", JSONObject().put("labs", true))
        val br = r.optJSONObject("bloodroute")?.let { Bloodroute(it.optBoolean("supported"), it.optBoolean("on"), it.optString("state"), it.optString("note")) }
        return LabsConfig(r.optBoolean("kicadCodeSupported"), r.optBoolean("kicadCode"), parseBloodOffer(r.optJSONObject("blood")), br)
    }
    suspend fun setKicadCode(enabled: Boolean) {
        call("limits.set", JSONObject().put("key", "labs.kicad_code").put("value", if (enabled) "on" else "off"))
    }
    suspend fun setBloodroute(enabled: Boolean) {
        call("limits.set", JSONObject().put("key", "labs.bloodroute").put("value", if (enabled) "on" else "off"))
    }
    suspend fun setKicadEngine(value: String) {
        call("limits.set", JSONObject().put("key", "kicad.engine").put("value", value))
    }
    suspend fun installBlood(version: String) {
        call("kicad.blood.install", JSONObject().put("version", version).put("consent", true))
    }
    suspend fun setEdaBackend(value: String) {
        call("limits.set", JSONObject().put("key", "eda.backend").put("value", value))
    }
    suspend fun viewerRail(tid: String, page: String = "", diff: Boolean = false): ViewerRailReply {
        val r = call("viewer.rail", JSONObject().put("thread", tid).put("page", page).put("diff", diff).put("system", true))
        return ViewerRail.parseReply(r)
    }
    suspend fun viewerRailProject(projectId: String, page: String = "", diff: Boolean = false, prefer: String = "", ensure: Boolean = false): ViewerRailReply {
        val p = JSONObject().put("project", projectId).put("page", page).put("diff", diff).put("system", true)
        if (prefer.isNotEmpty()) p.put("prefer", prefer)
        if (ensure) p.put("ensure", true)
        return ViewerRail.parseReply(call("viewer.rail", p))
    }
    fun stopWatch(tid: String) { scope.launch { stopWatchAwait(tid) } }
    suspend fun stopWatchAwait(tid: String) {
        withContext(Dispatchers.Main.immediate) {
            plots.stop()
            sheetHierarchy = sheetHierarchy.resetGenerations()
        }
        runCatching { call("viewer.watch", JSONObject().put("thread", tid).put("kind", "")) }
    }
    /** A viewer (tab, file, thread) opens: the last one's plots go at once and late ones for it are dropped (PlotStore.begin/shown);
     *  a 3D view shows its own cached model once the hub names that model's file among the view's. */
    /** One sheet of the schematic on show: its depth in the hierarchy, whether it flags a cycle, its name, file, pre-order ordinal, box (mm), and refs. */
    data class Sheet(
        val depth: Int,
        val cycle: Boolean,
        val name: String,
        val file: String,
        val ordinal: Int = 0,
        val box: String = "",
        val refs: Set<String> = emptySet(),
    ) {
        val id: String get() = "$file|$ordinal"
    }
    /** The rows of a `sheets` message: `depth TAB cycle TAB name TAB file` a line (the desktop's plot.rs `sheet_rows`). */
    fun parseSheets(rows: String, boxes: String = "", refs: String = ""): List<Sheet> = parseSheetRows(rows, boxes, refs)
    internal var sheetHierarchy: SheetHierarchyState by mutableStateOf(SheetHierarchyState())
    val sheets: List<Sheet> get() = sheetHierarchy.latestRows
    suspend fun watch(tid: String, kind: String, path: String = "", board: String = "", tree: String = "", root: String = "") {
        val slot = if (kind.startsWith("3d")) listOf(hubAddr, tid, kind, path).joinToString("|") else ""
        val wantsSheets = kind == "schematic" || kind == "split"
        val begun = withContext(Dispatchers.Main.immediate) {
            if (wantsSheets && root.isNotEmpty()) sheetHierarchy = sheetHierarchy.onWatchStarted(root)
            plots.begin(slot)
        }
        val kept = begun.kept; val serial = begun.serial
        val pages = PlotStore.pages(kind, threads.firstOrNull { it.id == tid }?.project ?: tid, path, board)
        val params = JSONObject().put("thread", tid).put("kind", kind).apply {
            if (wantsSheets) put("sheets", true)
            if (path.isNotEmpty()) put("path", path)
            if (board.isNotEmpty()) put("board", board)
            if (tree.isNotEmpty()) put("tree", tree)
            if (kind.isNotEmpty()) put("patch", true) // a changed 3D model comes as a patch of the one held (BytePatch.kt)
        }
        withContext(Dispatchers.Main.immediate) {
            if (plots.current(serial) && kind.isNotEmpty()) {
                val full = JSONObject(params.toString()).put("force", true)
                plots.watchWhole = { key ->
                    scope.launch {
                        if (plots.needsRecovery(key, serial)) {
                            val reply = runCatching { call("viewer.resync", JSONObject().put("key", key)) }.getOrNull()
                            if (reply?.optBoolean("subscribed") != true && plots.needsRecovery(key, serial)) {
                                if (wantsSheets && root.isNotEmpty()) withContext(Dispatchers.Main.immediate) { sheetHierarchy = sheetHierarchy.onWatchStarted(root) }
                                if (runCatching { call("viewer.watch", full) }.isFailure && wantsSheets && root.isNotEmpty()) {
                                    withContext(Dispatchers.Main.immediate) { sheetHierarchy = sheetHierarchy.onWatchFailed(root) }
                                }
                            }
                        }
                    }
                }
                if (has("keptChunks") && PlotStore.shows2D(kind, path)) params.put("keptChunks", JSONArray(plots.keptChunkHashes(pages)))
            }
        }
        if (kept.isNotEmpty()) params.put("kept", kept)
        val r = try { call("viewer.watch", params) }
            catch (e: Exception) {
                if (kind.isNotEmpty()) withContext(Dispatchers.Main) {
                    if (wantsSheets && root.isNotEmpty()) sheetHierarchy = sheetHierarchy.onWatchFailed(root)
                    plots.failed(serial)
                }
                throw e
            }
        if (kind.isEmpty()) return
        val keys = r.optJSONArray("keys")?.let { a -> (0 until a.length()).map { a.getString(it) } }.orEmpty()
        withContext(Dispatchers.Main) {
            val all = keys.ifEmpty { PlotStore.keys(kind, r.optString("root"), path) }
            if (plots.current(serial)) { plots.opened(pages, all); plots.shown(all, serial) }
        }
    }
    /** `viewer.layers`: what a press does, and what to draw; the rules are the hub's (present/viewer.rs `layer_reply`). `rows`: the layers, then a comparison's marks. */
    data class LayerRow(val layer: Int, val name: String, val on: Boolean, val active: Boolean)
    data class Layers(val own: Int, val focus: String, val off: Int, val dim: Int, val lift: Int, val bits: Int, val head: String, val mode: Int, val modes: Boolean, val reset: Boolean, val rows: List<LayerRow>)
    suspend fun layers(kind: String, present: Int, own: Int, focus: String, action: String = "", value: String = ""): Layers {
        val r = call("viewer.layers", JSONObject().put("kind", kind).put("present", present).put("off", own).put("focus", focus).put("action", action).put("value", value))
        fun rows(k: String) = r.optJSONArray(k)?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { LayerRow(it.optInt("layer"), it.optString("name"), it.optBoolean("on"), it.optBoolean("active")) } }.orEmpty()
        return Layers(r.optInt("own"), r.optString("focus"), r.optInt("off"), r.optInt("dim"), r.optInt("lift", 255), r.optInt("layerBits"), r.optString("layerHead", "Layers"), r.optInt("layerMode"), r.optBoolean("layerModes"), r.optBoolean("layerReset"), rows("layerList") + rows("layerMarks"))
    }
    data class Ref(val kind: String, val label: String, val commit: String)
    suspend fun refs(tid: String): List<Ref> = call("viewer.refs", JSONObject().put("thread", tid)).optJSONArray("refs")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Ref(it.optString("kind"), it.optString("label"), it.optString("commit")) } }.orEmpty()
    suspend fun compare(tid: String, kind: String, commit: String, bits: Int, path: String) { call("viewer.compare", JSONObject().put("thread", tid).put("kind", kind).put("commit", commit).put("bits", bits).put("path", path)) }
    suspend fun info(key: String, at: Int, idx: Int): String = call("viewer.info", JSONObject().put("key", key).put("at", at).put("idx", idx)).optString("info")
    /** The cross-probe's light: the pieces ("chunk,piece") of the plot held for `key` whose info has `name=value` (a part's `ref`, a `net`). */
    suspend fun probe(key: String, name: String, value: String): List<String> {
        val a = call("viewer.probe", JSONObject().put("key", key).put("name", name).put("value", value)).optJSONArray("matches") ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONArray(it) }.map { "${it.optInt(0)},${it.optInt(1)}" }
    }
    data class Entry(val dir: Boolean, val size: Long, val name: String)
    suspend fun entries(tid: String, path: String): List<Entry> = call("files.entries", JSONObject().put("thread", tid).put("path", path)).optJSONArray("entries")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Entry(it.optBoolean("dir"), it.optLong("size"), it.optString("name")) } } ?: emptyList()
    data class Mech(val parts: List<String>, val renders: List<String>)
    suspend fun mech(tid: String): Mech { val r = call("mech.list", JSONObject().put("thread", tid)); return Mech(r.optJSONArray("parts").strictStrings(), r.optJSONArray("renders").strictStrings()) }
    data class SolidCraftWebStatus(val installed: Boolean, val version: String, val size: Long, val installing: Boolean, val copy: Boolean, val state: String, val note: String, val done: Long, val total: Long)
    private fun parseSolidCraftWeb(r: JSONObject): SolidCraftWebStatus {
        val inst = r.optJSONObject("install")
        return SolidCraftWebStatus(
            installed = r.optBoolean("installed"),
            version = r.optString("version"),
            size = r.optLong("size"),
            installing = r.optBoolean("installing"),
            copy = r.optBoolean("copy"),
            state = inst?.optString("state").orEmpty(),
            note = inst?.optString("note").orEmpty(),
            done = inst?.optLong("done") ?: 0L,
            total = inst?.optLong("total") ?: r.optLong("size"),
        )
    }
    suspend fun solidCraftWebStatus(): SolidCraftWebStatus = parseSolidCraftWeb(call("solidcraft.web.status"))
    suspend fun solidCraftWebInstall(): SolidCraftWebStatus = parseSolidCraftWeb(call("solidcraft.web.install", JSONObject().put("consent", true)))
    fun solidCraftWebLaunch(tid: String, path: String, light: Boolean): Triple<String, String, String>? {
        val l = link ?: return null
        val tok = Pairing.token(l)?.takeIf { it.isNotEmpty() } ?: return null
        val q = "thread=" + android.net.Uri.encode(tid) + "&path=" + android.net.Uri.encode(path) + "&theme=" + (if (light) "light" else "dark")
        val url = Pairing.http(l, "/solidcraft-web/", q, token = false) ?: return null
        val origin = Pairing.http(l, "", "", token = false)?.trimEnd('/') ?: return null
        return Triple(url, origin, tok)
    }
    suspend fun browser(tid: String, op: String, extra: JSONObject.() -> Unit = {}) { call("browser", JSONObject().put("thread", tid).put("op", op).apply(extra)) }
    private fun httpCall(path: String, query: String, owner: String?): Call? {
        val l = owner ?: return null
        val u = Pairing.http(l, path, query, token = false) ?: return null
        val rb = Request.Builder().url(u)
        Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
        return http.newCall(rb.build())
    }
    private fun httpGet(path: String, query: String, owner: String? = link, expectedSize: Long? = null): ByteArray? = runCatching {
        (httpCall(path, query, owner) ?: return null).execute().use { r ->
            if (!r.isSuccessful) return@use null
            val body = r.body ?: return@use null
            if (expectedSize == null) return@use body.bytes()
            // A live image may have changed since the reply was listed. Bound the
            // allocation to the advertised size and avoid a second full-size copy.
            if (r.code != 200 || body.contentLength() != expectedSize) return@use null
            val result = ByteArray(expectedSize.toInt())
            body.source().readFully(result)
            result
        }
    }.getOrNull()
    /** Choose a file: the picked document goes to the hub as it is (`POST /attach`, streamed, the hub's `files.max.mb` limit), into the thread's
     *  attachments folder; the answer is its path there. A refusal throws with the hub's words (over the limit: upload.cap). */
    suspend fun attachFile(ctx: android.content.Context, tid: String, uri: android.net.Uri): DAttachedFile = withContext(Dispatchers.IO) {
        val cr = ctx.contentResolver
        var name = ""; var size = -1L
        cr.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME, android.provider.OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) { name = c.getString(0).orEmpty(); if (!c.isNull(1)) size = c.getLong(1) } }
        name = name.ifEmpty { uri.lastPathSegment?.substringAfterLast('/').orEmpty() }.ifEmpty { "file" }
        val key = java.lang.Long.toHexString(System.nanoTime() and 0xffffffffL)
        val l = link ?: throw Exception(Msg.upload_network)
        val u = Pairing.http(l, "/attach", "thread=" + android.net.Uri.encode(tid) + "&key=" + key + "&name=" + android.net.Uri.encode(name), token = false) ?: throw Exception(Msg.upload_network)
        // a provider that does not say the size: count bytes in a stream first (the hub takes a Content-Length body only)
        if (size < 0) size = runCatching {
            if (uri.scheme == "file") java.io.File(uri.path.orEmpty()).length()
            else cr.openInputStream(uri)?.use { input ->
                val buf = ByteArray(65536); var total = 0L
                while (true) { val n = input.read(buf); if (n <= 0) break; total += n }
                total
            }
        }.getOrNull() ?: throw Exception(Msg.upload_failed)
        val body = object : okhttp3.RequestBody() {
            override fun contentType() = okhttp3.MediaType.Companion.run { "application/octet-stream".toMediaType() }
            override fun contentLength() = size
            override fun writeTo(sink: okio.BufferedSink) { (cr.openInputStream(uri) ?: throw java.io.IOException()).use { i -> sink.writeAll(i.source()) } }
        }
        val rb = Request.Builder().url(u).post(body)
        Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
        val r = try { http.newCall(rb.build()).execute() } catch (e: java.io.IOException) { throw Exception(Msg.upload_network) }
        val j = r.use { runCatching { JSONObject(it.body?.string().orEmpty()) }.getOrNull() } ?: throw Exception(Msg.upload_failed)
        val path = j.optString("attached")
        if (path.isEmpty()) throw Exception(if (j.optString("uiError") == "upload.cap") Msg.upload_cap(j.optString("uiDetail")) else j.optString("text").takeIf { it.isNotEmpty() }?.let(Tr::t) ?: Msg.upload_failed)
        DAttachedFile(name, path)
    }
    /** The Files editor (the hub's files/explore.rs over data/1): a text file with its SHA-256, and the save guarded by it. */
    data class Loaded(val text: String, val sha: String, val binary: Boolean, val truncated: Boolean)
    suspend fun openEditor(tid: String, path: String, line: Int, col: Int, link: Boolean = false): String {
        val reply = call("files.reveal", JSONObject().put("thread", tid).put("path", path).put("how", if (link) "editor-link" else "editor").put("line", line.coerceAtLeast(1)).put("col", col.coerceAtLeast(1)))
        val location = reply.optString("location").ifEmpty { path.substringAfterLast('/') }
        val editor = reply.optString("editor").takeUnless { it.isBlank() || it == "null" }
        return "✓ " + listOfNotNull(location.takeIf { it.isNotBlank() }, editor ?: Msg.editor_desktop).joinToString(" · ")
    }
    suspend fun fileLoad(tid: String, path: String): Loaded? = runCatching {
        val r = call("files.load", JSONObject().put("thread", tid).put("path", path))
        Loaded(r.optString("text"), r.optString("sha"), r.optBoolean("binary"), r.optBoolean("truncated"))
    }.getOrNull()
    /** Saved: the new SHA; Conflict: the file changed on disk since it was loaded (the SHA it has now); Failed: why. */
    sealed class Saved { data class Ok(val sha: String) : Saved(); data class Conflict(val sha: String) : Saved(); data class Failed(val why: String) : Saved() }
    suspend fun fileSave(tid: String, path: String, text: String, base: String): Saved = runCatching {
        val r = call("files.act", JSONObject().put("thread", tid).put("op", "save").put("path", path).put("text", text).put("base", base))
        if (r.optBoolean("conflict")) Saved.Conflict(r.optString("sha")) else Saved.Ok(r.optString("sha"))
    }.getOrElse { Saved.Failed(it.message ?: "save failed") }
    suspend fun fileBytes(tid: String, path: String): ByteArray? = withContext(Dispatchers.IO) { httpGet("/files/get", "thread=" + android.net.Uri.encode(tid) + "&path=" + android.net.Uri.encode(path)) }
    private val screens by lazy { http.newBuilder().callTimeout(6, TimeUnit.SECONDS).build() }
    suspend fun screenBytes(tid: String): ByteArray? {
        val l = link ?: return null
        val u = Pairing.http(l, "/bots/" + android.net.Uri.encode(tid) + "/screen.jpg", "", token = false) ?: return null
        val token = Pairing.token(l) ?: return null
        val request = Request.Builder().url(u).header("Authorization", "Bearer $token").build()
        return withContext(Dispatchers.IO) {
            runCatching { screens.newCall(request).execute().use { if (it.isSuccessful) it.body?.bytes() else null } }.getOrNull()
        }
    }

    // ---- diff and review (features diff, review; the hub's git.diff and review.* requests)
    /** The Diff header's Commit & push (`commit_push`) and PR (`commit_push_pr`): the hub's git in the thread's folder; git's answer lines. */
    suspend fun gitAct(tid: String, action: String): String = call("viewer.git", JSONObject().put("thread", tid).put("action", action)).optString("text")
    suspend fun diff(tid: String): Pair<String, String> { val r = call("viewer.diff", JSONObject().put("thread", tid)); return r.optString("diff") to r.optString("nogit") }
    /** The Diff page as the hub lays it out (feature codereview; ReviewModel): null when the hub answers without one. */
    suspend fun review(tid: String, scope: String, context: Int): ReviewModel.Page? =
        call("viewer.review", JSONObject().put("thread", tid).put("scope", scope).put("context", context)).optJSONObject("review")?.let(ReviewModel::page)
    /** What a hunk action answers: the hub's line and the page after it. */
    data class HunkDone(val text: String, val review: ReviewModel.Page?)
    /** Stage, unstage, discard or undo: one hunk (`hunk`: its id), some of its changed lines (`lines`: their `i`) or the whole file (`hunk` ""). A refusal throws with the hub's reason. */
    suspend fun hunk(tid: String, scope: String, context: Int, action: String, file: String, hunk: String, lines: List<Int> = emptyList()): HunkDone {
        val p = JSONObject().put("thread", tid).put("scope", scope).put("context", context).put("action", action).put("file", file).put("hunk", hunk)
        if (lines.isNotEmpty()) p.put("lines", org.json.JSONArray(lines))
        val r = call("viewer.hunk", p)
        return HunkDone(r.optString("text"), r.optJSONObject("review")?.let(ReviewModel::page))
    }
    /** Comments on the diff's lines (`review.code`): op add, edit, resolve, reopen, drop or send, with what `extra` puts. */
    suspend fun reviewCode(tid: String, op: String, extra: JSONObject.() -> Unit = {}): JSONObject = call("review.code", JSONObject().put("thread", tid).put("op", op).apply(extra))
    data class Task(val text: String, val done: Boolean, val group: String)
    data class Report(val md: String, val err: String, val gate: String, val line: String, val tasks: List<Task>)
    suspend fun reviewPage(tid: String, page: String): Report {
        val r = call("review.page", JSONObject().put("thread", tid).put("page", page)).optJSONObject("report") ?: JSONObject()
        val ts = r.optJSONArray("tasks")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Task(it.optString("text"), it.optBoolean("done"), it.optString("group")) } } ?: emptyList()
        return Report(r.optString("md"), r.optString("err"), r.optString("gate"), r.optString("line"), ts)
    }
    suspend fun tick(tid: String, index: Int): List<Task> {
        val a = call("review.tick", JSONObject().put("thread", tid).put("index", index)).optJSONObject("ticked")?.optJSONArray("tasks") ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Task(it.optString("text"), it.optBoolean("done"), it.optString("group")) }
    }
    data class Comment(val id: String, val text: String, val by: String, val parent: String, val resolved: Boolean, val file: String)
    suspend fun comments(tid: String): List<Comment> = call("review.list", JSONObject().put("thread", tid)).optJSONArray("comments")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Comment(it.optString("id"), it.optString("text"), it.optString("by"), it.optString("parent"), it.optBoolean("resolved"), it.optString("file")) } } ?: emptyList()
    suspend fun comment(tid: String, op: String, extra: JSONObject.() -> Unit) { call("review.comment", JSONObject().put("thread", tid).put("op", op).apply(extra)) }

    // ---- pictures
    private val pictures = object : android.util.LruCache<String, ByteArray>(16 shl 20) { override fun sizeOf(k: String, v: ByteArray) = v.size }
    internal fun httpGetBlob(path: String, owner: String? = link): ByteArray? =
        if (path.startsWith("/blob/")) httpGet(path, "", owner) else null
    private suspend fun blob(path: String, owner: String? = link): ByteArray? =
        if (path.startsWith("/blob/")) runCatching { httpCall(path, "", owner) }.getOrNull()?.goodBytes() else null
    /** A picture the person sent, when it is still in memory (also without a connection). */
    fun pictureKept(id: String): ByteArray? = pictures.get(id)
    suspend fun picture(id: String): ByteArray? {
        pictures.get(id)?.let { return it }
        val params = pictureAsk(JSONObject().put("id", id), features)
        val r = runCatching { call("attachment.get", params) }.getOrNull() ?: return null
        val blob = r.optString("blob")
        val b = blob(blob)
            ?: r.optString("data").takeIf { it.isNotEmpty() }?.let { runCatching { android.util.Base64.decode(it, android.util.Base64.DEFAULT) }.getOrNull() }
            ?: return null
        pictures.put(id, b); return b
    }
    /** The hub's answer for a picture whose file is not finished: not a failure, ask again (docs/message-images.md). */
    class PicturePending : Exception("image pending")
    data class ReplyPicture(val bytes: ByteArray, val live: Boolean = false)

    // The hub cannot snapshot very large drawings. Only the very same reply's
    // advertised, viewable file is eligible. Never cache live bytes as a snapshot.
    private suspend fun livePicture(owner: String, thread: String, entry: String, path: String): ReplyPicture? {
        fun listed() = entries[thread]?.firstOrNull { it.id == entry && path in it.images }
            ?.files?.let { replyPictureFile(path, it) }
        val file = listed() ?: return null
        val bytes = withContext(Dispatchers.IO) {
            val query = FileFetch.fileQuery(file.path, thread, android.net.Uri::encode)
            httpGet("/file", query, owner, expectedSize = file.size)
        } ?: return null
        return if (owner == link && file == listed()) ReplyPicture(bytes, live = true) else null
    }

    suspend fun replyImage(entry: String, path: String, thread: String?): ReplyPicture? {
        val owner = link ?: return null
        val key = "mi:${hubKey()}\n$entry\n$path"
        pictures.get(key)?.let { return ReplyPicture(it) }
        val params = pictureAsk(JSONObject().put("entry", entry).put("path", path), features)
        val r = try {
            call("message.image", params)
        } catch (e: Refused) {
            if (owner == link && e.message == "image pending") throw PicturePending()
            if (owner != link || thread == null || !has("fileLinks") ||
                e.message !in setOf("image unavailable", "image too large for the phone")) return null
            return livePicture(owner, thread, entry, path)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            return null
        }
        if (link != owner) return null
        val blob = r.optString("blob")
        val b = blob(blob, owner)
            ?: r.optString("data").takeIf { it.isNotEmpty() }?.let { runCatching { android.util.Base64.decode(it, android.util.Base64.DEFAULT) }.getOrNull() }
            ?: return null
        if (link != owner) return null
        pictures.put(key, b)
        return ReplyPicture(b)
    }
    // Keep originals for zoom and upload when both the encoded and decoded sizes fit.
    fun prepared(ctx: Context, uri: android.net.Uri): ByteArray? = runCatching {
        val bytes = ctx.contentResolver.openInputStream(uri)!!.use { input ->
            val output = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(65536)
            while (true) {
                val length = input.read(buffer)
                if (length < 0) break
                if (output.size() + length > 32 * 1024 * 1024) return@runCatching null
                output.write(buffer, 0, length)
            }
            output.toByteArray()
        }
        val o = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, o)
        val pixels = o.outWidth.toLong() * o.outHeight
        if (o.outWidth <= 0 || o.outHeight <= 0 || pixels > 48_000_000) return@runCatching null
        if (bytes.size <= GifFormat.MAX_UPLOAD_BYTES && pixels <= 16_000_000 &&
            o.outMimeType in listOf("image/png", "image/jpeg", "image/webp", "image/gif")) return@runCatching bytes
        var sample = 1; while (maxOf(o.outWidth, o.outHeight) / sample > 4096) sample *= 2
        var bmp = android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, android.graphics.BitmapFactory.Options().apply { inSampleSize = sample })!!
        val longest = maxOf(bmp.width, bmp.height)
        if (longest > 2048) { val f = 2048f / longest; bmp = android.graphics.Bitmap.createScaledBitmap(bmp, (bmp.width * f).toInt().coerceAtLeast(1), (bmp.height * f).toInt().coerceAtLeast(1), true) }
        java.io.ByteArrayOutputStream().also { bmp.compress(android.graphics.Bitmap.CompressFormat.JPEG, 80, it) }.toByteArray()
    }.getOrNull()

    // ---- cache (per-hub split atomic disk cache: paints at launch and on hub switch, replaced/reconciled as soon as the hub answers)
    private fun legacyCacheFile() = java.io.File(app.filesDir, "data-cache-v1.json")
    private fun cacheFile(hub: String): java.io.File {
        val safe = hub.map { if (it.isLetterOrDigit() || it == '.' || it == '-') it else '_' }.joinToString("")
        return java.io.File(app.filesDir, "data-cache-v1-$safe.json")
    }
    private fun loadCache() { readCache(); resumeSent() }
    private fun readCache() {
        val hub = link?.let { Pairing.key(it) } ?: return
        val t0 = android.os.SystemClock.elapsedRealtime()
        val snap = if (this::snapCache.isInitialized) snapCache.loadShell(hub) else null
        if (snap != null) {
            hubEpoch = snap.epoch
            shellSeq = snap.seq
            projects = snap.projects
            threads = snap.threads
            features = snap.features
            sectionsJson = snap.sectionsJson
            groupsToJson = snap.groupsToJson
            sideTabsJson = snap.sideTabsJson
            homeJson = snap.homeJson
            presenceJson = snap.presenceJson
            fleetJson = snap.fleetJson
            bots = snap.bots
            rooms = snap.rooms
            shellHashes = HashMap(snap.shellHashes)
            // the pick is not kept: every machine again. A snapshot from before the machines were kept asks for the sections once more
            machinesJson = snap.machinesJson
            if (snap.machinesJson != null) chips = parseChips(snap.machinesJson).map { it.copy(on = it.value.isEmpty()) } else shellHashes.remove("@sections")
            activeRoute = snap.activeRoute
            scrollAnchors.clear(); scrollAnchors.putAll(snap.scrollAnchors)
            listsLoaded = threads.isNotEmpty() || projects.isNotEmpty() || sectionsJson != null || bots.isNotEmpty()

            // Load ONLY the active thread synchronously for 0-flash frame 0; defer Home-only section/swarm parsing when launching straight into a thread.
            val activeTid = openFromIntent ?: activeRoute.threadId.takeIf { activeRoute.kind == "thread" && it.isNotEmpty() }
            val hydrateHome = {
                sections = DSection.list(sectionsJson)
                groupsTo = DSection.groups(groupsToJson)
                sideTabs = DSideTab.list(sideTabsJson)
                home = parseHome(homeJson)
                presence = parsePresence(presenceJson)
                fleet = parseFleet(fleetJson)
                snap.swarmsJson?.let { Swarms.restore(it) }
            }
            if (activeTid == null) {
                hydrateHome()
            } else {
                deferredPostFrame = { hydrateHome() }
            }
            var activeHit = false
            if (activeTid != null) {
                loadedThreadsFromDisk.add(activeTid)
                snapCache.loadThread(hub, activeTid)?.let { ts ->
                    applyThreadSnapshot(ts)
                    activeHit = ts.entries.isNotEmpty()
                }
            }
            val dt = android.os.SystemClock.elapsedRealtime() - t0
            wakeLog("cold_init", "cache_load_ms=$dt shell_hit=true active_thread_hit=$activeHit active_tid=${activeTid ?: ""} threads=${threads.size} sections=${sections.size} sideTabs=${sideTabs.size}")

            // Background IO pre-warm for uberbot/Mailroom + top 5 recent threads so offline/pre-catchup taps are instant too.
            val prewarmIds = buildList {
                bots.firstOrNull { it.uber && it.thread.isNotEmpty() }?.thread?.let { add(it) }
                threads.take(5).forEach { add(it.id) }
            }.distinct().filter { it != activeTid && it !in loadedThreadsFromDisk }
            if (prewarmIds.isNotEmpty()) {
                val expectedHub = hub
                scope.launch(Dispatchers.IO) {
                    val loaded = prewarmIds.mapNotNull { tid -> snapCache.loadThread(expectedHub, tid) }
                    if (loaded.isNotEmpty()) {
                        withContext(Dispatchers.Main.immediate) {
                            if (hubKey() != expectedHub) return@withContext
                            loaded.forEach { ts ->
                                loadedThreadsFromDisk.add(ts.threadId)
                                applyThreadSnapshot(ts)
                            }
                        }
                    }
                }
            }
            return
        }

        // Legacy v1 single-file fallback for seamless one-time upgrade.
        runCatching {
            val f = cacheFile(hub).takeIf { it.exists() } ?: legacyCacheFile()
            val c = JSONObject(f.readText()); if (c.optString("hub") != hub) return
            projects = parseProjects(c.optJSONArray("projects")); threads = parseThreads(c.optJSONArray("threads"))
            val e = c.optJSONObject("entries"); entries = e?.keys()?.asSequence()?.associateWith { parseEntries(e.optJSONArray(it)) } ?: emptyMap()
            olderUnknown.addAll(entries.keys) // it never said what comes before them
            c.optJSONArray("features")?.let { a -> features = (0 until a.length()).mapNotNull { a.optString(it).takeIf(String::isNotEmpty) }.toSet() }
            c.optJSONArray("sections")?.let { a -> sectionsJson = a; sections = DSection.list(a) }
            c.optJSONArray("groupsTo")?.let { a -> groupsToJson = a; groupsTo = DSection.groups(a) }
            c.optJSONArray("bots")?.let { a ->
                bots = (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map {
                    Bot(it.optString("id"), it.optString("name"), it.optString("thread"), it.optBoolean("uber"), it.optString("markShort"), it.optString("note"), it.optBoolean("delete"), it.optInt("look"), it.optString("color"),
                        it.optJSONObject("ask")?.let { ak -> Ask(ak.optString("title"), ak.optString("body"), ak.optString("yes")) } ?: Ask())
                }
            }
            c.optJSONArray("rooms")?.let { a ->
                rooms = (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Room(it.optString("id"), it.optString("name"), it.optString("markShort"), it.optBoolean("delete"), it.optString("project")) }
            }
            c.optJSONArray("swarms")?.let { Swarms.restore(it) }
            c.optJSONObject("shellHashes")?.let { h ->
                val next = HashMap<String, String>()
                h.keys().forEach { k -> next[k] = h.optString(k) }
                val cp = c.optJSONArray("projects")
                if (cp != null && (0 until cp.length()).any { cp.optJSONObject(it)?.has("key") == false }) next.keys.removeAll { it.startsWith("p:") }
                next.remove("@sections") // it kept no machines
                shellHashes = next
            }
            listsLoaded = threads.isNotEmpty() || projects.isNotEmpty() || sections.isNotEmpty()
            val dt = android.os.SystemClock.elapsedRealtime() - t0
            wakeLog("cold_init", "cache_load_ms=$dt shell_hit=legacy active_thread_hit=false")
        }
    }

    private fun buildShellSnapshot(hub: String): ShellSnapshot = ShellSnapshot(
        hub = hub,
        epoch = hubEpoch,
        seq = shellSeq,
        savedAt = System.currentTimeMillis(),
        projects = projects,
        threads = threads,
        features = features,
        sectionsJson = sectionsJson,
        groupsToJson = groupsToJson,
        sideTabsJson = sideTabsJson,
        machinesJson = machinesJson,
        homeJson = homeJson,
        presenceJson = presenceJson,
        fleetJson = fleetJson,
        bots = bots,
        rooms = rooms,
        swarmsJson = Swarms.rawJson,
        shellHashes = HashMap(shellHashes),
        activeRoute = activeRoute,
        scrollAnchors = HashMap(scrollAnchors),
    )

    private fun buildThreadSnapshot(hub: String, tid: String): ThreadSnapshot? {
        val list = entries[tid] ?: return null
        pageStarts[tid]?.let { s -> val held = list.mapTo(HashSet()) { it.id }; s.keys.retainAll(held) }
        return ThreadSnapshot(
            hub = hub,
            threadId = tid,
            epoch = hubEpoch,
            seq = threadSeqs[tid] ?: 0L,
            older = older[tid],
            ids = threadIds[tid] ?: list.map { it.id },
            hashes = HashMap(threadHashes[tid] ?: emptyMap()),
            entries = list,
            exact = tid !in olderUnknown,
            starts = HashMap(pageStarts[tid] ?: emptyMap()),
        )
    }

    internal fun scheduleSave() = save()
    private fun save() {
        if (!this::snapCache.isInitialized) return
        saveJob?.cancel()
        saveJob = scope.launch {
            delay(400)
            val hub = link?.let { Pairing.key(it) } ?: return@launch
            val snap = buildShellSnapshot(hub)
            withContext(cacheIo) { snapCache.saveShell(snap) }
        }
    }

    private fun saveThread(tid: String) {
        if (!this::snapCache.isInitialized) return
        dirtyThreads.add(tid)
        saveThreadJob?.cancel()
        saveThreadJob = scope.launch {
            delay(300)
            val batch = dirtyThreads.toList()
            dirtyThreads.clear()
            for (t in batch) saveThreadNow(t)
        }
    }

    private fun saveThreadNow(tid: String) {
        if (!this::snapCache.isInitialized) return
        dirtyThreads.remove(tid)
        val hub = link?.let { Pairing.key(it) } ?: return
        val snap = buildThreadSnapshot(hub, tid) ?: return
        val pinned = buildSet {
            open?.let { add(it) }
            bots.firstOrNull { it.uber && it.thread.isNotEmpty() }?.thread?.let { add(it) }
            threads.take(8).forEach { add(it.id) }
        }
        scope.launch(cacheIo) {
            snapCache.saveThread(snap)
            snapCache.pruneThreads(hub, pinned)
        }
    }

    /** Flush pending shell + active + dirty thread snapshots immediately on background/pause (serialized atomic writes on IO). */
    fun flushCacheNow() {
        if (!this::snapCache.isInitialized) return
        saveJob?.cancel(); saveThreadJob?.cancel()
        val hub = link?.let { Pairing.key(it) } ?: return
        val shellSnap = buildShellSnapshot(hub)
        val activeTid = open
        val uberTid = bots.firstOrNull { it.uber && it.thread.isNotEmpty() }?.thread
        val toSave = LinkedHashSet<String>().apply {
            addAll(dirtyThreads)
            activeTid?.let { add(it) }
            uberTid?.let { add(it) }
        }
        dirtyThreads.clear()
        val snaps = toSave.mapNotNull { buildThreadSnapshot(hub, it) }
        val pinned = buildSet {
            activeTid?.let { add(it) }
            uberTid?.let { add(it) }
            threads.take(8).forEach { add(it.id) }
        }
        scope.launch(cacheIo) {
            snapCache.saveShell(shellSnap)
            snaps.forEach { snapCache.saveThread(it) }
            snapCache.pruneThreads(hub, pinned)
        }
    }
}

/** The GitHub star suggestion while the hub says it is out and undecided (feature "star", native/host/src/state/star.rs): from star.offer at every
 *  (re)connect and from a `{"t":"star","offer"}` frame (null hides it). The hub decides when; the app shows exactly this. */
/** The review bar over the message box (feature reviewmode, docs/PHONE-DATA.md): `on` the thread is read-only and `text` says why; the button sends `value`
 *  (false: Allow edits, review mode off; true: Read-only again). The hub's words, drawn as they are. */
data class DReviewBar(val on: Boolean, val text: String, val button: String, val tip: String, val value: Boolean) {
    companion object {
        fun of(o: JSONObject?): DReviewBar? = o?.let { if (it.optString("text").isEmpty() || it.optString("button").isEmpty()) null else DReviewBar(it.optBoolean("on"), it.optString("text"), it.optString("button"), it.optString("tip"), it.optBoolean("value")) }
    }
}
data class DStarOffer(val token: String, val text: String, val url: String, val label: String, val repo: String = "", val why: String = "") {
    /** where the card says the repository is: the address without its scheme */
    val place get() = if (repo.isNotEmpty()) "github.com/$repo" else url.removePrefix("https://")
    companion object {
        fun of(o: JSONObject?): DStarOffer? {
            if (o == null) return null
            val s = DStarOffer(o.optString("token"), o.optString("text"), o.optString("url"), o.optString("label"), o.optString("repo"), o.optString("why"))
            return if (s.token.isNotEmpty() && s.text.isNotEmpty() && s.url.startsWith("https://")) s else null
        }
        /** The card is drawn at a pause: an offer, no turn running, nothing typed (docs/PHONE-DATA.md, as the desktop's star::due). */
        fun due(s: DStarOffer?, running: Boolean, typing: Boolean) = s != null && !running && !typing
    }
}

/** The one-time telemetry notice while the hub says so (feature "telemetryNotice", docs/PHONE-DATA.md): from telemetry.notice at every
 *  (re)connect and from a `{"t":"telemetry.notice","notice"}` frame (null hides it). `off` and `settings` are the buttons' labels. */
data class DTelemetryNotice(val token: String, val text: String, val off: String, val settings: String) {
    companion object {
        fun of(o: JSONObject?): DTelemetryNotice? {
            if (o == null) return null
            val n = DTelemetryNotice(o.optString("token"), o.optString("text"), o.optString("off"), o.optString("settings"))
            return if (n.token.isNotEmpty() && n.text.isNotEmpty()) n else null
        }
        /** telemetry.notice.act's params: shown, close or off */
        fun act(token: String, action: String): JSONObject = JSONObject().put("token", token).put("action", action)
    }
}

/** Hub notice shown when zero AI providers / accounts are configured or signed in. */
data class DNoProvider(val reason: String, val head: String, val text: String, val button: String, val url: String) {
    companion object {
        fun of(v: Any?): DNoProvider? {
            val o = when (v) {
                is JSONObject -> v
                is String -> v.trim().takeIf { it.isNotEmpty() }?.let { runCatching { JSONObject(it) }.getOrNull() }
                else -> null
            } ?: return null
            val head = o.optString("head").trim()
            if (head.isEmpty()) return null
            return DNoProvider(o.optString("reason"), head, o.optString("text"), o.optString("button"), o.optString("url"))
        }
        fun isSendError(msg: String): Boolean = msg.startsWith("No AI provider connected yet.")
    }
}

/** Coalesce streaming `text` deltas into a single list update (pure helper for unit tests). */
internal fun coalesceTextDeltas(list: List<DEntry>, deltas: Map<String, String>): List<DEntry> {
    if (deltas.isEmpty() || list.isEmpty()) return list
    var changed = false
    val out = list.map { e ->
        val add = deltas[e.id]
        if (add != null && add.isNotEmpty()) {
            changed = true
            e.copy(text = e.text + add, live = true)
        } else {
            e
        }
    }
    return if (changed) out else list
}

/** Per-thread pending image/file attachments and active upload jobs (shared between composer UI and dictated sends). */
internal class PendingAttachmentStore {
    private val pendingImagesMap = HashMap<String, androidx.compose.runtime.snapshots.SnapshotStateList<ByteArray>>()
    private val pendingFilesMap = HashMap<String, androidx.compose.runtime.snapshots.SnapshotStateList<DAttachedFile>>()
    private val uploadJobs = mutableStateMapOf<String, List<Job>>()
    fun pendingImages(tid: String): androidx.compose.runtime.snapshots.SnapshotStateList<ByteArray> =
        pendingImagesMap.getOrPut(tid) { androidx.compose.runtime.mutableStateListOf() }
    fun pendingFiles(tid: String): androidx.compose.runtime.snapshots.SnapshotStateList<DAttachedFile> =
        pendingFilesMap.getOrPut(tid) { androidx.compose.runtime.mutableStateListOf() }
    fun hasActiveUploads(tid: String): Boolean = uploadJobs[tid].orEmpty().any { it.isActive }
    fun hasPendingAttachments(tid: String): Boolean =
        pendingImagesMap[tid]?.isNotEmpty() == true || pendingFilesMap[tid]?.isNotEmpty() == true || hasActiveUploads(tid)
    fun trackUpload(tid: String, job: Job) {
        synchronized(uploadJobs) { uploadJobs[tid] = uploadJobs[tid].orEmpty() + job }
        job.invokeOnCompletion {
            synchronized(uploadJobs) {
                val rest = uploadJobs[tid].orEmpty() - job
                if (rest.isEmpty()) uploadJobs.remove(tid) else uploadJobs[tid] = rest
            }
        }
    }
    suspend fun awaitUploads(tid: String) {
        while (true) {
            val active = uploadJobs[tid].orEmpty().filter { it.isActive }
            if (active.isEmpty()) break
            active.joinAll()
        }
    }
    fun takePendingAttachments(tid: String): Pair<List<ByteArray>, List<DAttachedFile>> {
        val imgs = pendingImagesMap[tid]?.let { l -> l.toList().also { l.clear() } } ?: emptyList()
        val files = pendingFilesMap[tid]?.let { l -> l.toList().also { l.clear() } } ?: emptyList()
        return imgs to files
    }
    fun restorePendingAttachments(tid: String, images: List<ByteArray>, files: List<DAttachedFile>) {
        if (images.isNotEmpty()) {
            val list = pendingImages(tid)
            images.forEach { if (list.size < 4) list.add(it) }
        }
        if (files.isNotEmpty()) {
            val list = pendingFiles(tid)
            files.forEach { f -> if (list.none { it.path == f.path }) list.add(f) }
        }
    }
}
