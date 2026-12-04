package dev.backplane.mobile

import android.content.Context
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.net.Uri
import android.os.SystemClock

/** Pure tracker for newly arrived "needs" items and alert frames with 3-second cooldown coalescing. */
class NeedsSoundTracker(private val cooldownMs: Long = 3000L) {
    private var hydrated = false
    private var seen = emptySet<String>()
    private var lastPlayedMs = Long.MIN_VALUE / 2

    fun reset() {
        hydrated = false
        seen = emptySet()
    }

    fun observe(ids: Collection<String>, enabled: Boolean, nowMs: Long = SystemClock.elapsedRealtime()): Boolean {
        val next = ids.filter { it.isNotEmpty() }.toSet()
        if (!hydrated) {
            hydrated = true
            seen = next
            return false
        }
        val added = next.any { it !in seen }
        seen = next
        if (!added) return false
        return takeSlot(enabled, nowMs)
    }

    fun takeSlot(enabled: Boolean, nowMs: Long = SystemClock.elapsedRealtime()): Boolean {
        if (!enabled) return false
        if (nowMs - lastPlayedMs < cooldownMs) return false
        lastPlayedMs = nowMs
        return true
    }
}

/** Custom ElevenLabs notification chime (`res/raw/backplane_notify.ogg`) for Android channels and in-app alerts. */
object NotifySound {
    const val CHANNEL_ID = "data-alerts-v2"
    const val SILENT_CHANNEL_ID = "data-alerts-silent"
    private const val COOLDOWN_MS = 3000L
    private var lastPlayedMs = Long.MIN_VALUE / 2

    fun soundUri(context: Context): Uri =
        Uri.parse("android.resource://${context.packageName}/${R.raw.backplane_notify}")

    fun audioAttributes(): AudioAttributes =
        AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_NOTIFICATION_EVENT)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()

    fun play(context: Context, force: Boolean = false) {
        val now = SystemClock.elapsedRealtime()
        if (!force && now - lastPlayedMs < COOLDOWN_MS) return
        lastPlayedMs = now
        runCatching {
            val mp = MediaPlayer()
            mp.setAudioAttributes(audioAttributes())
            mp.setDataSource(context, soundUri(context))
            mp.setOnCompletionListener { it.release() }
            mp.setOnErrorListener { player, _, _ -> player.release(); true }
            mp.prepare()
            mp.start()
        }
    }
}
