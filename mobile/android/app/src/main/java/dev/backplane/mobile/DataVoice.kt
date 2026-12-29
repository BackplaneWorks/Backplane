package dev.backplane.mobile

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.*
import org.json.JSONObject

/** The text rules of dictation, in characters (code points), pure: the hub's `edit` frame applied at the thread's mark (place::apply). */
object VoiceText {
    /** The Save of the TypeSafe key: name, purpose. Any other key Save of the page is the OpenAI key's. */
    private const val JEV_KEY = "typesafe-api-key\u001f"
    /** Settings, Voice: the box whose text a button sends; null for a button that sends its own value. */
    fun box(action: String, value: String): String? = when (action) { "secret-save" -> if (value.startsWith(JEV_KEY)) "tskey" else "kval"; "voice-term" -> "vterm"; "voice-phrases" -> "vphrase"; "voice-jev-model" -> "vjevmodel"; "voice-always-ignore" -> "valwign"; else -> null }
    /** What a press sends, `typed` being the boxes the person changed; null: nothing. A box not touched is not sent (an empty one would clear what the hub
     *  keeps). Emptied by hand, the model and the apps are cleared; the keys, the phrases and the terms have nothing to clear that way. */
    fun sends(action: String, value: String, typed: Map<String, String>): String? {
        val text = typed[box(action, value) ?: return value] ?: return null
        return if (text.isBlank() && action in setOf("secret-save", "voice-term", "voice-phrases")) null else text
    }
    data class Applied(val text: String, val mark: Int, val caret: Int)
    fun length(s: String) = s.codePointCount(0, s.length)
    /** UTF-16 index of the c-th character (the end when c is past it). */
    fun index(s: String, c: Int): Int = s.offsetByCodePoints(0, c.coerceIn(0, length(s)))
    /** Replace the `back` characters before the mark and the `del` after it with `ins`; the mark goes `adv`, the caret `to` past where that began (the
     *  old mark less `back`; `back` is a voice command taking words back). A mark past the end is the end. */
    fun edit(text: String, mark: Int, del: Int, ins: String, adv: Int, to: Int, back: Int = 0): Applied {
        val n = length(text); val m = mark.coerceIn(0, n); val end = minOf(m + del, n); val s = maxOf(0, m - back)
        val out = text.substring(0, index(text, s)) + ins + text.substring(index(text, end))
        return Applied(out, s + adv, s + to)
    }
    /** Undo of a voice send: the taken text back in front of what was dictated since; the mark moves as typing before it would. */
    fun undo(taken: String, now: String, mark: Int): Pair<String, Int> {
        if (now.isBlank()) return taken to length(taken)
        val t = taken + (if (taken.endsWith("\n")) "" else " ") + now
        return t to (mark + length(t) - length(now))
    }
    /** The person typed: the mark moves with what changed before it. */
    fun shift(old: String, new: String, mark: Int): Int {
        val a = old.codePoints().toArray(); val b = new.codePoints().toArray()
        var p = 0
        while (p < a.size && p < b.size && a[p] == b[p]) p++
        if (p >= mark) return mark
        return maxOf(mark + b.size - a.size, p)
    }
    /** Only attach voice metadata when there are spoken words, and either there are no attachments or the hub supports voice+attachments together. */
    fun shouldMarkVoice(text: String, hasAttachments: Boolean, hubSupportsVoiceAttachments: Boolean): Boolean =
        text.isNotBlank() && (!hasAttachments || hubSupportsVoiceAttachments)
    /** Whether hold-to-talk release should auto-send (defaults to true when omitted by an older hub). */
    fun shouldSendHeld(view: JSONObject?): Boolean = view?.optBoolean("auto_send", true) != false
}

/** Dictation on the phone (docs/PHONE-DATA.md): the hub decides everything; this keeps the mark per thread, the recorder and what the hub last drew. */
object DataVoice {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    var views by mutableStateOf<Map<String, JSONObject>>(emptyMap()); private set
    var level by mutableIntStateOf(0); private set
    /** Settings, Voice: the hub's rows. */
    var rows by mutableStateOf<List<JSONObject>>(emptyList()); private set
    var pageError by mutableStateOf(""); private set
    private val marks = HashMap<String, Int>()
    /** This session's sends while dictating, and the number of the last edit written, per thread (the hub's `Reader::cut`). */
    private val cuts = HashMap<String, Int>(); private val seqs = HashMap<String, Int>()
    private val recorder: VoiceRecorder = VoiceRecorder({ th -> scope.launch { redraw(th) } }) { th, lost, over, up -> scope.launch { if (!up.dropped) uploaded(th, lost, over) } }
    /** Threads whose last dictation did not all reach the hub: the strip says so until it is closed or dictation starts again. */
    private val lost = HashSet<String>()

    val available get() = DataClient.has("voice")
    fun on(tid: String) = views[tid]?.optBoolean("on") == true
    fun hasFixes(tid: String): Boolean { val v = views[tid] ?: return false; return v.optJSONArray("fixes")?.length().let { it != null && it > 0 } || (v.has("ask") && !v.isNull("ask")) }

    private fun show(tid: String, v: JSONObject) {
        // the hub's own words for it come back when the upload is over and the hub still listens
        v.optString("was").ifEmpty { null }?.let { v.put("status", it); v.remove("was") }
        if (v.optBoolean("on") && recorder.sending(tid)) v.put("was", v.optString("status")).put("status", Msg.voice_finishing)
        if (tid in lost && v.optString("note").isEmpty()) v.put("note", Msg.voice_error(Msg.upload_incomplete)).put("bad", true)
        views = views + (tid to v)
    }
    private fun redraw(tid: String) { views[tid]?.let { show(tid, JSONObject(it.toString())) } }
    /** A recording's upload is over: `n` bytes never arrived; `over`: because the hub had ended the session. */
    private fun uploaded(tid: String, n: Int, over: Boolean) {
        if (n > 0) { lost.add(tid); sendOnEnd.remove(tid) } // a message held to talk stays in the draft
        if (over) ended(tid)
        // always on: the hub starts it again a second after a session's end (`audio`); if not, and it is not paused, it was switched off elsewhere
        if (over && always) scope.launch { delay(3000); if (always && !alwaysWaits && !recorder.active && alwaysPaused.isEmpty()) always = false }
        if (n > 0 && !views.containsKey(tid)) show(tid, JSONObject().put("on", false)) else redraw(tid)
        if (!on(tid)) sendHeld(tid)
    }
    private fun local(tid: String, note: String) = show(tid, JSONObject().put("on", false).put("note", note).put("bad", true))
    private fun ended(tid: String) { marks.remove(tid); cuts.remove(tid); seqs.remove(tid); if (countdown == tid) countdown = null; level = 0 }

    /** The mic chip: start listening into the thread (the caller holds the RECORD_AUDIO permission), or stop. */
    fun press(tid: String) {
        if (recorder.sending(tid)) return // its last words are still on their way
        if (on(tid) || (recorder.active && recorder.thread == tid)) { stop(tid); return }
        if (late.takes(tid, System.nanoTime() / 1_000_000)) return
        val link = DataClient.link ?: return
        val tf = DataClient.field(tid)
        val caret = VoiceText.length(tf.text.substring(0, tf.selection.start.coerceIn(0, tf.text.length)))
        marks[tid] = caret; cuts.remove(tid); seqs.remove(tid); if (lost.remove(tid)) views[tid]?.let { show(tid, JSONObject(it.toString()).put("note", "").put("bad", false)) }
        if (!recorder.start(tid, link, false, { tellStop(tid) })) { local(tid, Msg.android_mic_failed); return }
        scope.launch {
            try {
                withTimeoutOrNull(6000) { while (askOld()) delay(300) } // it records already; a start beside the old session is refused
                val path = DataClient.call("voice.start", JSONObject().put("thread", tid).put("draft", tf.text).put("caret", caret)).optString("path")
                // a recording begun while the line was away is dropped as the app dials again: the hub must not go on listening to nobody
                if (path.isEmpty()) recorder.gone() else if (!recorder.address(path)) tellStop(tid)
            } catch (e: Exception) { recorder.gone(); local(tid, e.message ?: Msg.android_dictation_failed) }
        }
    }
    fun stop(tid: String) {
        if (recorder.sending(tid)) return
        val here = recorder.active && (tid.isEmpty() || recorder.thread == tid)
        scope.launch { if (!here || !withContext(Dispatchers.IO) { recorder.stop() }) tellStop(tid) else redraw(recorder.thread) }
    }
    /** Always-on's stop, on the upload's own thread: the last request goes when the hub has it (a second at most). A session that ends before the hub knows
     *  of the stop is started again by the hub, beside the phone's next one. */
    private fun tellAlwaysStop() { runBlocking { withTimeoutOrNull(1000) { withContext(Dispatchers.Main) { runCatching { DataClient.call("voice.stop") } } } } }
    /** The hub hears of a stop ("" always on). */
    private fun tellStop(tid: String) { scope.launch { runCatching { DataClient.call("voice.stop", if (tid.isEmpty()) JSONObject() else JSONObject().put("thread", tid)) } } }
    /** The microphone off, the hub knowing it or gone; what was heard still goes. */
    private fun micOff() { scope.launch { val tid = recorder.thread; if (withContext(Dispatchers.IO) { recorder.stop(knows = true) }) redraw(tid) } }
    /** A recording runs, or its last words are still on their way. */
    val dictating: Boolean get() = recorder.active || recorder.busy
    /** The connection to the hub is gone, and the session with it (the hub ends it when its client goes). */
    fun down() {
        session.gone(); noWait(); always = false
        val tid = recorder.thread; if (!recorder.active && !recorder.busy) return
        // always on: nobody may have spoken, and a line that goes for a moment is no news
        if (!recorder.always) lost.add(tid)
        late.off(tid, System.nanoTime() / 1_000_000)
        if (holdStarted == tid) holdStarted = null // letting go later would leave the mark to send, and the next dictation would go by itself
        recorder.drop(); ended(tid); sendOnEnd.remove(tid); views[tid]?.let { show(tid, JSONObject(it.toString()).put("on", false)) }
    }
    /** A chip, the ask's buttons or the fix field's Save: the hub's action with the draft as it is now. */
    fun act(tid: String, action: String, value: String) {
        if (action == "voice-err" && lost.remove(tid)) views[tid]?.let { show(tid, JSONObject(it.toString()).put("note", "").put("bad", false)) }
        scope.launch {
            runCatching { DataClient.call("voice.act", JSONObject().put("thread", tid).put("action", action).put("value", value).put("draft", DataClient.field(tid).text)) }
                .onFailure { local(tid, it.message ?: "") }
        }
    }
    /** The message went: what was left to clarify in it goes too. While dictating, the words written so far went with it and what is said next starts the
     *  empty draft: the hub is told up to which edit (`seq`), and edits it made before it heard (`cut` behind ours) are dropped. */
    fun sent(tid: String) {
        if (countdown == tid) countdown = null
        if (views[tid]?.optBoolean("on") == true) {
            val n = (cuts[tid] ?: 0) + 1; cuts[tid] = n; marks[tid] = 0
            val p = JSONObject().put("thread", tid).put("action", "voice-clear").put("value", "").put("draft", "").put("cut", n).put("seq", seqs[tid] ?: 0)
            scope.launch { runCatching { DataClient.call("voice.act", p) } }
            return
        }
        if (hasFixes(tid)) act(tid, "voice-clear", "")
    }
    /** The person typed: the mark moves with what changed before it. */
    fun typed(tid: String, old: String, new: String) { marks[tid]?.let { marks[tid] = VoiceText.shift(old, new, it) }; if (meta.containsKey(tid)) typedIn.add(tid) }

    /** After opening a thread or a reconnect: what the hub shows now. */
    suspend fun refresh(tid: String) {
        val r = runCatching { DataClient.call("voice.view", JSONObject().put("thread", tid)) }.getOrNull() ?: return
        val v = r.optJSONObject("view") ?: return
        // asked before the hub had heard of a recording that began meanwhile: its answer does not end that (the hub's own frame or a refused upload does)
        if (!v.optBoolean("on") && recorder.active && recorder.thread == tid) return
        // the session a lost connection left behind: its end is told to nobody, and the mic button would stop it for ever instead of starting
        session.asked(tid, v.optBoolean("on")); if (session.ask == tid) return
        view(tid, v)
    }

    private fun view(tid: String, v: JSONObject) {
        v.optJSONObject("always")?.let { if (it.optBoolean("on")) alwaysPaused = it.optString("paused") }
        if (!v.optBoolean("on")) { if (recorder.thread == tid) recorder.gone(); ended(tid) }
        show(tid, v)
        if (!v.optBoolean("on")) sendHeld(tid)
    }
    /** Hold-to-talk let go: the session ended with its last words written and all the sound arrived; the draft goes unless auto-send is disabled. */
    private fun sendHeld(tid: String) {
        if (!recorder.sending(tid) && sendOnEnd.remove(tid) && VoiceText.shouldSendHeld(views[tid])) command(tid, "send", 0, JSONObject((meta[tid] ?: JSONObject()).toString()).put("via", "hold"))
    }
    private val late = LateStop()
    private val sendOnEnd = HashSet<String>(); private var holdStarted: String? = null
    /** Always on (the hub's always.rs), while the app is open: this phone runs it; Settings has it on; why it is paused; the thread open now. */
    var always by mutableStateOf(false); private set
    var alwaysWanted by mutableStateOf(false); private set
    var alwaysPaused by mutableStateOf(""); private set
    /** It listens again once the hub is done with the session before. */
    var alwaysWaits by mutableStateOf(false); private set
    private var restart: Job? = null; private val session = HubSession()
    private var openThread = ""; private var resumeAlways = false
    /** What the hub knows of each thread's dictated draft (its `meta` frame), and whether the person typed in it since. */
    private val meta = HashMap<String, JSONObject>(); private val typedIn = HashSet<String>()
    /** The message just sent by voice (thread, client id, words, attachments, reply): its bubble offers Undo for a moment. */
    data class Recent(val tid: String, val cid: String, val text: String, val images: List<ByteArray> = emptyList(), val files: List<DAttachedFile> = emptyList(), val reply: DReplyRef? = null)
    var recent by mutableStateOf<Recent?>(null); private set
    /** The mark a dictated message goes with: the hub's (`base`, or its last `meta`), "edited" when the person typed in it. */
    private fun voiceOf(tid: String, base: JSONObject?): JSONObject { val v = JSONObject((base ?: meta[tid] ?: JSONObject()).toString()); if (typedIn.remove(tid)) v.put("edited", true); meta.remove(tid); return v }
    /** The Send button on a dictated draft: it goes marked as spoken. Null when the draft is not dictated. */
    fun dictated(tid: String): JSONObject? { val m = meta[tid] ?: return null; if (!m.has("conf") || m.isNull("conf")) return null; return voiceOf(tid, m).put("via", "button") }
    /** Undo on the bubble of a message just sent by voice: the hub takes it back (out of the queue, or its turn stopped) and its words return to the draft. */
    fun unsend() {
        val r = recent ?: return; recent = null; DataClient.takeBack(r.tid, r.cid)
        scope.launch { runCatching { DataClient.call("voice.act", JSONObject().put("thread", r.tid).put("action", "voice-undo").put("value", r.cid).put("draft", "")) } }
        scope.launch { runCatching { DataClient.call("voice.act", JSONObject().put("thread", r.tid).put("action", "voice-undid").put("value", "send").put("draft", "")) } }
        if (r.text.isNotEmpty()) {
            val (t, m) = VoiceText.undo(r.text, DataClient.field(r.tid).text, marks[r.tid] ?: 0)
            if (marks.containsKey(r.tid)) marks[r.tid] = m
            DataClient.setField(r.tid, TextFieldValue(t, TextRange(t.length)), typed = false)
        }
        DataClient.restorePendingAttachments(r.tid, r.images, r.files)
        if (r.reply != null && r.tid !in DataClient.replying) DataClient.startReply(r.tid, r.reply)
    }
    /** The app connected: the hub says whether always-on is wanted (its `always` frame starts it). */
    fun connected() { if (available) scope.launch {
        recorder.takeOld()?.let { path -> HubSession.endOld({ q -> withContext(Dispatchers.IO) { recorder.there(path, q) } }) { if (session.ask != null) runCatching { DataClient.call("voice.stop") } } }
        runCatching { DataClient.call("voice.always") }
    } }
    /** The thread the person has open ("" none): the next message goes there (Bub's chat when none). */
    fun open(tid: String) {
        if (openThread == tid) return; openThread = tid
        if (always) scope.launch { runCatching { DataClient.call("voice.act", JSONObject().put("thread", "").put("action", "voice-target").put("value", tid).put("draft", "")) } }
    }
    fun alwaysStart() {
        if (DataClient.link == null || recorder.active || alwaysWaits) return
        if (session.free(recorder.busy)) { alwaysBegin(); return }
        always = true; alwaysPaused = ""; alwaysWaits = true
        restart = scope.launch {
            withTimeoutOrNull(40_000) { // after a stop the hub waits up to 15 s for the last sound, and up to 20 s for its words
                while (!session.free(recorder.busy)) {
                    askOld()
                    if (!session.free(recorder.busy)) delay(if (session.ask == null) 50 else 300)
                }
            }
            alwaysWaits = false; if (recorder.active) always = false else if (always) alwaysBegin()
        }
    }
    /** Is the session that a lost connection left behind still on? */
    private suspend fun askOld(): Boolean {
        val t = session.ask ?: return false
        runCatching { DataClient.call("voice.view", JSONObject().put("thread", t)) }.getOrNull()?.optJSONObject("view")?.let { session.asked(t, it.optBoolean("on")) }
        return session.ask != null
    }
    private fun noWait() { restart?.cancel(); alwaysWaits = false }
    private fun alwaysBegin() {
        val link = DataClient.link ?: return
        val tid = openThread
        if (!recorder.start(tid, link, true, { tellAlwaysStop() })) { always = false; return }
        always = true; alwaysPaused = ""; marks[tid] = 0
        scope.launch {
            val path = runCatching { DataClient.call("voice.start", JSONObject().put("thread", tid).put("draft", "").put("caret", 0).put("always", true)).optString("path") }.getOrDefault("")
            if (path.isEmpty()) { recorder.gone(); always = false } else recorder.address(path)
        }
    }
    /** The pill: stop listening (always-on is muted until pressed again), or listen. */
    fun alwaysToggle() {
        if (alwaysWaits) { noWait(); always = false } // the stop before it is told already, or goes with the last words
        else if (always) { always = false; stop("") } else alwaysStart()
    }
    /** The app went to the background (it stops listening) or came back (it listens again if it was). */
    fun background(away: Boolean) { if (away) { resumeAlways = always; if (always) alwaysToggle() } else if (resumeAlways) { resumeAlways = false; alwaysStart() } }
    /** Hold-to-talk: the hold begins (`start` starts dictation when it is off), or is let go (dictation stops and the message goes once its last words are in). */
    fun held(tid: String, begins: Boolean, start: () -> Unit) {
        // `start` may only have asked for the microphone: nothing is recorded yet, so there is no hold to let go of (and no draft to send)
        if (begins) { if (!on(tid)) { start(); if (recorder.active) holdStarted = tid }; return }
        if (holdStarted == tid) { holdStarted = null; sendOnEnd.add(tid); stop(tid) }
    }

    /** A `{"t":"voice"}` frame, to the client that started the session. */
    fun frame(o: JSONObject) {
        val tid = o.optString("thread")
        when (o.optString("ev")) {
            "view" -> o.optJSONObject("view")?.let { session.view(tid, it.optBoolean("on")); view(tid, it) }
            "level" -> level = o.optInt("v").coerceIn(0, 100)
            "edit" -> {
                if (o.has("cut") && o.optInt("cut") < (cuts[tid] ?: 0)) return // made before this phone's send: it belongs to nothing now
                if (o.has("seq")) seqs[tid] = o.optInt("seq")
                val tf = DataClient.field(tid)
                val r = VoiceText.edit(tf.text, marks[tid] ?: VoiceText.length(tf.text), o.optInt("del"), o.optString("ins"), o.optInt("adv"), o.optInt("to"), o.optInt("back"))
                marks[tid] = r.mark
                DataClient.setField(tid, TextFieldValue(r.text, TextRange(VoiceText.index(r.text, r.caret))), typed = false)
            }
            "draft" -> {
                val old = DataClient.field(tid).text; val new = o.optString("text")
                marks[tid]?.let { marks[tid] = VoiceText.shift(old, new, it) }
                DataClient.setField(tid, TextFieldValue(new, TextRange(new.length)), typed = false)
            }
            "command" -> { countdown = null; command(tid, o.optString("cmd"), o.optInt("cut"), o.optJSONObject("voice")) }
            "meta" -> o.optJSONObject("voice")?.let { meta[tid] = it }
            "countdown" -> countdown = if (o.optInt("ms") > 0) tid else null
            "always" -> { alwaysWanted = o.optBoolean("want"); if (alwaysWanted && !o.optBoolean("running") && !always) alwaysStart() else if (!alwaysWanted) { noWait(); if (always) micOff(); always = false; alwaysPaused = "" } }
            // stopped, but not here (another window, Settings)
            "stop" -> if (recorder.active && (always || recorder.thread == tid)) { always = false; micOff() }
            // always on started again by the hub: the microphone goes on into the new session
            "audio" -> { val path = o.optString("path"); val link = DataClient.link; if (always && path.isNotEmpty() && link != null) { if (!recorder.address(path)) { recorder.gone(); if (recorder.start(tid, link, true, { tellAlwaysStop() })) recorder.address(path) } } }
            "page" -> rows = jsonObjects(o.optJSONArray("rows"))
        }
    }

    /** A voice command's draft in its undo window (cmds.rs on the hub): a send goes when it ends, a cancel is gone; and what happened, shown a moment. */
    data class Pending(val id: Int, val tid: String, val text: String, val cmd: String)
    var pending by mutableStateOf<Pending?>(null); private set
    var said by mutableStateOf<Pair<String, String>?>(null); private set
    /** The thread whose end-of-turn countdown runs (the hub's `countdown`): it sends when that ends unless more is said or Keep talking is pressed. */
    var countdown by mutableStateOf<String?>(null); private set
    /** Keep talking: no end-of-turn send for this pause. */
    fun hold() { val t = countdown ?: return; countdown = null; scope.launch { runCatching { DataClient.call("voice.act", JSONObject().put("thread", t).put("action", "voice-hold").put("value", "").put("draft", "")) } } }
    private var nextPending = 0
    /** The hub's `command` frame: the whole draft is taken now (dictation goes on into the empty draft), and sent (or dropped, for cancel) after the
     *  undo window. A send goes as the Send button's does: turn.start, which steers a running turn. */
    private fun command(tid: String, cmd: String, cut: Int, voice: JSONObject? = null) {
        if (cmd != "send" && cmd != "cancel") return
        cuts[tid] = maxOf(cuts[tid] ?: 0, cut); marks[tid] = 0
        pending?.let { deliver(it.id) }
        val text = DataClient.field(tid).text
        if (cmd == "send") {
            if (text.isBlank() && !DataClient.hasPendingAttachments(tid)) return
            DataClient.setField(tid, TextFieldValue(""), typed = false)
            // it goes now, shown at once like a typed message; Undo is on its bubble for a moment
            val v = voiceOf(tid, voice); if (!v.has("via")) v.put("via", "command")
            val reply = DataClient.replying[tid]?.also { DataClient.dropReply(tid) }
            fun sendNow() {
                val (imgs, files) = DataClient.takePendingAttachments(tid)
                if (text.isBlank() && imgs.isEmpty() && files.isEmpty()) return
                val hasAtt = imgs.isNotEmpty() || files.isNotEmpty()
                val mark = if (VoiceText.shouldMarkVoice(text, hasAtt, DataClient.has("voiceAttachments"))) v else null
                val cid = DataClient.send(tid, text, images = imgs, voice = mark, reply = reply, files = files)
                if (cid.isEmpty()) return
                val r = Recent(tid, cid, text, imgs, files, reply); recent = r
                scope.launch { delay(4000); if (recent === r) recent = null }
            }
            if (DataClient.hasActiveUploads(tid)) {
                scope.launch { DataClient.awaitUploads(tid); sendNow() }
            } else {
                sendNow()
            }
            return
        }
        if (text.isBlank()) return
        DataClient.setField(tid, TextFieldValue(""), typed = false)
        val id = ++nextPending; pending = Pending(id, tid, text, cmd)
        scope.launch { delay(3000); deliver(id) }
    }
    fun deliver(id: Int) {
        val p = pending?.takeIf { it.id == id } ?: return
        pending = null
        val line = Msg.voice_cmd_cleared; said = p.tid to line
        scope.launch { delay(2000); if (said?.second == line) said = null }
    }
    /** Undo: the message stays; its text goes back in front of whatever was dictated since. */
    fun undo() {
        val p = pending ?: return; pending = null
        // the hub hears of it: an end-of-turn send undone teaches its threshold to wait a little more (on the hub only)
        scope.launch { runCatching { DataClient.call("voice.act", JSONObject().put("thread", p.tid).put("action", "voice-undid").put("value", p.cmd).put("draft", "")) } }
        val (t, m) = VoiceText.undo(p.text, DataClient.field(p.tid).text, marks[p.tid] ?: 0)
        if (marks.containsKey(p.tid)) marks[p.tid] = m
        DataClient.setField(p.tid, TextFieldValue(t, TextRange(t.length)), typed = false)
    }


    // ---- Settings, Voice
    suspend fun loadPage() {
        try { rows = jsonObjects(DataClient.call("voice.page").optJSONArray("rows")); pageError = "" } catch (e: Exception) { pageError = e.message ?: "" }
    }
    /** A button of the page; `typed`: the boxes the person changed. The OpenAI key goes as voice.key, the TypeSafe key as secret.set. False when the hub did not take it: the text and the refusal stay. */
    suspend fun pageAct(action: String, value: String, typed: Map<String, String>): Boolean {
        val refused = try {
            val text = VoiceText.sends(action, value, typed)
            if (text != null) when (if (action == "secret-save") VoiceText.box(action, value) else null) {
                "kval" -> DataClient.call("voice.key", JSONObject().put("key", text))
                "tskey" -> { val (name, purpose) = McpPage.unpack(value); DataClient.call("secret.set", JSONObject().put("name", name).put("value", text.trim()).put("purpose", purpose).put("thread", "")) }
                else -> DataClient.call("voice.page.act", JSONObject().put("action", action).put("value", text))
            }
            null
        } catch (e: CancellationException) { throw e } catch (e: Exception) { e.message ?: "" }
        loadPage()
        // the refusal of the press, not wiped by the page that came after it
        if (!refused.isNullOrEmpty()) pageError = refused
        return refused == null
    }
}
