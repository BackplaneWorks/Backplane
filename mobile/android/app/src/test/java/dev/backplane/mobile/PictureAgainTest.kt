package dev.backplane.mobile

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.toList
import okhttp3.OkHttpClient
import okhttp3.Request
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.ServerSocket
import kotlin.concurrent.thread

/** A picture that could not be had is asked for again, once a connection, and never twice at the same time. */
class PictureAgainTest {
    private val online = MutableStateFlow(false)
    private suspend fun set(on: Boolean) { online.value = on; repeat(5) { yield() } }

    @Test fun `a row drawn before the connection is up asks when it is`() = runBlocking {
        var asked = 0
        val got = async { untilThere(online) { asked++; "picture" }.toList() }
        repeat(5) { yield() }
        assertEquals(0, asked)
        set(true)
        assertEquals(listOf<String?>("picture"), got.await())
        assertEquals(1, asked)
    }

    @Test fun `what fails for good is asked for once a connection`() = runBlocking {
        var asked = 0
        val row = launch { untilThere(online) { asked++; null as String? }.collect { } }
        for (n in 1..3) {
            set(true); delay(20)
            assertEquals(n, asked)
            set(false)
        }
        row.cancel()
    }

    @Test fun `the ask under way ends with its connection`() = runBlocking {
        var asked = 0; var running = 0; var most = 0
        val got = async {
            untilThere(online) {
                val n = ++asked; most = maxOf(most, ++running)
                try { if (n == 1) awaitCancellation(); "picture $n" } finally { running-- }
            }.toList()
        }
        set(true); assertEquals(1, running)
        set(false); assertEquals(0, running)
        set(true)
        assertEquals(listOf<String?>("picture 2"), got.await())
        assertEquals(1, most)
    }

    // One answer: `head`, then what `then` does with the connection.
    private fun <T> served(head: String, then: (java.net.Socket) -> Unit, use: (okhttp3.Call) -> T): T = ServerSocket(0, 1, java.net.InetAddress.getLoopbackAddress()).use { s ->
        thread(isDaemon = true) { runCatching { s.accept().use { c -> c.getInputStream().read(ByteArray(4096)); c.getOutputStream().write(head.toByteArray()); c.getOutputStream().flush(); then(c) } } }
        use(OkHttpClient().newCall(Request.Builder().url("http://127.0.0.1:${s.localPort}/").build()))
    }

    @Test fun `a good answer is its bytes and a 404 is none`() {
        assertEquals("abc", served("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc", {}) { c -> runBlocking { c.goodBytes() } }?.decodeToString())
        assertNull(served("HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nabc", {}) { c -> runBlocking { c.goodBytes() } })
    }

    @Test fun `a download that is cancelled stops`() {
        val hungUp = java.util.concurrent.CountDownLatch(1); val began = java.util.concurrent.CountDownLatch(1)
        served("HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\nabc", { c -> began.countDown(); if (runCatching { c.getInputStream().read() }.getOrDefault(-1) == -1) hungUp.countDown() }) { c ->
            runBlocking {
                val job = launch(Dispatchers.Default) { c.goodBytes() }
                assertTrue(began.await(5, java.util.concurrent.TimeUnit.SECONDS))
                job.cancelAndJoin()
            }
            assertTrue("the server still has the connection", hungUp.await(5, java.util.concurrent.TimeUnit.SECONDS))
        }
    }
}
