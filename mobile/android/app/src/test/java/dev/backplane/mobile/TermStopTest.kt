package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class TermStopTest {
    @Test fun termStop() {
        val src = File("src/main/java/dev/backplane/mobile/TermClient.kt").readText()
        val stop = src.substringAfter("fun stop(key:").substringBefore("suspend fun list(")
        assertTrue(stop.contains("if (sc.stopping) return"))
        assertTrue(stop.contains("sc.stopError = e.message"))
        assertTrue(stop.substringAfter("finally {").contains("sc.stopping = false"))
        val views = File("src/main/java/dev/backplane/mobile/TermViews.kt").readLines()
        assertEquals(2, views.count { it.contains("DMono(Tr.t(sc.stopError)") })
        assertEquals(2, views.count { it.contains("!sc.stopping") })
    }
}
