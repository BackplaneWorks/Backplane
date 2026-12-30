package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class ReviewCommentTest {
    @Test fun reviewComment() {
        val src = File("src/main/java/dev/backplane/mobile/DataViewer.kt").readText()
        val page = src.substringAfter("private fun CommentsPage(")
        assertTrue(page.contains("DataClient.setDraft(box, it)"))
        assertTrue(page.contains("mutableStateOf(DataClient.draft(box))"))
        val press = page.substringAfter("testTag(\"review.add\")").substringBefore("catch (e:")
        assertFalse(press.substringBefore("DataClient.comment").contains("draft = \"\""))
        assertTrue(press.contains("DataClient.boxSent(box, sent)"))
        assertTrue(press.contains("if (draft == sent) draft = \"\""))
        assertNotEquals(BoxDraft.key("A", "review-comment/t"), BoxDraft.key("B", "review-comment/t"))
    }
}
