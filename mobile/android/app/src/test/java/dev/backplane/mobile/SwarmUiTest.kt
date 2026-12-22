package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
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

    // a room link (link.resolve) to a swarm opens its board, as the hub says or as the swarm list knows it; a plain room opens its page
    @Test fun aSwarmLinkOpensItsBoard() {
        assertTrue(SwarmParse.linkOpensBoard(true, "r7", emptyList()))
        assertTrue(SwarmParse.linkOpensBoard(false, "r1", listOf("r1")))
        assertFalse(SwarmParse.linkOpensBoard(false, "r8", listOf("r1")))
    }

    @Test fun theBoardReadsAsTheHubWritesIt() {
        val b = SwarmParse.board(got)
        assertEquals(listOf("paused", "circular", "a debounced encoder"), listOf(b.room.state, b.room.reason, b.room.goal))
        assertEquals(listOf("opus", "codex"), b.members.map { it.name })
        assertEquals("", b.members[0].role); assertEquals("tester", b.members[1].role)
        assertEquals(listOf("m1", "m2", "m3", "m4"), b.posts.map { it.id })
        assertEquals("seconds from the hub, ms on the phone", 10_000L, b.posts[0].at); assertEquals(1_794_385_718_000L, swarmMs(1_794_385_718_000L))
        assertTrue(b.posts[2].guard); assertEquals("paused", b.posts[3].held); assertEquals(listOf("src/a.rs"), b.posts[0].files)
        assertEquals(listOf("out/wave.png"), b.posts[0].images); assertTrue(b.posts[1].images.isEmpty())
    }
    @Test fun aClaimIsWaitingWhileAPeerHoldsItsFileAndPlainOnceDone() {
        val b = SwarmParse.board(got)
        assertEquals("held", SwarmUi.claim(b.posts[0], b.claims)); assertEquals("waiting", SwarmUi.claim(b.posts[1], b.claims))
        assertEquals("answered by a done: no open claim", "", SwarmUi.claim(b.posts[0], b.claims.drop(1)))
        assertEquals("not a claim", "", SwarmUi.claim(b.posts[3], b.claims))
    }
    @Test fun aRereadAppendsTheNewerPostsOncePerId() {
        val old = SwarmParse.board(got)
        val fresh = SwarmParse.board(JSONObject(got.toString()).put("posts", org.json.JSONArray().put(JSONObject().put("id", "m4").put("text", "edited")).put(JSONObject().put("id", "m5").put("text", "new"))))
        val m = SwarmUi.merge(old, fresh, SwarmUi.since(old))
        assertEquals("m4", SwarmUi.since(old))
        assertEquals(listOf("m1", "m2", "m3", "m4", "m5"), m.posts.map { it.id }); assertEquals("edited", m.posts[3].text)
        assertEquals("a whole read replaces", fresh, SwarmUi.merge(old, fresh, ""))
    }
    @Test fun theStateLineOffersWhatTheStateAllows() {
        assertEquals(listOf("pause", "stop"), SwarmUi.controls("active"))
        assertEquals(listOf("resume", "stop"), SwarmUi.controls("paused"))
        assertEquals(emptyList<String>(), SwarmUi.controls("done")); assertEquals(emptyList<String>(), SwarmUi.controls("stopped"))
        assertTrue(SwarmUi.ended("done") && SwarmUi.ended("stopped")); assertFalse(SwarmUi.ended("paused"))
    }
    @Test fun aProjectListsItsLiveSwarmsOnly() {
        val all = SwarmParse.list(JSONObject("""{"swarms":[{"id":"a","name":"A","project":"p1","state":"active","members":3},{"id":"b","name":"B","project":"p1","state":"done","members":2},
            {"id":"c","name":"C","project":"p2","state":"paused","members":2},{"id":"d","name":"D","project":"p1","state":"paused","reason":"idle","members":4}]}"""))
        assertEquals(listOf("a", "d"), SwarmUi.live(all, "p1").map { it.id }); assertEquals(3, all[0].members)
    }
    @Test fun aSynthesisIsSetApartAndAGuardHasNoLabels() {
        val b = SwarmParse.board(got)
        assertEquals(emptyList<String>(), SwarmUi.labels(b.posts[2]))
        assertFalse("a guard's post is grey, not dimmed", SwarmUi.dimmed(b.posts[2].copy(held = "guard"))); assertTrue(SwarmUi.dimmed(b.posts[3]))
        val syn = b.posts[0].copy(tags = listOf("synthesis", "done"))
        assertTrue(SwarmUi.synthesis(syn)); assertEquals(listOf("done"), SwarmUi.labels(syn))
    }
    @Test fun newSwarmNeedsATopicAndTwoTo128Members() {
        val m = DSwarmPick("claude")
        assertFalse(SwarmUi.canCreate("", listOf(m, m))); assertFalse(SwarmUi.canCreate("t", listOf(m)))
        assertTrue(SwarmUi.canCreate("t", List(128) { m })); assertFalse(SwarmUi.canCreate("t", List(129) { m }))
        assertEquals("""{"provider":"codex"}""", DSwarmPick("codex", "", " ").json().toString())
        assertEquals(setOf("provider", "model", "role"), DSwarmPick("claude", "opus", "critic").json().keySet())
    }
    @Test fun aSwarmAcrossMachinesBadgesMembersElsewhereAndKeepsTheHubsWords() {
        val long = "backplane-mac01s-Mac-mini.local"
        val x = SwarmParse.board(JSONObject("""{"room":{"id":"r1","name":"x","state":"paused","reason":"idle",
            "sync":{"role":"home","state":"offline","pending":0,"tone":"warn","title":"Runs here · 1 member on $long (offline)","say":"$long is offline (since 5m ago)."},
            "places":[{"label":"This machine","value":"","note":"","ok":true},{"label":"$long","value":"l1","note":"offline","ok":false},{"label":"Desk","value":"l2","note":"","ok":true}]},
          "members":[{"member":"thread:t1","thread":"t1","name":"builder","state":"idle","machine":""},
            {"member":"thread:l1~t9","thread":"l1~t9","name":"critic","state":"offline","machine":"$long","reachSay":"offline since 5m ago","about":"critic@$long runs on $long. Link: offline since 5m ago. Last heard 6m ago."}],
          "posts":[{"id":"p1","from":"builder","thread":"t1","text":"mine","tags":["claim"],"files":["a.rs"],"at":1,"machine":""},
            {"id":"p2","from":"critic","thread":"l1~t9","text":"theirs","tags":["claim"],"files":["b.rs"],"at":2,"machine":"$long"},
            {"id":"m1","from":"you","thread":"","text":"later","at":3,"pending":true,"pendingSay":"Waiting for Bench"}],
          "claims":[{"post":"p1","thread":"t1","files":["a.rs"],"state":"held","line":"held by builder"},
            {"post":"p2","thread":"l1~t9","files":["b.rs"],"state":"held","say":"out of reach","line":"held by critic@$long · out of reach"}]}"""))
        assertEquals("offline", x.room.sync?.state); assertEquals("warn", x.room.sync?.tone); assertTrue(x.room.sync!!.say.contains("is offline"))
        assertNull("a swarm of one machine has no sync", SwarmParse.board(got).room.sync); assertTrue(SwarmParse.board(got).room.places.isEmpty())
        assertNull("a member here has no badge", SwarmUi.badge(x.members[0].machine)); assertEquals("@$long", SwarmUi.badge(x.members[1].machine))
        assertEquals("offline since 5m ago", x.members[1].reachSay); assertTrue(x.members[1].about.endsWith("Last heard 6m ago."))
        assertNull(SwarmUi.badge(x.posts[0].machine)); assertTrue(SwarmUi.off(x.posts[1], x.members)); assertFalse(SwarmUi.off(x.posts[0], x.members))
        assertEquals("held by builder" to false, SwarmUi.claimLine(x.posts[0], x.claims)); assertEquals(true, SwarmUi.claimLine(x.posts[1], x.claims)?.second)
        assertNull("one machine: the plain waiting mark", SwarmUi.claimLine(SwarmParse.board(got).posts[1], SwarmParse.board(got).claims))
        assertTrue(x.posts[2].pending); assertTrue(SwarmUi.dimmed(x.posts[2])); assertEquals("a post that waits is not the cursor", "p2", SwarmUi.since(x))
        val sent = SwarmUi.merge(x, x.copy(posts = listOf(x.posts[2].copy(id = "pl1.m1", pending = false))), "p2")
        assertEquals("a waiting post leaves when the home has it", listOf("p1", "p2", "pl1.m1"), sent.posts.map { it.id })
        assertEquals(listOf("This machine", "$long · offline", "Desk"), x.room.places.map { SwarmUi.placeLabel(it) }); assertFalse(x.room.places[1].ok)
        assertEquals("Desk", SwarmUi.placeLabel("l2", x.room.places)); assertEquals("This machine", SwarmUi.placeLabel("gone", x.room.places)); assertEquals("", SwarmUi.placeLabel("", emptyList()))
        assertEquals(setOf("provider", "machine"), DSwarmPick("claude", machine = "l2").json().keySet())
        val l = JSONObject("""{"swarms":[{"id":"r1","name":"x","project":"p","state":"active","members":3,"spans":"2 on Desk · offline"}],"machines":[{"label":"This machine","value":"","note":"","ok":true},{"label":"Desk","value":"l2","note":"","ok":true}]}""")
        assertEquals("2 on Desk · offline", SwarmParse.list(l)[0].spans); assertEquals(2, SwarmParse.places(l).size)
    }
    @Test fun aRemovedMembersChipOpensNothing() {
        val b = SwarmParse.board(got)
        assertTrue(SwarmUi.opens(b.members[0])); assertFalse(SwarmUi.opens(b.members[1]))
    }
    @Test fun aNewMemberRowTakesAProviderThatCanRun() {
        val ms = listOf("codex" to listOf(DModel("gpt", "gpt", false, "no CLI")), "claude" to listOf(DModel("opus", "Opus", true, "")))
        assertEquals("claude", SwarmUi.firstPick(ms).provider)
    }
    @Test fun personPostsUseRightAlignedUserBubblesExceptGuardsAndSynthesis() {
        val b = SwarmParse.board(got)
        val mine = DSwarmPost("u1", "you", "", "", "hey guys", emptyList(), "", emptyList(), emptyList(), false, "", 100L)
        val mineEmpty = mine.copy(id = "u2", from = "")
        val mineSynth = mine.copy(id = "u3", tags = listOf("synthesis"))
        val mineGuard = mine.copy(id = "u4", guard = true)
        assertTrue(SwarmUi.isUserBubble(mine))
        assertTrue(SwarmUi.isUserBubble(mineEmpty))
        assertFalse(SwarmUi.isUserBubble(b.posts[0]))
        assertFalse(SwarmUi.isUserBubble(mineSynth))
        assertFalse(SwarmUi.isUserBubble(mineGuard))
        assertTrue(SwarmUi.isRoomPostMine("you"))
        assertTrue(SwarmUi.isRoomPostMine(""))
        assertFalse(SwarmUi.isRoomPostMine("Mochi"))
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
    }
}
