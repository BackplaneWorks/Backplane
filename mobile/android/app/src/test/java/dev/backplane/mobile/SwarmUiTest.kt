package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

// Swarms on the phone (docs/SWARM.md, Client data): the board as `swarm.get` gives it, and what the screen decides from it.
class SwarmUiTest {
    @Test fun imageOnlyHumanPosts() {
        assertFalse(SwarmUi.canPost(" ", 0))
        assertTrue(SwarmUi.canPost("", 1))
        assertTrue(SwarmUi.canPost("caption", 1))
        val board = SwarmParse.board(JSONObject("""{"room":{"id":"r"},"posts":[{"id":"p","from":"you","text":"","images":["photo.png"]}]}"""))
        assertTrue(SwarmUi.isUserBubble(board.posts.single()))
        assertEquals(listOf("photo.png"), board.posts.single().images)
    }
    // the shape native/host/src/bots/swarm.rs `board` writes
    private val got = JSONObject("""{"room":{"id":"r1","name":"debounce","kind":"swarm","project":"p1","goal":"a debounced encoder","state":"paused","reason":"circular","by":"t-boss","budget":{},"used":{}},
      "members":[{"member":"thread:t1","thread":"t1","name":"opus","color":"#e06c75","role":null,"provider":"claude","model":"opus","state":"working","title":"debounce · opus"},
                 {"member":"thread:t2","thread":"t2","name":"codex","color":"#61afef","role":"tester","provider":"codex","model":"","state":"removed","title":""}],
      "posts":[{"id":"m1","from":"opus","thread":"t1","color":"#e06c75","text":"I'll take it","tags":["claim"],"reply":"","mentions":[],"files":["src/a.rs"],"images":["out/wave.png"],"guard":false,"held":"","at":10},
               {"id":"m2","from":"codex","thread":"t2","color":"#61afef","text":"me too","tags":["claim"],"reply":"","mentions":[],"files":["src/a.rs"],"guard":false,"held":"","at":11},
               {"id":"m3","from":"hub","thread":"","color":"","text":"The room circles: paused.","tags":[],"reply":"","mentions":[],"files":[],"guard":true,"held":"","at":12},
               {"id":"m4","from":"codex","thread":"t2","color":"#61afef","text":"still","tags":["critique"],"reply":"","mentions":[],"files":[],"guard":false,"held":"paused","at":13}],
      "claims":[{"post":"m1","thread":"t1","files":["src/a.rs"],"state":"held"},{"post":"m2","thread":"t2","files":["src/a.rs"],"state":"waiting"}]}""")

    @Test fun aRereadAppendsTheNewerPostsOncePerId() {
        val old = SwarmParse.board(got)
        val fresh = SwarmParse.board(JSONObject(got.toString()).put("posts", org.json.JSONArray().put(JSONObject().put("id", "m4").put("text", "edited")).put(JSONObject().put("id", "m5").put("text", "new"))))
        val m = SwarmUi.merge(old, fresh, SwarmUi.since(old))
        assertEquals("m4", SwarmUi.since(old))
        assertEquals(listOf("m1", "m2", "m3", "m4", "m5"), m.posts.map { it.id }); assertEquals("edited", m.posts[3].text)
        assertEquals("a whole read replaces", fresh, SwarmUi.merge(old, fresh, ""))
    }
    @Test fun modelFilterPreservesAndSearchesLargeModelCatalogsWithoutTruncation() {
        val choices = listOf(DChoice("default", "", true, true, "", "", "Pi's configured default")) +
            (0 until 120).map { i ->
                val id = "openrouter/model-%03d".format(i)
                DChoice(id, id, false, true, "", "", if (i == 95) "Reasoning flagship" else "")
            }
        assertEquals(121, ModelFilter.filterChoices(choices, "").size)
        assertEquals(listOf("openrouter/model-095"), ModelFilter.filterChoices(choices, "reasoning flagship").map { it.value })
        assertEquals(listOf("openrouter/model-119"), ModelFilter.filterChoices(choices, "model-119").map { it.value })
        assertTrue(ModelFilter.filterChoices(choices, "does-not-exist").isEmpty())

        val swarmModels = (0 until 120).map { i -> DModel("openrouter/model-%03d".format(i), if (i == 42) "Fast Coder" else "openrouter/model-%03d".format(i), true, "") }
        assertEquals(120, ModelFilter.filterModels(swarmModels, "").size)
        assertEquals(listOf("openrouter/model-042"), ModelFilter.filterModels(swarmModels, "fast coder").map { it.value })

        val claudeChoices = listOf(
            DChoice("default", "", false, true, "", "", "Default (recommended) · claude-opus-5-6"),
            DChoice("Opus 5.6 · claude-opus-5-6", "opus", true, true, "", "", ""),
            DChoice("Haiku 4.5 · claude-haiku-4-5-20251001", "haiku", false, true, "", "", ""),
        )
        assertEquals(listOf("", "opus"), ModelFilter.filterChoices(claudeChoices, "opus 5.6").map { it.value })
        assertEquals(listOf("", "opus"), ModelFilter.filterChoices(claudeChoices, "opus 5-6").map { it.value })
        assertEquals(listOf("haiku"), ModelFilter.filterChoices(claudeChoices, "haiku 4.5").map { it.value })
        assertTrue(ModelFilter.filterChoices(claudeChoices, "opus 5.5").isEmpty())
        assertTrue(ModelFilter.filterChoices(claudeChoices, "haiku 5.2").isEmpty())
        assertTrue(ModelFilter.filterChoices(claudeChoices, "haiku 5-2").isEmpty())
        assertFalse(ModelFilter.matches("opus 5.6", "opus", "Opus 15.6 · claude-opus-15-6"))
        assertFalse(ModelFilter.matches("opus 5.6", "opus", "Opus 5.60 · claude-opus-5-60"))
        assertFalse(ModelFilter.matches("gpt 8.07", "gpt-5-2025-08-07"))
    }
}
