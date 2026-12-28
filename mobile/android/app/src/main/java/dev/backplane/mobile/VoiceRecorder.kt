package dev.backplane.mobile

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.net.Uri
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL

// The phone's microphone for dictation (docs/PHONE-DATA.md, Dictation): 16 kHz mono s16le, POSTed in order to the path voice.start answered (with the
// pairing's bearer token) by VoiceUpload, the last with &end=1. Recording starts on the press and what is heard before the path comes waits for it.
// The microphone is off at once when the person, the hub or a line with no way through ends it; what was heard until then still goes. Nothing here
// decides anything about dictation.
/** `off`: the recording was ended for want of a way to the hub. `done`: an upload is over, with so much sound that never arrived. */
class VoiceRecorder(private val off: (String) -> Unit, private val done: (thread: String, lost: Int, over: Boolean, up: VoiceUpload) -> Unit) {
    companion object {
        const val RATE = 16000
        const val PIECE_BYTES = RATE * 2 / 5 // 200 ms of s16le mono
    }

    private val lock = Object()
    @Volatile var active = false
        private set
    // the thread the session belongs to
    @Volatile var thread = ""
        private set
    private var link = ""
    // this recording's way to the hub, and what tells the hub of its stop
    private var up: Upload? = null
    private var record: AudioRecord? = null
    private var reader: Thread? = null
    private var started = 0L
    /** `always`: always-on's, not a dictation the person started. `on`: its microphone is on. */
    private inner class Upload(val thread: String, val always: Boolean, @Volatile var tell: (() -> Unit)?) {
        @Volatile var url: String? = null; var path: String? = null; @Volatile var token: String? = null; @Volatile var on = true
        @Volatile var request: HttpURLConnection? = null
        /** The hub ended its session, or never began one: when another recording takes its place it has nothing more to say. */
        var gone = false
        /** Nothing waits for it any more: the request in flight is broken off (its answer may take half a minute on a line that swallows it). */
        fun drop() { tell = null; loop.drop(); request?.let { c -> Thread({ try { c.disconnect() } catch (e: Exception) {} }, "voice-drop").start() } }
        val loop: VoiceUpload = VoiceUpload({ q, b, opened -> post(this, q, b, opened) }, { tell?.invoke() }, { if (halt(this)) off(thread) }, { lost, over ->
            // over: the hub ended this session itself, and a stop now could end the one after it
            synchronized(lock) { if (over) tell = null; if (up === this) { stopLocked(); up = null } }
            report(this, lost, over)
        }).also { it.start() }
    }
    private fun report(u: Upload, lost: Int, over: Boolean) = done(u.thread, lost, over, u.loop)
    /** The microphone is off and what it heard is still on its way. */
    fun sending(tid: String): Boolean = synchronized(lock) { !active && up?.thread == tid }
    /** The same, whatever the thread. */
    val busy: Boolean get() = synchronized(lock) { !active && up != null }
    /** What it records, or still sends, is always-on's. */
    val always: Boolean get() = synchronized(lock) { up?.always == true }

    // the press: start recording for a thread's session (false: no microphone); the caller has the RECORD_AUDIO permission
    @SuppressLint("MissingPermission")
    fun start(thread: String, link: String, always: Boolean, tell: () -> Unit): Boolean { synchronized(lock) {
        if (active) return true
        if (BuildConfig.DEBUG && java.io.File("/data/local/tmp/voice-fake").exists()) {
            // an emulator with a silent microphone (the hub drops pure silence): a 440 Hz tone, so the rest of the path can be driven. Debug builds only
            this.thread = thread; this.link = link; active = true; started = System.currentTimeMillis(); val u = began(Upload(thread, always, tell))
            reader = Thread({ fakeTone(u) }, "voice-fake").also { it.start() }
            return true
        }
        val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (min <= 0) return false
        val r = try {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, PIECE_BYTES * 2))
        } catch (e: Exception) { return false }
        if (r.state != AudioRecord.STATE_INITIALIZED) { r.release(); return false }
        try { r.startRecording() } catch (e: Exception) { r.release(); return false }
        this.thread = thread
        this.link = link
        record = r
        active = true
        started = System.currentTimeMillis()
        val u = began(Upload(thread, always, tell))
        reader = Thread({ read(r, u) }, "voice-mic").also { it.start() }
        return true
    } }
    private fun began(u: Upload): Upload { up?.let { if (it.gone) it.drop() }; up = u; return u }

    private fun fakeTone(u: Upload) {
        var n = 0L
        while (u.on) {
            val b = ByteArray(PIECE_BYTES)
            for (i in 0 until PIECE_BYTES / 2) {
                val v = (Math.sin(2 * Math.PI * 440.0 * (n++) / RATE) * 8000).toInt()
                b[2 * i] = v.toByte(); b[2 * i + 1] = (v shr 8).toByte()
            }
            synchronized(lock) {
                if (u.on && u.url == null && System.currentTimeMillis() - started > 8000) { goneLocked(); return }
                if (u.on) u.loop.add(b)
            }
            try { Thread.sleep(200) } catch (e: InterruptedException) { return }
        }
    }

    private fun read(r: AudioRecord, u: Upload) {
        val chunk = ByteArray(PIECE_BYTES)
        val piece = ByteArrayOutputStream()
        while (u.on) {
            val n = r.read(chunk, 0, chunk.size)
            if (n <= 0) { if (n < 0) break else continue }
            piece.write(chunk, 0, n)
            if (piece.size() >= PIECE_BYTES) {
                val b = piece.toByteArray(); piece.reset()
                synchronized(lock) {
                    // a start the hub never answered (an older hub, a refused request)
                    if (u.on && u.url == null && System.currentTimeMillis() - started > 8000) { goneLocked(); return }
                    u.loop.add(b)
                }
            }
        }
        // what was read before the stop goes too: halt() waits for it
        if (piece.size() > 0) u.loop.add(piece.toByteArray())
    }

    /** voice.start's reply: where the audio goes. False: there is no recording for it (none, or one that has gone to another session). */
    fun address(path: String): Boolean {
        synchronized(lock) {
            val u = up ?: return false
            val p = Uri.parse(path); val to = Pairing.http(link, p.path ?: return false, p.encodedQuery ?: "", token = false)
            if (u.url != null) return u.url == to
            u.token = Uri.parse(Pairing.socket(link) ?: return false).getQueryParameter("token")
            u.url = to; u.path = path
            u.loop.address()
            return true
        }
    }

    /** The microphone goes off; what it heard still goes, and the hub hears of the stop (start's `tell`) with the last of it: told at once, it closes the
     *  sound a few seconds later and a slow line loses the rest. `knows`: the hub stopped it. False: nothing was recorded. Blocks for a moment. */
    fun stop(knows: Boolean = false): Boolean {
        val u = synchronized(lock) { up?.takeIf { active }?.also { if (knows) it.tell = null } } ?: return false
        return halt(u)
    }
    private fun halt(u: Upload): Boolean {
        val t: Thread?; val r: AudioRecord?
        synchronized(lock) {
            if (!active || up !== u) return false
            // its own from here on: another recording may begin while this waits
            t = reader; r = record; reader = null; record = null
            active = false; u.on = false
        }
        try { t?.join(500) } catch (e: InterruptedException) {}
        release(r)
        u.loop.end()
        return true
    }

    // the hub ended the session (idle, an error): nothing more to send
    fun gone() = synchronized(lock) { goneLocked() }
    private fun goneLocked() { stopLocked(); up?.let { it.gone = true; it.tell = null; it.loop.close() } }
    /** The connection to the hub is gone, and the session with it: no more waiting for a request on its way, and no word from it later. */
    fun drop() = synchronized(lock) { stopLocked(); up?.let { old = if (it.gone) null else it.path; it.drop() }; up = null }
    /** Where the session went that the lost connection left behind, once. */
    private var old: String? = null
    fun takeOld(): String? = synchronized(lock) { old.also { old = null } }
    /** An empty request to a session's address on the hub as it is reached now: is it still there? Blocks. */
    fun there(path: String, query: String): Boolean {
        val link = DataClient.link ?: return false; val p = Uri.parse(path)
        val to = Pairing.http(link, p.path ?: return false, p.encodedQuery ?: "", token = false); val token = Uri.parse(Pairing.socket(link) ?: return false).getQueryParameter("token")
        // a kept connection may have died with the line: not long on one, and once more on a new one
        repeat(2) { (request(to + query, token, ByteArray(0), { true }, 4_000) {} as? VoiceUpload.Answer.Got)?.let { return it.status == 200 } }
        return false
    }

    private fun stopLocked() {
        active = false; up?.on = false
        release(record); record = null
    }

    private fun release(r: AudioRecord?) {
        if (r == null) return
        try { r.stop() } catch (e: Exception) {}
        r.release()
    }

    private fun post(u: Upload, query: String, body: ByteArray, opened: () -> Unit) = request(u.url + query, u.token, body, { u.request = it; !u.loop.dropped }, opened = opened)
    /** `goes`: told of the request before it goes (false: it does not) and, with null, when it is over. */
    private fun request(to: String, token: String?, body: ByteArray, goes: (HttpURLConnection?) -> Boolean, patience: Int = 30_000, opened: () -> Unit): VoiceUpload.Answer {
        var sent = false
        try {
            val c = URL(to).openConnection() as HttpURLConnection
            if (!goes(c)) return VoiceUpload.Answer.Broke(false)
            try {
                c.requestMethod = "POST"
                c.doOutput = true
                c.connectTimeout = minOf(patience, 10_000)
                c.readTimeout = patience
                c.setFixedLengthStreamingMode(body.size)
                c.setRequestProperty("Content-Type", "application/octet-stream")
                token?.let { c.setRequestProperty("Authorization", "Bearer $it") }
                c.connect(); sent = true; opened()
                c.outputStream.use { it.write(body) }
                val code = c.responseCode
                val said = (if (code < 400) c.inputStream else c.errorStream)?.use { it.readBytes().decodeToString() } ?: ""
                return VoiceUpload.Answer.Got(code, said.trim().substringAfterLast(' ').toLongOrNull())
            } finally { goes(null); c.disconnect() }
        } catch (e: Exception) { return VoiceUpload.Answer.Broke(sent) }
    }
}
