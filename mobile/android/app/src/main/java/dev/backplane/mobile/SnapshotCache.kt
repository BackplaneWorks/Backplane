package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Per-hub, split, atomic local snapshot cache and pure delta-reconciliation helpers.
 *
 * Layout under `<rootDir>/snap-v2/<safeHub>/`:
 * - `shell.json`: compact sidebar/lists/tabs/bots/route/scroll-anchor snapshot (~10–60 KB) for instant cold-launch first paint.
 * - `threads/<safeTid>.json`: per-thread entry/hash/cursor snapshot loaded synchronously only for the active thread and lazily for others.
 *
 * Every write is atomic (`.tmp` + rename) and bounded. Every read verifies `version` and exact `hub` identity to prevent cross-hub leaks.
 */
data class ScrollAnchor(
    val entryId: String,
    val offsetPx: Int = 0,
    val stick: Boolean = true,
)

data class ActiveRoute(
    val kind: String = "home", // "home" | "thread"
    val threadId: String = "",
    val homeTab: String = "",
)

data class ShellSnapshot(
    val hub: String,
    val epoch: String = "",
    val seq: Long = 0L,
    val savedAt: Long = 0L,
    val projects: List<DProject> = emptyList(),
    val threads: List<DThread> = emptyList(),
    val features: Set<String> = emptySet(),
    val sectionsJson: JSONArray? = null,
    val groupsToJson: JSONArray? = null,
    val sideTabsJson: JSONArray? = null,
    val machinesJson: JSONArray? = null, // the machine switcher's rows; null in a snapshot written before they were kept
    val homeJson: JSONObject? = null,
    val presenceJson: JSONObject? = null,
    val fleetJson: JSONObject? = null,
    val bots: List<DataClient.Bot> = emptyList(),
    val rooms: List<DataClient.Room> = emptyList(),
    val swarmsJson: JSONArray? = null,
    val shellHashes: Map<String, String> = emptyMap(),
    val activeRoute: ActiveRoute = ActiveRoute(),
    val scrollAnchors: Map<String, ScrollAnchor> = emptyMap(),
)

data class ThreadSnapshot(
    val hub: String,
    val threadId: String,
    val epoch: String = "",
    val seq: Long = 0L,
    val older: String? = null,
    val ids: List<String> = emptyList(),
    val hashes: Map<String, String> = emptyMap(),
    val entries: List<DEntry> = emptyList(),
    /** `older` is the cursor right before the first entry. Not so (or a file from before this was kept): it says nothing, and the next open asks. */
    val exact: Boolean = true,
    /** Page starts among [entries]: a page's first entry, the cursor before it (null: the beginning). Read when a save trims; not in the file. */
    val starts: Map<String, String?> = emptyMap(),
)

class SnapshotCache(private val rootDir: File) {
    companion object {
        const val VERSION = 2
        const val SHELL_MAX_BYTES = 768 * 1024
        const val THREAD_MAX_BYTES = 256 * 1024
        const val MAX_CACHED_THREADS = 24
        const val MAX_THREAD_ENTRIES = 80
        const val MAX_SCROLL_ANCHORS = 24

        internal fun safeName(raw: String): String =
            raw.map { if (it.isLetterOrDigit() || it == '.' || it == '-') it else '_' }.joinToString("").take(120)

        private val writeLock = Any()

        internal fun atomicWrite(target: File, text: String): Boolean = synchronized(writeLock) {
            target.parentFile?.mkdirs()
            val tmp = File(target.parentFile, "${target.name}.${System.nanoTime()}.tmp")
            runCatching {
                tmp.writeText(text, Charsets.UTF_8)
                if (!tmp.renameTo(target)) {
                    target.delete()
                    check(tmp.renameTo(target)) { "rename failed for ${target.name}" }
                }
                true
            }.getOrElse {
                tmp.delete()
                false
            }
        }

        /** True only when a hub refusal explicitly indicates the thread no longer exists (never transient/auth errors). */
        fun isUnknownThreadError(message: String?): Boolean {
            val m = message?.lowercase() ?: return false
            return "unknown thread" in m || "thread not found" in m || "notfound" in m || "thread deleted" in m
        }

        /** Merge one pushed thread row into [existing]; returns `(existing, false)` if already equal without re-sorting. */
        fun mergePushedThread(existing: List<DThread>, pushed: DThread): Pair<List<DThread>, Boolean> {
            val idx = existing.indexOfFirst { it.id == pushed.id }
            if (idx >= 0 && existing[idx] == pushed) return existing to false
            val next = if (idx >= 0) {
                existing.toMutableList().apply { this[idx] = pushed }
            } else {
                existing + pushed
            }
            return next.sortedByDescending { it.updatedAt } to true
        }

        fun entryToJson(o: DEntry, forDisk: Boolean = true): JSONObject = JSONObject()
            .put("id", o.id)
            .put("kind", o.kind)
            .put("text", o.text)
            .put("at", o.at)
            .apply {
                o.clientId?.let { put("clientId", it) }
                o.replaces?.let { put("replaces", it) }
                if (o.live && !forDisk) put("live", true)
                if (o.h.isNotEmpty()) put("h", o.h)
                if (o.queued) put("queued", true)
                if (o.agentOnly) put("agentOnly", true)
                if (o.label.isNotEmpty()) put("label", o.label)
                if (o.tone.isNotEmpty()) put("tone", o.tone)
                if (o.folds) put("folds", true)
                if (o.card.isNotEmpty()) put("card", o.card)
                if (o.attachments.isNotEmpty()) {
                    put("attachments", JSONArray(o.attachments.map { a ->
                        JSONObject().put("id", a.id).put("name", a.name).put("mime", a.mime).put("bytes", a.bytes)
                    }))
                }
                if (o.attached.isNotEmpty()) {
                    put("attached", JSONArray(o.attached.map { a ->
                        JSONObject().put("name", a.name).put("path", a.path)
                    }))
                }
                if (o.files.isNotEmpty()) {
                    put("files", JSONArray(o.files.map { f ->
                        JSONObject().put("path", f.path).put("name", f.name).put("size", f.size)
                            .put("open", f.open).put("project", f.project).put("absPath", f.absPath)
                    }))
                }
                if (o.images.isNotEmpty()) put("images", JSONArray(o.images))
                if (o.imageEntry.isNotEmpty()) put("imageEntry", o.imageEntry)
                if (o.links.isNotEmpty()) put("links", namedLinksJson(o.links))
                if (o.refs.isNotEmpty()) {
                    put("refs", JSONArray(o.refs.map { r ->
                        JSONObject().put("word", r.word).put("kind", r.kind).put("id", r.id)
                            .put("label", r.label).put("desc", r.desc).put("state", r.state)
                    }))
                }
                o.replyTo?.let { put("replyTo", JSONObject().put("id", it.id).put("quote", it.quote)) }
                if (o.replyAlso.isNotEmpty()) put("replyAlso", JSONArray(o.replyAlso.map { JSONObject().put("id", it.id).put("quote", it.quote) }))
                o.voice?.let { v ->
                    put("voice", JSONObject().put("stt", v.stt).put("edited", v.edited)
                        .apply { v.conf?.let { put("conf", it) } }
                        .put("doubt", JSONArray(v.doubt)))
                }
                o.restore?.let { r -> put("restore", JSONObject().put("turn", r.turn).put("commit", r.commit).put("info", r.info)) }
                o.copy?.let { put("copy", copyJson(it)) }
                o.handoff?.let { put("handoff", handoffJson(it)) }
                o.push?.let { put("push", pushJson(it)) }
                if (o.launched.isNotEmpty()) {
                    put("launched", JSONArray(o.launched.map { l ->
                        JSONObject().put("threadId", l.threadId).put("title", l.title)
                            .put("projectId", l.projectId).put("projectName", l.projectName)
                            .put("machine", l.machine).put("label", l.label)
                            .put("url", l.url).put("replyTo", l.replyTo).put("at", l.at)
                    }))
                }
                o.term?.let { t ->
                    put("term", JSONObject().put("key", t.key).put("id", t.id).put("title", t.title)
                        .put("cols", t.cols).put("rows", t.rows).put("cmd", t.cmd))
                }
                o.tool?.let { t ->
                    put("tool", JSONObject().put("name", t.name).put("summary", t.summary)
                        .put("state", t.state).put("sub", t.sub).put("result", t.result))
                }
                o.ask?.let { a ->
                    put("ask", JSONObject().put("id", a.id).put("state", a.state).put("kind", a.kind)
                        .put("revise", a.revise).put("head", a.head).put("question", a.question)
                        .put("multi", a.multi).put("allowOther", a.allowOther)
                        .put("answered", a.answered ?: JSONObject.NULL)
                        .put("options", JSONArray(a.options.map {
                            JSONObject().put("id", it.id).put("label", it.label).put("description", it.description)
                        })))
                }
            }

        fun projectToJson(p: DProject): JSONObject = JSONObject()
            .put("id", p.id)
            .put("title", p.title)
            .put("root", p.root)
            .put("threadCount", p.threadCount)
            .apply { p.settledCount?.let { put("settledCount", it) } }
            .put("updatedAt", p.updatedAt)
            .put("waiting", p.waiting)
            .put("also", p.also)
            .put("mark", markJson(p.mark))
            .put("icon", p.icon)
            .put("css", p.css)
            .put("key", p.key)
            .put("gone", p.gone)
            .put("runsOn", p.runsOn)
            .put("newOn", JSONArray(p.newOn.map { n ->
                JSONObject().put("value", n.value).put("label", n.label).put("away", n.away)
            }))

        fun threadToJson(t: DThread): JSONObject = JSONObject()
            .put("id", t.id)
            .put("project", t.project)
            .put("title", t.title)
            .put("state", t.state)
            .put("updatedAt", t.updatedAt)
            .put("pinned", t.pinned)
            .put("pinOrder", t.pinOrder)
            .put("settled", t.settled)
            .put("settledAt", t.settledAt)
            .put("archived", t.archived)
            .put("provider", t.provider)
            .put("model", t.model)
            .put("effort", t.effort)
            .put("runtime", t.runtime)
            .put("chip", t.chip)
            .put("chipResetAt", t.chipResetAt)
            .put("preview", t.preview)
            .put("waiting", t.waiting)
            .put("parent", t.parent)
            .put("history", t.history)
            .put("status", t.status)
            .put("mark", markJson(t.mark))
            .put("swarm", t.swarm)
            .put("forkOf", t.forkOf)
            .put("bot", t.bot)
            .put("ctxPct", t.ctxPct)
            .put("suggest", t.suggest)
            .apply {
                t.memory?.let { m ->
                    put("memory", JSONObject().put("done", m.done).put("total", m.total).put("state", m.state)
                        .put("line", m.line).put("status", m.status).put("lines", m.lines).put("viewLine", m.viewLine))
                }
                t.planMode?.let { put("planMode", planModeJson(it)) }
            }

        /** True when the hub epoch changed and all cached seq/hashes must be invalidated before syncing. */
        fun isEpochChanged(prevEpoch: String, newEpoch: String): Boolean =
            prevEpoch.isNotEmpty() && newEpoch.isNotEmpty() && prevEpoch != newEpoch

        class Window(val entries: List<DEntry>, val older: String?, val exact: Boolean)

        /** The newest [limit] entries at most, from a page start among them, with that page's cursor. With none there the cursor is unknown (not
         *  `exact`): never the untrimmed window's, which would hide the entries between for good. (iOS: SnapshotReconcile.trimWindowForDisk) */
        fun trimWindow(entries: List<DEntry>, older: String?, starts: Map<String, String?>, limit: Int): Window {
            if (entries.size <= limit) return Window(entries, older, true)
            val from = entries.size - limit
            for (i in from until entries.size) if (entries[i].id in starts) return Window(entries.subList(i, entries.size), starts[entries[i].id], true)
            return Window(entries.takeLast(limit), null, false)
        }

        /** The cursor after `thread.open`: the reader's own while pages above the hub's newest one are kept, else that page's. */
        fun olderAfterOpen(merged: List<DEntry>, serverIds: List<String>?, mine: String?, page: String?): String? {
            val first = merged.firstOrNull()?.takeUnless { it.sending || it.failed } ?: return page
            return if (serverIds != null && first.id !in serverIds) mine else page
        }

        /** Whether an open's reply says nothing new of a newest page that shows no entry at all (activity that is not shown; its ids are then []): the
         *  page starts at the same cursor as last time. What is held is above it, whole, and stays. Otherwise there may be entries between the
         *  two, and only the page's own cursor leads to them. */
        fun sameEmptyPage(serverIds: List<String>?, page: String?, last: String?): Boolean = serverIds?.isEmpty() == true && page != null && page == last

        /**
         * Pure reconciliation for a thread's entry list on `thread.open` / delta reconnect.
         *
         * Guarantees:
         * 1. `unchanged == true` returns [existing] by reference (zero churn, zero scroll jump).
         * 2. Preserves any older loaded pages (entries strictly preceding the newest server window).
         * 3. Handles `replaces` and finalized-over-live streaming updates without duplicating bubbles or regressing finalized text back to an older `live:true` partial.
         * 4. Deduplicates in-flight local `sending`/`failed` entries against server entries with matching `clientId`.
         * 5. Returns [existing] by reference when the reconciled list is equal to [existing].
         */
        fun reconcileThreadEntries(
            existing: List<DEntry>,
            delta: List<DEntry>,
            serverIds: List<String>?,
            unchanged: Boolean,
        ): List<DEntry> {
            if (unchanged) return existing

            val byId = HashMap<String, DEntry>(existing.size + delta.size)
            for (e in existing) byId[e.id] = e
            for (e in delta) {
                val prev = byId[e.id]
                // Never regress a finalized entry back to an older streaming partial of the same id.
                if (prev != null && !prev.live && e.live && e.text.length <= prev.text.length) continue
                byId[e.id] = e
                e.replaces?.let { rep ->
                    if (rep != e.id) byId.remove(rep)
                }
            }

            val windowIds = serverIds ?: delta.map { it.id }
            val freshWindow = windowIds.mapNotNull { byId[it] }

            // Preserve any older pages the reader had loaded before the newest page window.
            val windowIdSet = windowIds.toHashSet()
            val replacedSet = delta.mapNotNull { it.replaces }.toHashSet()
            val olderPrefix = if (windowIds.isNotEmpty() && existing.isNotEmpty()) {
                val firstOverlap = existing.indexOfFirst { it.id in windowIdSet || it.id in replacedSet }
                if (firstOverlap > 0) {
                    existing.subList(0, firstOverlap).filter { !it.sending && !it.failed && it.id !in windowIdSet && it.id !in replacedSet }
                } else {
                    emptyList()
                }
            } else {
                emptyList()
            }

            val committed = olderPrefix + freshWindow
            val merged = committed + unsent(existing, committed)
            return if (merged == existing) existing else merged
        }

        /**
         * The rows of [held] still to be sent (or given up as "Not sent"), without those whose message stands in [page]: the hub's entry carries the
         * sender's clientId only while the hub remembers the send, but its id is that clientId always.
         */
        fun unsent(held: List<DEntry>, page: List<DEntry>): List<DEntry> {
            val there = HashSet<String>(page.size * 2)
            for (e in page) { there.add(e.id); e.clientId?.let { there.add(it) } }
            return held.filter { (it.sending || it.failed) && (it.clientId == null || it.clientId !in there) }
        }

        /**
         * Pure reconciliation for a single pushed `entry` frame (handles mid-stream `live:true` -> final commit
         * replacement, `replaces`, and outbox `clientId` dedup).
         */
        fun reconcilePushedEntry(existing: List<DEntry>, incoming: DEntry): List<DEntry> {
            // my own message, also one already given up as "Not sent": the hub had it all the same
            val mine = existing.indexOfFirst {
                (it.sending || it.failed) && ((it.clientId == incoming.clientId && incoming.clientId != null) || it.clientId == incoming.id)
            }
            val rep = incoming.replaces?.let { r -> existing.indexOfFirst { it.id == r } } ?: -1
            val same = existing.indexOfFirst { it.id == incoming.id }

            // Never regress a finalized entry back to an older streaming partial.
            if (same >= 0) {
                val cur = existing[same]
                if (!cur.live && incoming.live && incoming.text.length <= cur.text.length) return existing
            }

            val out = when {
                mine >= 0 && same >= 0 && same != mine -> existing.toMutableList().also { it[same] = incoming; it.removeAt(mine) }
                mine >= 0 -> existing.toMutableList().also { it[mine] = incoming }
                rep >= 0 -> existing.toMutableList().also { it[rep] = incoming }.let { m ->
                    var seen = false
                    m.filter { x ->
                        if (x.id == incoming.id) {
                            if (seen) false else { seen = true; true }
                        } else true
                    }
                }
                same >= 0 -> existing.toMutableList().also { it[same] = incoming }
                else -> existing + incoming
            }
            return if (out == existing) existing else out
        }

        /**
         * Find the LazyColumn item index matching a saved [ScrollAnchor] (by stable entry id, including folded tool runs).
         * Returns `null` when following the tail (`anchor.stick == true`) or when the anchor entry is not present.
         */
        fun resolveScrollAnchorIndex(anchor: ScrollAnchor?, rows: List<DRow>): Pair<Int, Int>? {
            if (anchor == null || anchor.stick || anchor.entryId.isEmpty()) return null
            val rowIdx = rows.indexOfFirst { r ->
                when (r) {
                    is DRow.Entry -> r.entry.id == anchor.entryId || r.id == anchor.entryId
                    is DRow.Fold -> r.id == anchor.entryId || r.fold.items.any { it.id == anchor.entryId }
                }
            }
            if (rowIdx < 0) return null
            return rowIdx to anchor.offsetPx.coerceAtLeast(0)
        }

        /**
         * Extract a stable entry ID from a LazyColumn's current first visible item index.
         */
        fun captureAnchorEntryId(firstVisibleIndex: Int, rows: List<DRow>): String {
            val row = rows.getOrNull(firstVisibleIndex) ?: return ""
            return when (row) {
                is DRow.Entry -> row.entry.id
                is DRow.Fold -> row.fold.items.firstOrNull()?.id ?: row.id
            }
        }
    }

    private fun hubDir(hub: String): File = File(File(rootDir, "snap-v2"), safeName(hub))
    private fun shellFile(hub: String): File = File(hubDir(hub), "shell.json")
    private fun threadsDir(hub: String): File = File(hubDir(hub), "threads")
    private fun threadFile(hub: String, threadId: String): File = File(threadsDir(hub), "${safeName(threadId)}.json")

    fun loadShell(hub: String): ShellSnapshot? = runCatching {
        val f = shellFile(hub)
        if (!f.exists() || f.length() !in 1..SHELL_MAX_BYTES.toLong()) return null
        val j = JSONObject(f.readText(Charsets.UTF_8))
        if (j.optInt("version") != VERSION || j.optString("hub") != hub) return null
        val features = j.optJSONArray("features")?.let { a ->
            (0 until a.length()).mapNotNull { a.optString(it).takeIf(String::isNotEmpty) }.toSet()
        } ?: emptySet()
        val bots = j.optJSONArray("bots")?.let { a ->
            (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map {
                DataClient.Bot(
                    it.optString("id"), it.optString("name"), it.optString("thread"), it.optBoolean("uber"),
                    it.optString("markShort"), it.optString("note"), it.optBoolean("delete"), it.optInt("look"), it.optString("color"),
                    it.optJSONObject("ask")?.let { ak -> DataClient.Ask(ak.optString("title"), ak.optString("body"), ak.optString("yes")) } ?: DataClient.Ask(),
                )
            }
        } ?: emptyList()
        val rooms = j.optJSONArray("rooms")?.let { a ->
            (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map {
                DataClient.Room(it.optString("id"), it.optString("name"), it.optString("markShort"), it.optBoolean("delete"), it.optString("project"))
            }
        } ?: emptyList()
        val shellHashes = HashMap<String, String>()
        j.optJSONObject("shellHashes")?.let { h -> h.keys().forEach { k -> shellHashes[k] = h.optString(k) } }
        val ar = j.optJSONObject("activeRoute")?.let {
            ActiveRoute(it.optString("kind", "home"), it.optString("threadId", ""), it.optString("homeTab", ""))
        } ?: ActiveRoute()
        val anchors = HashMap<String, ScrollAnchor>()
        j.optJSONObject("scrollAnchors")?.let { sa ->
            sa.keys().forEach { k ->
                sa.optJSONObject(k)?.let { a ->
                    anchors[k] = ScrollAnchor(a.optString("entryId"), a.optInt("offsetPx", 0), a.optBoolean("stick", true))
                }
            }
        }
        ShellSnapshot(
            hub = hub,
            epoch = j.optString("epoch", ""),
            seq = j.optLong("seq", 0L),
            savedAt = j.optLong("savedAt", 0L),
            projects = parseProjects(j.optJSONArray("projects")),
            threads = parseThreads(j.optJSONArray("threads")),
            features = features,
            sectionsJson = j.optJSONArray("sections"),
            groupsToJson = j.optJSONArray("groupsTo"),
            sideTabsJson = j.optJSONArray("sideTabs"),
            machinesJson = j.optJSONArray("machines"),
            homeJson = j.optJSONObject("home"),
            presenceJson = j.optJSONObject("presence"),
            fleetJson = j.optJSONObject("fleet"),
            bots = bots,
            rooms = rooms,
            swarmsJson = j.optJSONArray("swarms"),
            shellHashes = shellHashes,
            activeRoute = ar,
            scrollAnchors = anchors,
        )
    }.getOrNull()

    fun saveShell(s: ShellSnapshot): Boolean {
        val j = JSONObject()
            .put("version", VERSION)
            .put("hub", s.hub)
            .put("epoch", s.epoch)
            .put("seq", s.seq)
            .put("savedAt", if (s.savedAt > 0L) s.savedAt else System.currentTimeMillis())
            .put("projects", JSONArray(s.projects.map(::projectToJson)))
            .put("threads", JSONArray(s.threads.map(::threadToJson)))
            .put("features", JSONArray(s.features.sorted()))
            .apply {
                s.sectionsJson?.let { put("sections", it) }
                s.groupsToJson?.let { put("groupsTo", it) }
                s.sideTabsJson?.let { put("sideTabs", it) }
                s.machinesJson?.let { put("machines", it) }
                s.homeJson?.let { put("home", it) }
                s.presenceJson?.let { put("presence", it) }
                s.fleetJson?.let { put("fleet", it) }
                s.swarmsJson?.let { put("swarms", it) }
            }
            .put("bots", JSONArray(s.bots.map {
                JSONObject().put("id", it.id).put("name", it.name).put("thread", it.thread).put("uber", it.uber)
                    .put("markShort", it.mark).put("note", it.note).put("delete", it.delete)
                    .put("look", it.look).put("color", it.color)
                    .put("ask", JSONObject().put("title", it.ask.title).put("body", it.ask.body).put("yes", it.ask.yes))
            }))
            .put("rooms", JSONArray(s.rooms.map {
                JSONObject().put("id", it.id).put("name", it.name).put("markShort", it.mark).put("delete", it.delete).put("project", it.project)
            }))
            .put("shellHashes", JSONObject().also { o -> s.shellHashes.forEach { (k, v) -> o.put(k, v) } })
            .put("activeRoute", JSONObject().put("kind", s.activeRoute.kind).put("threadId", s.activeRoute.threadId).put("homeTab", s.activeRoute.homeTab))
            .put("scrollAnchors", JSONObject().also { o ->
                s.scrollAnchors.entries.take(MAX_SCROLL_ANCHORS).forEach { (k, a) ->
                    o.put(k, JSONObject().put("entryId", a.entryId).put("offsetPx", a.offsetPx).put("stick", a.stick))
                }
            })

        var data = j.toString()
        if (data.toByteArray(Charsets.UTF_8).size > SHELL_MAX_BYTES) {
            // Shed lowest-priority bulk if over budget while keeping core lists/route intact.
            j.remove("swarms")
            data = j.toString()
        }
        if (data.toByteArray(Charsets.UTF_8).size > SHELL_MAX_BYTES) return false
        return atomicWrite(shellFile(s.hub), data)
    }

    fun loadThread(hub: String, threadId: String): ThreadSnapshot? = runCatching {
        val f = threadFile(hub, threadId)
        if (!f.exists() || f.length() !in 1..THREAD_MAX_BYTES.toLong()) return null
        val j = JSONObject(f.readText(Charsets.UTF_8))
        if (j.optInt("version") != VERSION || j.optString("hub") != hub || j.optString("thread") != threadId) return null
        val ids = j.optJSONArray("ids")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList()
        val hashes = HashMap<String, String>()
        j.optJSONObject("hashes")?.let { h -> h.keys().forEach { k -> hashes[k] = h.optString(k) } }
        val older = if (j.has("older") && !j.isNull("older")) j.optString("older").ifEmpty { null } else null
        ThreadSnapshot(
            hub = hub,
            threadId = threadId,
            epoch = j.optString("epoch", ""),
            seq = j.optLong("seq", 0L),
            older = older,
            ids = ids,
            hashes = hashes,
            entries = parseEntries(j.optJSONArray("entries")),
            exact = j.optBoolean("exact", false),
        )
    }.getOrNull()

    fun saveThread(t: ThreadSnapshot): Boolean {
        val clean = t.entries.filter { !it.sending && !it.failed }
        var limit = MAX_THREAD_ENTRIES
        while (true) {
            val window = trimWindow(clean, t.older, t.starts, limit); val keep = window.entries
            val j = JSONObject()
                .put("version", VERSION)
                .put("hub", t.hub)
                .put("thread", t.threadId)
                .put("epoch", t.epoch)
                .put("seq", t.seq)
                .put("older", window.older ?: JSONObject.NULL)
                .put("exact", t.exact && window.exact)
                .put("ids", JSONArray(t.ids))
                .put("hashes", JSONObject().also { o -> t.hashes.forEach { (k, v) -> o.put(k, v) } })
                .put("entries", JSONArray(keep.map { entryToJson(it, forDisk = true) }))
            val data = j.toString()
            if (data.toByteArray(Charsets.UTF_8).size <= THREAD_MAX_BYTES) {
                return atomicWrite(threadFile(t.hub, t.threadId), data)
            }
            if (keep.size <= 1) return false
            limit = keep.size / 2
        }
    }

    fun deleteThread(hub: String, threadId: String) {
        threadFile(hub, threadId).delete()
    }

    /** Keep at most [MAX_CACHED_THREADS] thread files per hub, always retaining [pinnedIds]. */
    fun pruneThreads(hub: String, pinnedIds: Set<String>) {
        val dir = threadsDir(hub)
        val files = dir.listFiles()?.filter { it.isFile && it.name.endsWith(".json") } ?: return
        if (files.size <= MAX_CACHED_THREADS) return
        val pinnedNames = pinnedIds.map { "${safeName(it)}.json" }.toSet()
        val evictable = files.filter { it.name !in pinnedNames }.sortedBy { it.lastModified() }
        val dropCount = files.size - MAX_CACHED_THREADS
        evictable.take(dropCount).forEach { it.delete() }
    }

    fun deleteHub(hub: String) {
        hubDir(hub).deleteRecursively()
    }

    fun clearAll() {
        File(rootDir, "snap-v2").deleteRecursively()
    }
}
