package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class CloneDestinationTest {
    @Test fun cloneDestination() {
        val src = File("src/main/java/dev/backplane/mobile/DataClone.kt").readText()
        assertTrue(src.contains("val destination = Triple(repo, parent, name)"))
        val check = src.substringAfter("LaunchedEffect(destination,").substringBefore("catch (e:")
        assertTrue(check.indexOf("checked = destination") > check.indexOf("dest = Clones.dest("))
        assertTrue(src.contains("DBtn(Msg.android_clone_go, true, checked == destination &&"))
        assertTrue(src.contains("checked != Triple(cloneRepoArg(picked, typed), parent, name) || go != dest"))
    }
}
