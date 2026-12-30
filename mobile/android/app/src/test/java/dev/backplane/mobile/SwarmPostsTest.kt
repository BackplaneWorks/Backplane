package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class SwarmPostsTest {
    @Test fun regression() {
        val board = SwarmParse.board(org.json.JSONObject("""{"room":{"id":"r"},"posts":[{"id":"p"}]}"""))
        val post = board.posts.single()
        val fresh = board.copy(posts = emptyList(), room = board.room.copy(state = "paused"))
        for (n in listOf(100, 10000)) {
            val old = board.copy(posts = List(n) { post.copy(id = "p$it") })
            val since = SwarmUi.since(old)
            fun before(): DSwarmBoard {
                val ids = fresh.posts.map { it.id }.toSet()
                return fresh.copy(posts = old.posts.filter { it.id !in ids && !it.pending } + fresh.posts)
            }
            fun after() = SwarmUi.merge(old, fresh, since)
            assertEquals(before(), after())
            assertSame(old.posts, after().posts)
            val waiting = old.copy(posts = old.posts + post.copy(pending = true))
            assertEquals(old.posts, SwarmUi.merge(waiting, fresh, since).posts)
            var sum = 0
            fun time(block: () -> DSwarmBoard): Long = kotlin.system.measureNanoTime {
                repeat(100) { sum += block().posts.size }
            }
            time(::before)
            time(::after)
            val a = List(5) { time(::before) }.sorted()[2]
            val b = List(5) { time(::after) }.sorted()[2]
            assertEquals(1200 * n, sum)
            println("swarm history n=$n 100 updates median ns before=$a after=$b")
        }
    }
}
