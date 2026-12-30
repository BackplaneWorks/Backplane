package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class BomConfirmedTest {
    @Test fun bomConfirmed() {
        val src = File("src/main/java/dev/backplane/mobile/DataMgmt.kt").readText()
        val editor = src.substringAfter("private fun BomEdit(").substringBefore("// ---- Checks")
        val success = editor.substringAfter("DataClient.bomEdit").substringAfter(".onSuccess").substringBefore(".onFailure")
        assertTrue(success.contains("dnp = value == \"yes\""))
        assertTrue(success.contains("savedMpn = value"))
        assertTrue(success.contains("mpn == before"))
        assertTrue(editor.contains("mpn.trim() != savedMpn"))
        assertTrue(editor.contains("write(\"dnp\", if (dnp)"))
        assertTrue(editor.contains("if (writing) return@launch"))
    }
}
