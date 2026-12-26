package dev.backplane.mobile

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

// The working square's poses are the desktop's, five steps a second, and nothing composes for a step.
class WorkingSquareTest {
    private fun source(path: String) = generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, path) }.first { it.exists() }.readText()

    @Test fun a_breath_is_the_desktops_six_poses() {
        val want = listOf(0f, 2 / 9f, 7 / 9f, 1f, 7 / 9f, 2 / 9f)
        val base = 1_000 * WorkingSquare.BREATH_MS
        want.forEachIndexed { i, w ->
            for (at in listOf(0L, 1L, 199L)) assertEquals("step $i, $at ms in", w, WorkingSquare.pose(base + i * WorkingSquare.STEP_MS + at), 1e-5f)
            assertTrue("step $i shows", abs(want[i] - want[(i + 1) % want.size]) > .2f)
        }
        assertEquals(5f, WorkingSquare.size(0f), 0f); assertEquals(12f, WorkingSquare.size(1f), 0f)
        assertEquals(.45f, WorkingSquare.opacity(0f), 0f); assertEquals(1f, WorkingSquare.opacity(1f), 1e-6f)
    }
    /** However late each wake-up is, there are at most five a second. */
    @Test fun eight_seconds_are_at_most_forty_steps() {
        for (late in listOf(0L, 3L, 70L)) {
            var now = 5_000_123L; val end = now + 8_000; var steps = 0
            while (now < end) { now += WorkingSquare.untilNext(now) + late; steps++ }
            assertTrue("$steps steps, each $late ms late", steps in 25..41)
        }
    }
    @Test fun it_is_the_desktops_square() {
        val part = source("native/gpui/src/part.rs"); val timeline = source("native/gpui/src/screens/timeline.rs")
        assertTrue(part.contains("PULSE: Duration = Duration::from_millis(${WorkingSquare.STEP_MS})"))
        assertTrue(part.contains("bounce(ease_in_out)((ms / step * step % ${WorkingSquare.BREATH_MS})"))
        assertTrue(timeline.contains("size(px(5. + 7. * d)).opacity(0.45 + 0.55 * d)"))
    }
    /** An endless transition draws at every refresh of the display, and reading the pose while composing composes the row for each step. */
    @Test fun the_row_has_no_endless_transition_and_reads_the_pose_only_to_draw() {
        val row = source("mobile/android/app/src/main/java/dev/backplane/mobile/DataViews.kt").substringAfter("private fun WorkingRow()").substringBefore("\n}\n")
        assertFalse(row.contains("rememberInfiniteTransition"))
        assertEquals("the one read", 1, Regex("""= pose\.floatValue""").findAll(row).count())
        assertTrue(row.substringAfter("drawBehind {").substringBefore("})").contains("= pose.floatValue"))
    }
}
