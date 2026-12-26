package dev.backplane.mobile

/** The working square's breath, the desktop's to the pose (native/gpui/src/part.rs `pulse`): eased, there and back in 1.2 s, in five steps a second. */
object WorkingSquare {
    const val SIDE = 12
    const val STEP_MS = 200L
    const val BREATH_MS = 1200L

    /** 0 (smallest, palest) to 1 (whole) at `ms` on a running clock; the same from one step to the next. */
    fun pose(ms: Long): Float {
        val t = (ms / STEP_MS * STEP_MS % BREATH_MS).toFloat() / BREATH_MS
        val d = if (t < .5f) t * 2 else (1 - t) * 2
        return if (d < .5f) 2 * d * d else 1 - 2 * (1 - d) * (1 - d)
    }
    fun untilNext(ms: Long): Long = STEP_MS - ms % STEP_MS
    fun size(pose: Float): Float = 5 + 7 * pose
    fun opacity(pose: Float): Float = .45f + .55f * pose
}
