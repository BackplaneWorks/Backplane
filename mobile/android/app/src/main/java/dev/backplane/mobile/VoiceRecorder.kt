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
class VoiceRecorder(private val off: (String) -> Unit, private val done: (thread: String, lost: Int, over: Boolean) -> Unit) {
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
    private var tail: ByteArray? = null
    private inner class Upload(val thread: String, @Volatile var tell: (() -> Unit)?) {
        @Volatile var url: String? = null; @Volatile var token: String? = null
        val loop = VoiceUpload({ q, b, opened -> post(url + q, token, b, opened) }, { tell?.invoke() }, { if (halt(this)) off(thread) }, { lost, over ->
            // over: the hub ended this session itself, and a stop now could end the one after it
            synchronized(lock) { if (over) tell = null; if (up === this) { up = null; stopLocked() } }
            done(thread, lost, over)
        }).also { it.start() }
    }
    /** The microphone is off and what it heard is still on its way. */
    fun sending(tid: String): Boolean = synchronized(lock) { !active && up?.thread == tid }

    // the press: start recording for a thread's session (false: no microphone); the caller has the RECORD_AUDIO permission
    @SuppressLint("MissingPermission")
    fun start(thread: String, link: String, tell: () -> Unit): Boolean { synchronized(lock) {
        if (active) return true
        tail = null
        if (BuildConfig.DEBUG && java.io.File("/data/local/tmp/voice-fake").exists()) {
            // an emulator with a silent microphone (the hub drops pure silence): a 440 Hz tone, so the rest of the path can be driven. Debug builds only
            this.thread = thread; this.link = link; active = true; started = System.currentTimeMillis(); up = Upload(thread, tell)
            reader = Thread({ fakeTone() }, "voice-fake").also { it.start() }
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
        up = Upload(thread, tell)
        reader = Thread({ read(r) }, "voice-mic").also { it.start() }
        return true
    } }

    private fun fakeTone() {
        var n = 0L
        while (active) {
            val b = ByteArray(PIECE_BYTES)
            for (i in 0 until PIECE_BYTES / 2) {
                val v = (Math.sin(2 * Math.PI * 440.0 * (n++) / RATE) * 8000).toInt()
                b[2 * i] = v.toByte(); b[2 * i + 1] = (v shr 8).toByte()
            }
            synchronized(lock) {
                if (up?.url == null && System.currentTimeMillis() - started > 8000) { goneLocked(); return }
                if (active) up?.loop?.add(b)
            }
            try { Thread.sleep(200) } catch (e: InterruptedException) { return }
        }
    }

    private fun read(r: AudioRecord) {
        val chunk = ByteArray(PIECE_BYTES)
        val piece = ByteArrayOutputStream()
        while (active && record === r) {
            val n = r.read(chunk, 0, chunk.size)
            if (n <= 0) { if (n < 0) break else continue }
            piece.write(chunk, 0, n)
            if (piece.size() >= PIECE_BYTES) {
                val b = piece.toByteArray(); piece.reset()
                synchronized(lock) {
                    // a start the hub never answered (an older hub, a refused request)
                    if (up?.url == null && System.currentTimeMillis() - started > 8000) { goneLocked(); return }
                    if (active) up?.loop?.add(b)
                }
            }
        }
        // what was read before the stop goes with the end mark (stop())
        synchronized(lock) { if (piece.size() > 0) tail = piece.toByteArray() }
    }

    /** voice.start's reply: where the audio goes. False: there is no recording for it (none, or one that has gone to another session). */
    fun address(path: String): Boolean {
        synchronized(lock) {
            val u = up ?: return false
            val p = Uri.parse(path); val to = Pairing.http(link, p.path ?: return false, p.encodedQuery ?: "", token = false)
            if (u.url != null) return u.url == to
            u.token = Uri.parse(Pairing.socket(link) ?: return false).getQueryParameter("token")
            u.url = to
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
        val t: Thread?
        synchronized(lock) {
            if (!active || up !== u) return false
            t = reader
            active = false
        }
        try { t?.join(500) } catch (e: InterruptedException) {}
        synchronized(lock) {
            tail?.let { u.loop.add(it) }
            tail = null
            release()
            u.loop.end()
        }
        return true
    }

    // the hub ended the session (idle, an error): nothing more to send
    fun gone() = synchronized(lock) { goneLocked() }
    private fun goneLocked() { stopLocked(); up?.let { it.tell = null; it.loop.close() } }

    private fun stopLocked() {
        active = false
        release()
    }

    private fun release() {
        val r = record ?: return
        record = null
        try { r.stop() } catch (e: Exception) {}
        r.release()
    }

    private fun post(to: String, bearer: String?, body: ByteArray, opened: () -> Unit): VoiceUpload.Answer {
        var sent = false
        try {
            val c = URL(to).openConnection() as HttpURLConnection
            try {
                c.requestMethod = "POST"
                c.doOutput = true
                c.connectTimeout = 10_000
                c.readTimeout = 30_000
                c.setFixedLengthStreamingMode(body.size)
                c.setRequestProperty("Content-Type", "application/octet-stream")
                bearer?.let { c.setRequestProperty("Authorization", "Bearer $it") }
                c.connect(); sent = true; opened()
                c.outputStream.use { it.write(body) }
                val code = c.responseCode
                val said = (if (code < 400) c.inputStream else c.errorStream)?.use { it.readBytes().decodeToString() } ?: ""
                return VoiceUpload.Answer.Got(code, said.trim().substringAfterLast(' ').toLongOrNull())
            } finally { c.disconnect() }
        } catch (e: Exception) { return VoiceUpload.Answer.Broke(sent) }
    }
}
