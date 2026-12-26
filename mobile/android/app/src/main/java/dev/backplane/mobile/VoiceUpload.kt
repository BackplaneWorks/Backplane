package dev.backplane.mobile

/** A recording's way to the hub (docs/voice.md; the window's voice_up.rs is the same loop). Each request carries all the sound that waits, so on a line
 *  where a request takes longer than the sound in it the next one is larger instead of later. `at` says where its sound begins, in bytes since the
 *  start: a hub that knows it skips what it has and answers how much that is ("ok 6400"), so a request that broke is sent again and nothing is heard
 *  twice. An older hub answers "ok": there a request that broke half way is not sent again (it may have been heard) and counts as lost.
 *  `post` sends one request and calls `opened` once its connection is there. `tell` runs once, after the recording's end: as the last request starts, or
 *  when it never comes to that. `off`: nothing got through for `deaf`, so nobody hears the microphone. `done`: how much sound never arrived, as far as
 *  this side can know, and whether the hub said the session is over. */
class VoiceUpload(
    private val post: (query: String, body: ByteArray, opened: () -> Unit) -> Answer,
    private val tell: () -> Unit, private val off: () -> Unit, private val done: (lost: Int, over: Boolean) -> Unit,
    private val patience: Long = 30_000, private val deaf: Long = 5_000, private val again: Long = 250,
) {
    companion object {
        /** A request goes once this much waits: 200 ms of 16 kHz mono s16le. */
        const val PIECE = 6400
        /** The most in one request, 10 s of sound (every hub takes 4 MB). */
        const val BATCH = 320_000
        /** The most in the last request, 1 s: the hub is told to stop as it starts, and gives what comes after that only a few seconds. */
        const val LAST = 32_000
        /** Unsent sound shorter than this, when the hub itself ended the session, is what was on its way at that moment. */
        const val ON_ITS_WAY = LAST
        /** How long the end waits for the hub's address. */
        const val ADDRESS = 8_000L
    }
    sealed interface Answer {
        /** `has`: how much sound the hub says it has; null from an older hub */
        data class Got(val status: Int, val has: Long?) : Answer
        /** `sent`: the hub may have heard some or all of it */
        data class Broke(val sent: Boolean) : Answer
    }

    private val lock = Object()
    private var buf = ByteArray(PIECE * 4); private var from = 0; private var to = 0
    private var addressed = false; private var ended = false; private var closed = false; private var told = false

    fun add(b: ByteArray) = synchronized(lock) {
        if (ended || closed) return@synchronized
        if (to + b.size > buf.size) { val n = to - from; val next = if (n + b.size > buf.size / 2) ByteArray((n + b.size) * 2) else buf; System.arraycopy(buf, from, next, 0, n); buf = next; from = 0; to = n }
        System.arraycopy(b, 0, buf, to, b.size); to += b.size; lock.notifyAll()
    }
    /** The recorder ended: what waits still goes. */
    fun end() = synchronized(lock) { ended = true; lock.notifyAll() }
    /** The hub said where the sound goes (`post` knows it). */
    fun address() = synchronized(lock) { addressed = true; lock.notifyAll() }
    /** The hub ended the session: nothing more goes. */
    fun close() = synchronized(lock) { closed = true; lock.notifyAll() }
    /** Nobody waits for it any more (its connection is gone, or another recording took its place after its session ended): nothing more goes and it
     *  says nothing, whenever the request in flight comes back. */
    fun drop() { dropped = true; close() }
    @Volatile var dropped = false
        private set

    fun start() = Thread({ val (lost, over) = send(); if (!dropped) done(lost, over); tellOnce() }, "voice-up").start()

    private fun tellOnce() { if (!told && !dropped) { told = true; tell() } }
    private fun waits() = to - from
    private fun left(over: Boolean) = synchronized(lock) { if (over && !ended && waits() < ON_ITS_WAY) 0 else waits() }
    private fun took(n: Int) = synchronized(lock) { from += n }

    private fun send(): Pair<Int, Boolean> {
        synchronized(lock) {
            var until = 0L
            while (!addressed) {
                if (closed) return 0 to false // the hub started no session, and says why itself
                if (ended) { val now = now(); if (until == 0L) until = now + ADDRESS else if (now >= until) return 0 to false }
                lock.wait(100)
            }
        }
        // `base`: how much the hub has (or was given up). `unsure`: this much was sent and no answer came, by a hub that has not shown yet whether it
        // counts: it is asked before anything goes again. `broke`: since when requests fail
        var base = 0L; var lost = 0; var counts = false; var unsure = -1; var broke = 0L
        while (true) {
            var last = false; var body = ByteArray(0)
            synchronized(lock) {
                while (true) {
                    if (closed) return lost + left(true) to false
                    val n = waits()
                    if (ended) { last = n <= LAST + 1; body = buf.copyOfRange(from, from + if (last) n else minOf(BATCH, n - LAST) and 1.inv()); break }
                    if (n >= PIECE) { body = buf.copyOfRange(from, from + (minOf(BATCH, n) and 1.inv())); break }
                    lock.wait(200)
                }
            }
            val asked = unsure >= 0
            val r = if (asked) post("&at=$base", ByteArray(0)) {} else { val l = last; post("&at=$base" + if (l) "&end=1" else "", body) { if (l) tellOnce() } }
            var failed = false
            when (r) {
                is Answer.Got -> when {
                    r.status == 200 && r.has != null -> {
                        counts = true; unsure = -1
                        val n = (r.has - base).coerceIn(0, body.size.toLong()).toInt(); took(n); base += n
                        if (last && !asked && n == body.size) return lost to false
                        // an answer that takes nothing: as a request that failed, never at once again
                        if (n > 0 || asked) broke = 0 else failed = true
                    }
                    r.status == 200 -> {
                        broke = 0; val n = if (asked) unsure else body.size
                        if (asked) lost += n
                        unsure = -1; took(n); base += n
                        if (last && !asked) return lost to false
                    }
                    else -> {
                        val n = synchronized(lock) { ((r.has ?: 0) - base).coerceIn(0, waits().toLong()).toInt() }; took(n)
                        val over = r.status == 404 || r.status == 409
                        return lost + left(over) to (r.status == 404)
                    }
                }
                is Answer.Broke -> { if (r.sent && !counts && !asked) unsure = body.size; failed = true }
            }
            if (failed) {
                val now = now(); if (broke == 0L) broke = now
                if (now - broke > deaf && !dropped) off()
                if (now - broke > patience) return lost + left(false) to false
                synchronized(lock) { if (!closed) lock.wait(again) }
            }
        }
    }
    private fun now() = System.nanoTime() / 1_000_000 + 1
}

/** A lost connection turns the microphone off, and the same button then starts. A press just after that was meant to stop: it is taken once, so nothing is
 *  recorded that nobody asked for and the note about the lost words stays. */
class LateStop {
    private var thread: String? = null; private var at = 0L
    fun off(tid: String, now: Long) { thread = tid; at = now }
    fun takes(tid: String, now: Long): Boolean { if (tid != thread || now - at >= WITHIN) return false; thread = null; return true }
    /** Milliseconds: longer than it takes to press what was seen, shorter than to read the note and start again. */
    companion object { const val WITHIN = 1_000L }
}

/** The voice session the hub has for this phone, as the views it pushes say. Always-on starts again only when there is none and no last words are on
 *  their way: the stop those bring with them would end the new session, and the hub refuses a second one beside the first. The end of a session whose
 *  connection is gone is pushed to nobody: after a reconnect the phone asks (`ask`) until that thread's view is off. */
class HubSession {
    private var thread: String? = null; private var lost = false
    fun view(tid: String, on: Boolean) { if (on) { thread = tid; lost = false } else if (thread == tid) thread = null }
    /** The connection is gone; the hub ends the session a moment later. */
    fun gone() { lost = true }
    /** The thread whose view to ask for: its session began on a connection that is gone. */
    val ask: String? get() = if (lost) thread else null
    /** The answer. */
    fun asked(tid: String, on: Boolean) { if (!on && ask == tid) thread = null }
    fun free(sending: Boolean) = !sending && thread == null

    companion object {
        /** Back on a new connection: a hub that has not noticed the end of the old one keeps its session, which hears nobody and refuses every other.
         *  `post`: an empty request to that session's own address, true when it is still there. So only the phone's own is ever stopped, and
         *  with the end mark the hub does not wait for more sound. The position is past any recording: a session that is over answers a lower one "ok". */
        suspend fun endOld(post: suspend (String) -> Boolean, stop: suspend () -> Unit) { if (post("&at=4000000000")) { stop(); post("&at=4000000000&end=1") } }
    }
}
