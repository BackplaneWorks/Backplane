package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class ReviewWritingTest {
    @Test fun reviewWriting() {
        val src = File("src/main/java/dev/backplane/mobile/DataReviewDiff.kt").readText()
        val submit = src.substringAfter("fun submit(w: Writing").substringBefore("fun askDiscard")
        assertTrue(submit.contains("if (writing === w)"))
        assertTrue(src.substringAfter("private fun WriteSheet").contains("readOnly = busy"))
    }
}
