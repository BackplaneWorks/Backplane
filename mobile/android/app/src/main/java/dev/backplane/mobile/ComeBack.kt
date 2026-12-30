package dev.backplane.mobile

/** How long the hub may take: to answer when the app comes back to the front, before the socket is replaced, and to answer a call. */
object ComeBack {
    const val WAIT_MS = 2_500L
    /** While a dictation records or still sends its last words: the hub ends it with the socket, and a line that only stood still goes on and loses
     *  nothing. As long as the upload itself goes on with no way through (VoiceUpload's `deaf`). */
    const val DICTATING_MS = 5_000L
    /** False: no answer in time. `wait` returns early when the answer is there. `dictating` is asked again and again: once the dictation is over the
     *  short wait counts. */
    suspend fun answers(wait: suspend (Long) -> Unit, answered: () -> Boolean, dictating: () -> Boolean): Boolean {
        var waited = 0L
        while (!answered()) {
            if (waited >= if (dictating()) DICTATING_MS else WAIT_MS) return false
            val step = if (waited < WAIT_MS) WAIT_MS else 200L
            wait(step); waited += step
        }
        return true
    }
    /** How long a call waits for its answer. Review's Checks page runs KiCad's checks, over a minute on a large board. A line that is lost ends every
     *  call at once, whatever is left of this. */
    fun callWaitMs(m: String, page: String): Long = if (m == "review.page" && page == "checks") 180_000L else 25_000L
}
