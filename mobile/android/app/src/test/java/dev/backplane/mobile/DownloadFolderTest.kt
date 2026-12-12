package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

class DownloadFolderTest {
    @Test fun sameNamedDownloadsKeepTheirFoldersAndOriginalFiles() {
        for (lot in listOf("lot-0760", "lot-0781")) {
            val path = "batches/$lot/HP-42.pdf"
            val row = DownloadRow(path, "HP-42.pdf", 0, -1, DownloadRow.State.RUN, folder = projectDownloadFolder(path))
            assertEquals(lot, row.detail(""))
            val done = row.copy(state = DownloadRow.State.DONE, file = File(path))
            assertEquals("$lot · Saved", done.detail("Saved"))
            assertEquals("HP-42.pdf", done.name)
            assertEquals(path, done.file!!.path)
        }
    }

    @Test fun noFolderForRootOrCredentialedShare() {
        assertEquals("", projectDownloadFolder("HP-42.pdf"))
        val row = DownloadRow("/s/private/HP-42.pdf", "HP-42.pdf", 10, 10, DownloadRow.State.DONE)
        assertEquals("Saved", row.detail("Saved"))
    }
}
