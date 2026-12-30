package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class ReviewSelectionTest {
    @Test fun reviewSelection() {
        val src = File("src/main/java/dev/backplane/mobile/DataReviewDiff.kt").readText()
        val row = ReviewModel.Row(1, "first", n = "1", i = 0)
        val second = row.copy(t = "second", n = "2", i = 1)
        val pick = ReviewModel.pick(null, "file", 1)!!
        val original = listOf(row, second)
        val refreshed = listOf(row.copy(k = 0), row, second)
        assertNotEquals(ReviewModel.commentAnchor(original, pick.a, pick.b),
            ReviewModel.commentAnchor(refreshed, pick.a, pick.b))
        assertTrue(src.contains("var sel by remember(thread.id, page, scope, context)"))
        assertTrue(src.contains("if (p.scope == scope && p.context == context) sel ="))
    }
}
