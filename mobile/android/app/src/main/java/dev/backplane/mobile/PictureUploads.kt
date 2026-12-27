package dev.backplane.mobile

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** One picture of a draft on its way to the hub, or there. */
class PictureUpload(val hub: String, val thread: String, val key: String, val name: String, val mime: String, val bytes: ByteArray) {
    enum class State { UP, THERE, REFUSED, GONE }
    var state = State.UP; internal set
    /** a message has it: it stays, also when the draft no longer shows it */
    var taken = false; internal set
    internal var done = CompletableDeferred<Unit>()
    internal var job: Job? = null
    /** when it is up, refused or taken out */
    suspend fun settled() { while (state == State.UP) done.await() }
}

/**
 * Pictures of a draft go to the hub while the message is still being written (hub feature `attachPictures`, docs/PHONE-DATA.md), one after the other and
 * in pieces; web/src/picture-uploads.ts and iOS's PictureUploads.swift are the same loop. The hub answers each piece with how much it holds, so after
 * a cut line, or the app put away, the upload goes on from there by itself. Everything here runs on one thread (`scope`).
 */
class PictureUploads(private val scope: CoroutineScope, private val line: Line, private val hub: () -> String, private val newKey: () -> String = ::key) {
    /** `have`: how much the hub holds, null when it does not say (an older hub) */
    class Answer(val status: Int, val have: Int?)
    interface Line {
        /** one piece; an empty one only asks. Throws when the line broke. */
        suspend fun post(u: PictureUpload, at: Int, piece: ByteArray, drop: Boolean): Answer
        /** after a failure: `ms`, or less when the line is back */
        suspend fun pause(ms: Long)
        fun now(): Long
    }
    /** what is up or on its way, with its bytes, until its message is posted or it leaves the draft */
    private val all = mutableListOf<PictureUpload>()
    private var busy = false
    private var piece = FIRST; private var pause = 1_000L

    /** The hub is there (again), or there is something new to do. Only pictures of the hub in use go; those of another rest until it is in use again. */
    fun wake() {
        if (busy || next() == null) return
        busy = true
        scope.launch { try { while (true) { val u = next() ?: break; val j = launch { upload(u) }; u.job = j; j.join() } } finally { busy = false } }
    }
    /** a message that is sent goes before a draft */
    private fun next(): PictureUpload? = all.filter { it.state == PictureUpload.State.UP && it.hub == hub() }.let { us -> us.firstOrNull { it.taken } ?: us.firstOrNull() }
    /** The hub is forgotten: its uploads end, and a message that waits for them too. */
    fun forget(hub: String?) { all.filter { hub == null || it.hub == hub }.forEach { all.remove(it); settle(it, PictureUpload.State.GONE); it.job?.cancel() } }

    /** The pictures a thread's draft shows now: new ones go up, those taken out of it end. */
    fun draft(thread: String, pictures: List<ByteArray>) {
        val shown = find(thread, pictures)
        all.filter { it.hub == hub() && it.thread == thread && !it.taken && it !in shown }.forEach(::drop); wake()
    }
    /** The pictures of a message being sent, in its order; [release] when it is posted or given up. */
    fun take(thread: String, pictures: List<ByteArray>): List<PictureUpload> = find(thread, pictures).onEach { it.taken = true }.also { wake() }
    /** A message kept on disk ([SentPhotos]), after the app was closed: taken to be up under their old keys. If one is not, the hub says so, and [again] goes on from what is there. */
    fun restore(m: SentPhotos.Message): List<PictureUpload> = m.pictures.map { p ->
        PictureUpload(m.hub, m.thread, p.key.orEmpty(), p.name, p.mime, p.bytes).also { it.taken = true; settle(it, PictureUpload.State.THERE); all.add(it) }
    }
    /** The message is taken back: its uploads end, and it with them. */
    fun stop(us: List<PictureUpload>) = us.forEach(::drop)
    fun release(us: List<PictureUpload>) { all.removeAll(us) }
    /** Back in the draft: shown again, and dropped when it is taken out. */
    fun giveBack(us: List<PictureUpload>) = us.forEach { it.taken = false }
    /** The hub no longer has it (a draft of days ago): from the start, under the same key. */
    fun again(u: PictureUpload) { if (u.state == PictureUpload.State.THERE) { u.done = CompletableDeferred(); u.state = PictureUpload.State.UP; wake() } }

    private fun find(thread: String, pictures: List<ByteArray>): List<PictureUpload> {
        val left = all.filterTo(mutableListOf()) { it.hub == hub() && it.thread == thread && !it.taken }
        return pictures.mapIndexed { i, b ->
            left.firstOrNull { it.bytes === b }?.also { left.remove(it) } ?: kind(b).let { (ext, mime) -> PictureUpload(hub(), thread, newKey(), name(i, ext), mime, b) }.also { all.add(it) }
        }
    }
    private fun settle(u: PictureUpload, s: PictureUpload.State) { u.state = s; u.done.complete(Unit) }
    private fun drop(u: PictureUpload) {
        all.remove(u); settle(u, PictureUpload.State.GONE); u.job?.cancel()
        scope.launch { try { line.post(u, 0, ByteArray(0), true) } catch (e: CancellationException) { throw e } catch (_: Exception) { /* the hub's own sweep takes it */ } }
    }
    /** Until it is up, or another one is to go first; what is there stays at the hub, the next round asks for it. */
    private suspend fun upload(u: PictureUpload) {
        val size = u.bytes.size; var have = 0; var asked = false
        while (next() === u) {
            try {
                // the first thing, and after each failure: how much is there
                val body = if (asked) u.bytes.copyOfRange(have, minOf(size, have + piece)) else ByteArray(0)
                val start = line.now(); val r = line.post(u, have, body, false)
                if (u.state != PictureUpload.State.UP) return
                // not now and not later (a hub or a thread without uploads, a proxy's limit), or an older hub in its place, which takes the piece for a whole file
                if (r.status in 400..499 && r.status != 408 && r.status != 429 || r.status == 200 && r.have == null) { settle(u, PictureUpload.State.REFUSED); return }
                if (r.status != 200 || r.have == null || asked && r.have <= have) throw java.io.IOException("not taken")
                have = r.have; pause = 1_000L
                if (have >= size) { settle(u, PictureUpload.State.THERE); return }
                if (asked) piece = (body.size.toLong() * PIECE_MS / maxOf(1L, line.now() - start)).coerceIn(LEAST.toLong(), MOST.toLong()).toInt()
                asked = true
            } catch (e: CancellationException) { throw e } catch (_: Exception) {
                if (u.hub != hub()) return
                piece = maxOf(LEAST, piece / 2)
                line.pause(pause); pause = minOf(LONGEST_PAUSE, pause * 2)
                if (all.remove(u)) all.add(u) // one that fails and fails does not stand in the way of the others
                return
            }
        }
    }
    companion object {
        const val FIRST = 256 shl 10; const val LEAST = 64 shl 10; const val MOST = 2 shl 20
        /** how long a piece should take: short enough to lose little to a cut, long enough that asking costs nothing */
        const val PIECE_MS = 4_000L
        const val LONGEST_PAUSE = 15_000L
        fun key(): String = java.security.SecureRandom().let { r -> ByteArray(8).also(r::nextBytes) }.joinToString("") { "%02x".format(it) }
        fun kind(b: ByteArray): Pair<String, String> {
            val ext = when {
                b.size >= 8 && b[0] == 0x89.toByte() && String(b, 1, 3, Charsets.US_ASCII) == "PNG" -> "png"
                b.size >= 12 && String(b, 8, 4, Charsets.US_ASCII) == "WEBP" -> "webp"
                else -> GifFormat.extOf(b)
            }
            return ext to if (ext == "jpg") "image/jpeg" else "image/$ext"
        }
        fun name(i: Int, ext: String) = if (ext == "gif") "image-${i + 1}.gif" else "photo-${i + 1}.$ext"
    }
}

/** How often a message whose pictures are at the hub is sent again while the hub is there and gives no answer that can be read; waiting for a line that is gone is not one of these. */
class SendAgain {
    private var tries = 1; private var pause = 1_000L
    /** ms to wait before the next try, or null: enough, it is "Not sent" */
    fun next(): Long? = if (tries++ >= TRIES) null else pause.also { pause = minOf(15_000L, pause * 2) }
    companion object { const val TRIES = 10 }
}

/** Messages with pictures, one behind the other in each thread: they keep their order. Texts behind them wait in the outbox, on disk ([busy], Outbox.next). */
class SendLanes(private val scope: CoroutineScope, private val ended: () -> Unit) {
    private val jobs = HashMap<String, Job>()
    val busy: Set<String> get() = jobs.keys
    /** [take] runs at once, before anything waits: the draft lets its pictures go in the same moment. */
    fun <T> add(thread: String, take: () -> T, send: suspend (T) -> Unit) {
        val taken = take(); val before = jobs[thread]
        val job = scope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) { before?.join(); send(taken) }
        jobs[thread] = job
        job.invokeOnCompletion { scope.launch { if (jobs[thread] === job) { jobs.remove(thread); ended() } } }
        job.start()
    }
}
