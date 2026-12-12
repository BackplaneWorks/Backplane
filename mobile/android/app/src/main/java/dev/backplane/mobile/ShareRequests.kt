package dev.backplane.mobile

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException
import java.io.InputStream

/** One pending Share for both controls in this window. Navigation, taps and handoff run on main. */
internal class ShareRequests(
    private val scope: CoroutineScope,
    private val cacheDir: () -> File,
    private val foreground: () -> Boolean,
    private val failed: () -> Unit,
    private val handoff: (File) -> Boolean,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private class Pending(val job: Job, val current: () -> Boolean)
    private var pending: Pending? = null
    private var previous: File? = null
    private val origins = mutableSetOf<() -> Boolean>()

    fun enter(current: () -> Boolean): () -> Unit {
        origins.add(current)
        return { origins.remove(current); cancel() }
    }

    fun cancel() { pending?.job?.cancel() }
    fun cancelIfStale() { pending?.let { if (!it.current()) it.job.cancel() } }

    // A switch and immediate return can restore the same ShareOrigin before the next frame.
    fun <T> onOriginChange(from: T, to: T) { if (from != to) cancel() }

    fun send(name: String, current: () -> Boolean = { true }, open: () -> InputStream) {
        cancel()
        fun ready() = foreground() && origins.all { it() } && current()
        if (!scope.isActive || !ready()) return
        val last = previous
        // Open before suspending: a new download can replace the selected path.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            val request = Pending(coroutineContext.job, current)
            pending = request
            var staged: File? = null
            try {
                open().use { input ->
                    withContext(io) {
                        // Cancellation on the way back to main can discard a withContext return value.
                        staged = shareSnapshot(cacheDir(), name, input, last) { ensureActive() }
                    }
                }
                if (!isActive || !ready()) return@launch
                val file = checkNotNull(staged)
                if (handoff(file)) {
                    previous = file
                    staged = null // Android may already have launched the sole recipient.
                } else failed()
            } catch (_: IOException) {
                if (isActive && ready()) failed()
            } finally {
                if (pending === request) pending = null
                staged?.let { file ->
                    withContext(NonCancellable + io) { file.parentFile?.deleteRecursively() }
                }
            }
        }
    }
}
