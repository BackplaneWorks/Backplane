package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class ReviewSelectionTest {
    @Test fun selectionFollowsOnlyUnchangedRowsOfItsFile() {
        val head = ReviewModel.Row(4, "@@", h = "one")
        val line = ReviewModel.Row(1, "same", n = "1", i = 0)
        val file = ReviewModel.File("file", lines = listOf(head, line))
        val other = file.copy(name = "other")
        val old = listOf(file, other)
        val pick = ReviewModel.Sel("file", 1, 1)
        assertTrue(pick.survives(old, listOf(file.copy(), other)))
        assertTrue(pick.survives(old, listOf(other.copy(lines = emptyList()), file)))
        assertFalse(pick.survives(old, listOf(file.copy(lines = listOf(head.copy(h = "two"), line)))))
        assertFalse(pick.survives(old, listOf(other)))
        assertFalse(pick.copy(a = 2).survives(old, old))
        assertFalse(pick.copy(b = -1).survives(old, old))
    }
}
