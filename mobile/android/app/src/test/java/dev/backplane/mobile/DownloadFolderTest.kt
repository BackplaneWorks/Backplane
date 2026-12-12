package dev.backplane.mobile

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException

class DownloadFolderTest {
    @get:Rule val temp = TemporaryFolder()
    @Before fun english() { Tr.fixed = "en" }
    @After fun reset() { Tr.fixed = null }

    @Test fun sameNamedDownloadsKeepTheirFoldersAndOriginalFiles() {
        for (lot in listOf("lot-0760", "lot-0781")) {
            val path = "batches/$lot/HP-42.pdf"
            val row = DownloadRow(path, "HP-42.pdf", 0, -1, DownloadRow.State.RUN, folder = projectDownloadFolder(path))
            assertEquals("", row.status)
            assertEquals("Folder: $lot", row.folderLabel)
            val done = row.copy(state = DownloadRow.State.DONE, file = File(path), storage = DownloadRow.Storage.PUBLIC)
            assertEquals("Saved to Downloads", done.status)
            assertEquals(row.folderLabel, done.folderLabel)
            assertEquals("HP-42.pdf", done.name)
            assertEquals(path, done.file!!.path)
        }
    }

    @Test fun noFolderForRootOrCredentialedShare() {
        assertEquals("", projectDownloadFolder("HP-42.pdf"))
        val row = DownloadRow("/s/private/HP-42.pdf", "HP-42.pdf", 10, 10, DownloadRow.State.DONE)
        assertEquals("", row.folderLabel)
        assertEquals("Could not save the file.", row.status)
    }

    @Test fun longFolderCannotCrowdOutFailureOrRetryResult() {
        val folder = "inspection - ".repeat(16) + "handoff"
        val path = "parts/$folder/inspection.csv"
        val row = DownloadRow(path, "inspection.csv", 0, -1, DownloadRow.State.FAIL, note = "no such file", folder = projectDownloadFolder(path))
        assertEquals("no such file", row.status)
        assertEquals("Folder: $folder", row.folderLabel)
        assertEquals(Msg.files_download_failed, row.copy(note = " ").status)
        val saved = row.completeDownload(temp.newFile(row.name)) { DownloadRow.Storage.PUBLIC }
        assertEquals("Saved to Downloads", saved.status)
        assertEquals(row.folderLabel, saved.folderLabel)
    }

    @Test fun sameNamedDownloadsReserveTheRevisionAndKeepTheFullLabel() {
        for (rev in listOf(19, 20)) {
            val folder = "Receiving inspection - west end - enclosure 42 - station D - rev $rev"
            val path = "$folder/readings.csv"
            val row = DownloadRow(path, "readings.csv", 1, 1, DownloadRow.State.DONE, folder = projectDownloadFolder(path))
            assertEquals("D - rev $rev", downloadFolderTail(row.folder))
            assertEquals("Folder: $folder", row.folderLabel)
            assertEquals("Could not save the file.", row.status)
        }
        assertEquals("", downloadFolderTail("lot-0760"))
        assertEquals("📁 - rev 19", downloadFolderTail("inspection 📁 - rev 19"))
    }

    @Test fun failedExportKeepsTheFileButCannotMasqueradeAsSaved() {
        val folder = "Saved to Downloads"
        val row = DownloadRow("route", "readings.csv", 0, -1, DownloadRow.State.RUN, folder = folder)
        val offline = row.copy(state = DownloadRow.State.FAIL, note = Msg.android_link_offline)
        val file = temp.newFile(row.name).apply { writeText("sample") }
        val cached = row.completeDownload(file) { throw IOException() }
        assertEquals(DownloadRow.State.DONE, cached.state)
        assertEquals("sample", cached.file!!.readText())
        val saved = cached.copy(storage = DownloadRow.Storage.PUBLIC, folder = "")
        val app = cached.copy(storage = DownloadRow.Storage.APP)
        for (lang in listOf("en", "es", "ja")) {
            Tr.fixed = lang
            assertEquals(Msg.android_link_offline, offline.status)
            assertEquals(Msg.gpui_imp_could_not_save_the_file, cached.status)
            assertEquals(Msg.gpui_c_boards_folder(folder), cached.folderLabel)
            assertEquals(Msg.android_download_saved, saved.status)
            assertEquals(Msg.android_files_saved, app.status)
        }
    }
}
