package dev.backplane.mobile

import java.io.File
import java.net.ServerSocket
import kotlin.concurrent.thread
import java.net.InetSocketAddress
import java.util.zip.GZIPOutputStream
import java.io.ByteArrayOutputStream
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class SolidEngineTest {
    @get:Rule val temp = TemporaryFolder()
    private val server = ServerSocket().apply { bind(InetSocketAddress("127.0.0.1", 0)) }
    private val origin = "http://127.0.0.1:${server.localPort}"
    private val url = "$origin/solidcraft-web/solidcraft-web-abcdef_bg.wasm"
    private val files get() = File(temp.root, "solid-engine").listFiles().orEmpty()
    @Volatile private var requests = 0
    @Volatile private var length = 20000
    @Volatile private var code = 200
    private val data = ByteArray(length) { it.toByte() }
    @Volatile private var cut = false
    @Volatile private var missingAuth = false
    private val worker = thread(isDaemon = true) {
        while (!server.isClosed) {
            val connection = try { server.accept() } catch (_: java.net.SocketException) { break }
            connection.use { socket ->
                val reader = socket.getInputStream().bufferedReader()
                val headers = generateSequence { reader.readLine() }.takeWhile { it.isNotEmpty() }.toList()
                if (headers.none { it == "Authorization: Bearer paired" }) missingAuth = true
                requests++
                val gzip = ByteArrayOutputStream()
                GZIPOutputStream(gzip).use { it.write(data) }
                val payload = gzip.toByteArray()
                val n = payload.size - if (cut) 5 else 0
                val header = buildString {
                    append("HTTP/1.1 $code Test\r\nConnection: close\r\n")
                    append("Content-Type: application/wasm\r\nX-Uncompressed-Length: ${this@SolidEngineTest.length}\r\n")
                    if (code == 302) append("Location: $origin/elsewhere\r\n")
                    append("Content-Encoding: gzip\r\nContent-Length: $n\r\n\r\n")
                }
                socket.getOutputStream().apply {
                    write(header.toByteArray())
                    write(payload, 0, n)
                }
            }
        }
    }
    @After fun stop() {
        server.close()
        worker.join(1000)
        assertFalse(missingAuth)
    }
    private fun get(address: String = url, space: Long = Long.MAX_VALUE) =
        SolidEngine.open(temp.root, origin, address, "paired") { space }
    private fun read(address: String = url) {
        assertArrayEquals(data, get(address)!!.stream.use { it.readBytes() })
    }
    @Test fun keptAndReplacedOnlyAfterCompletion() {
        read()
        assertEquals(data.size.toLong(), files.single().length())
        read()
        assertEquals(1, requests)
        val another = url.replace("abcdef", "1234")
        File(files.single().parentFile, "download-previous.tmp").writeText("partial")
        cut = true
        assertNull(get(another))
        cut = false
        assertEquals(1, files.size)
        read()
        assertEquals(2, requests)
        read(another)
        assertEquals(1, files.size)
        files.single().writeBytes(byteArrayOf(0))
        read(another)
        assertEquals(4, requests)
    }
    @Test fun failedBootDropsSameSizeDamageAndRetries() {
        read()
        files.single().writeBytes(ByteArray(data.size))
        val damaged = get()!!
        damaged.stream.use { assertArrayEquals(ByteArray(data.size), it.readBytes()) }
        assertEquals(1, requests)
        damaged.bootFailed()
        assertTrue(files.isEmpty())
        read()
        assertEquals(2, requests)
        read(url.replace("abcdef", "1234"))
        damaged.bootFailed()
        assertEquals(1, files.size)
    }
    @Test fun fallback() {
        for (bad in listOf(url.replace("127.0.0.1","localhost"), url.replace("http:", "https:"),
                url + "?q", url.replace("abcdef", "unhashed"), url.replace(origin, origin + "0"))) assertNull(get(bad))
        assertNull(get(space = 0))
        assertEquals(0, requests)
        assertNull(get(space = 32L * 1024 * 1024 + 1))
        length++
        assertNull(get())
        assertTrue(files.isEmpty())
        code = 302
        length--
        assertNull(get())
        assertEquals(3, requests)
        assertTrue(files.isEmpty())
    }
    @Test fun rejectOversizedReplacement() {
        val buffer = ByteArray(data.size)
        get()!!.stream.use { assertEquals(data.size, it.read(buffer)) }
        assertArrayEquals(data, buffer)
        read()
        assertEquals(1, requests)
        length--
        assertNull(get(url.replace("abcdef", "bb")))
        assertEquals(1, files.size)
    }
    @Test fun cutGzipCannotBeKept() {
        cut = true
        assertNull(get())
        assertTrue(files.isEmpty())
    }
}
