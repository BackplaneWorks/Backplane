package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class EnterpriseLogicTest {
    @Test fun teamOverviewHonorsBothPermissionLevelsAndOfflineAge() {
        val members = JSONObject("""{"state":"ok","items":[null,{},{"email":"member@example.com","role":"member"}]}""")
        val data = JSONObject("""{"me":{"tenant_name":"Example","role":"owner"}}""").put("members", members)
        val reply = JSONObject().put("state","offline").put("fetched_at",42L).put("data",data)
        val cached = EnterpriseLogic.teamOverview(reply)
        assertEquals("Example", cached.organization)
        assertEquals(42L, cached.fetchedAt)
        assertEquals(listOf("member@example.com" to "member"), cached.members)
        members.put("state","not_allowed").put("message","Restricted")
        val restricted = EnterpriseLogic.teamOverview(reply.put("state","ok"))
        assertEquals("owner", restricted.identity)
        assertEquals("Restricted", restricted.message)
        assertTrue(restricted.members.isEmpty())
        assertFalse(restricted.canRefresh)
        assertFalse(EnterpriseLogic.teamOverview(reply.put("state", "offline")).canRefresh)
        members.put("state","ok")
        val stale = EnterpriseLogic.teamOverview(reply.put("state", "error"))
        assertTrue(stale.canRefresh)
        assertEquals(42L, stale.fetchedAt)
        assertEquals(cached.members, stale.members)
        for (state in listOf("signed_out","not_allowed","not_offered","unknown")) {
            val denied = EnterpriseLogic.teamOverview(reply.put("state",state))
            assertFalse(denied.canRefresh)
            assertTrue(denied.members.isEmpty())
            assertTrue(denied.organization.isEmpty())
        }
    }


    @Test fun normalizeAndResolveUrls() {
        assertEquals(EnterpriseLogic.DEFAULT_URL, EnterpriseLogic.resolveUrl(""))
        assertEquals(EnterpriseLogic.DEFAULT_URL, EnterpriseLogic.resolveUrl("   "))
        assertEquals("https://enterprise.backplaneworks.com", EnterpriseLogic.normalizeUrl("https://enterprise.backplaneworks.com"))
        assertEquals("https://ent.example.com:8443", EnterpriseLogic.normalizeUrl("  https://ent.example.com:8443//  "))
        assertEquals("http://127.0.0.1:8080", EnterpriseLogic.normalizeUrl("http://127.0.0.1:8080"))
        assertEquals("http://localhost:9000", EnterpriseLogic.normalizeUrl("http://localhost:9000/"))
        assertEquals("http://[::1]:4100", EnterpriseLogic.normalizeUrl("http://[::1]:4100/"))

        assertNull(EnterpriseLogic.normalizeUrl(""))
        assertNull(EnterpriseLogic.normalizeUrl("http://ent.example.com"))
        assertNull(EnterpriseLogic.normalizeUrl("ent.example.com"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com/portal"))
        assertNull(EnterpriseLogic.normalizeUrl("ftp://ent.example.com"))
        assertNull(EnterpriseLogic.normalizeUrl("https://a@ent.example.com"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com:abc"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com?a=1"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com#frag"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com\n"))
        assertNull(EnterpriseLogic.normalizeUrl("https://ent.example.com:99999"))
        assertNull(EnterpriseLogic.normalizeUrl("https://"))
    }

    @Test fun callbackUriAndQueryParsing() {
        assertTrue(EnterpriseLogic.isCallbackUri("backplane://enterprise/callback?code=abc"))
        assertTrue(EnterpriseLogic.isCallbackUri("BACKPLANE://ENTERPRISE/callback?code=abc"))
        assertTrue(EnterpriseLogic.isCallbackUri("backplane://enterprise/callback"))
        assertFalse(EnterpriseLogic.isCallbackUri("backplane://enterprise/callbacks?code=x"))
        assertFalse(EnterpriseLogic.isCallbackUri("backplane://pair?url=http%3A%2F%2Fhost%3A3787%2F%23token%3Dabc"))
        assertFalse(EnterpriseLogic.isCallbackUri("https://enterprise/callback?code=x"))

        assertEquals(
            EnterpriseLogic.CallbackResult.Code("0b0e4c2a.xyz_-1"),
            EnterpriseLogic.parseCallback("backplane://enterprise/callback?code=0b0e4c2a.xyz_-1"),
        )
        assertEquals(
            EnterpriseLogic.CallbackResult.Code("a.b"),
            EnterpriseLogic.parseCallback("backplane://enterprise/callback?state=s&code=a%2Eb"),
        )
        assertEquals(
            EnterpriseLogic.CallbackResult.Error("access_denied", "No thanks"),
            EnterpriseLogic.parseCallback("backplane://enterprise/callback?error=access_denied&error_description=No+thanks"),
        )
        assertEquals(
            EnterpriseLogic.CallbackResult.Missing,
            EnterpriseLogic.parseCallback("backplane://enterprise/callback"),
        )
        assertEquals(
            EnterpriseLogic.CallbackResult.Missing,
            EnterpriseLogic.parseCallback("backplane://enterprise/callback?code="),
        )
        assertEquals(
            EnterpriseLogic.CallbackResult.Missing,
            EnterpriseLogic.parseCallback("https://other.example/cb?code=123"),
        )
    }

    @Test fun sharedEnterpriseCasesTableWhenPresent() {
        var f: File? = File("").absoluteFile
        while (f != null && !File(f, "test/mobile/enterprise_cases.json").exists()) f = f.parentFile
        val file = f?.let { File(it, "test/mobile/enterprise_cases.json") } ?: return
        val root = JSONObject(file.readText())

        fun arr(name: String): JSONArray = root.getJSONArray(name)
        for (i in 0 until arr("normalize").length()) {
            val c = arr("normalize").getJSONObject(i)
            assertEquals(c.getString("name"), c.getString("want"), EnterpriseLogic.normalizeUrl(c.getString("in")) ?: "")
        }
        for (i in 0 until arr("challenge").length()) {
            val c = arr("challenge").getJSONObject(i)
            assertEquals(c.getString("name"), c.getString("want"), EnterpriseLogic.pkceChallenge(c.getString("verifier")))
        }
        for (i in 0 until arr("start").length()) {
            val c = arr("start").getJSONObject(i)
            assertEquals(
                c.getString("name"),
                c.getString("want"),
                EnterpriseLogic.startUrl(c.getString("base"), c.getString("org"), c.getString("provider"), c.getString("idp"), c.getString("challenge")),
            )
        }
        for (i in 0 until arr("pick").length()) {
            val c = arr("pick").getJSONObject(i)
            val list = EnterpriseLogic.parseProviders(c.getJSONArray("list").toString())
            assertEquals(c.getString("name"), c.getString("want"), EnterpriseLogic.pickProvider(list, c.getString("want_kind")))
        }
        for (i in 0 until arr("callback").length()) {
            val c = arr("callback").getJSONObject(i)
            val input = c.getString("in")
            val kind = c.getString("kind")
            val parsed = EnterpriseLogic.parseCallback(input)
            when (kind) {
                "code" -> assertEquals(c.getString("name"), EnterpriseLogic.CallbackResult.Code(c.getString("value")), parsed)
                "failed" -> {
                    assertTrue(c.getString("name"), EnterpriseLogic.isCallbackUri(input))
                    val v = c.getString("value")
                    if (v.isEmpty()) assertEquals(c.getString("name"), EnterpriseLogic.CallbackResult.Missing, parsed)
                    else assertEquals(c.getString("name"), v, (parsed as EnterpriseLogic.CallbackResult.Error).error)
                }
                "other" -> assertFalse(c.getString("name"), EnterpriseLogic.isCallbackUri(input))
            }
        }
        for (i in 0 until arr("hubs").length()) {
            val c = arr("hubs").getJSONObject(i)
            val row = c.getJSONObject("row")
            val vm = EnterpriseLogic.parseVm(row)
            val wantId = c.getString("id")
            if (wantId.isEmpty()) {
                assertNull(c.getString("name"), vm)
            } else {
                assertEquals(c.getString("name"), wantId, vm!!.id)
                assertEquals(c.getString("name"), c.getString("label"), vm.label)
                assertEquals(c.getString("name"), c.getString("status"), vm.status.name.lowercase())
                assertEquals(c.getString("name"), c.getBoolean("wake"), vm.canWake)
                assertEquals(c.getString("name"), c.getBoolean("connect"), vm.canConnect)
            }
        }
        for (i in 0 until arr("link").length()) {
            val c = arr("link").getJSONObject(i)
            assertEquals(c.getString("name"), c.getString("want"), EnterpriseLogic.cloudHubBase(c.getString("base"), c.getString("id")))
        }
        for (i in 0 until arr("cloud_progress").length()) {
            val c = arr("cloud_progress").getJSONObject(i)
            val hubs = EnterpriseLogic.parseVms(c.getJSONArray("hubs").toString())
            val g = EnterpriseLogic.cloudProgress(
                signedIn = c.getBoolean("signed_in"),
                signingIn = c.getBoolean("signing_in"),
                hubsLoaded = c.getBoolean("hubs_loaded"),
                hubs = hubs,
                creating = c.getBoolean("creating"),
                waking = c.getBoolean("waking"),
                pairing = c.getBoolean("pairing"),
                connected = c.getBoolean("connected"),
                error = c.getString("error"),
                mayCreate = c.optBoolean("may_create", true),
            )
            val wantCompleted = c.getJSONArray("completed").let { a -> (0 until a.length()).map { a.getString(it) } }
            val name = c.getString("name")
            assertEquals(name, c.getString("phase"), g.phase.id)
            assertEquals(name, wantCompleted, g.completed.map { it.id })
            assertEquals(name, c.getString("action"), g.action.kind)
            assertEquals(name, c.getString("hub_id"), g.action.hubId)
            assertEquals(name, c.getBoolean("failed"), g.failed)
        }
        for (i in 0 until arr("fresh_name").length()) {
            val c = arr("fresh_name").getJSONObject(i)
            val taken = c.getJSONArray("taken").let { a -> (0 until a.length()).map { a.getString(it) } }
            assertEquals(c.getString("name"), c.getString("want"), EnterpriseLogic.freshName(taken))
        }
        for (i in 0 until arr("create_body").length()) {
            val c = arr("create_body").getJSONObject(i)
            val g = EnterpriseLogic.createBody(c.getString("hub_name"), c.getString("user_id"))
            val wantUid = c.getString("want_user_id")
            if (wantUid.isEmpty()) {
                assertNull(c.getString("name"), g)
            } else {
                assertEquals(c.getString("name"), c.getString("want_name"), g?.optString("name"))
                assertEquals(c.getString("name"), wantUid, g?.optString("assignedUserId"))
            }
        }
        for (i in 0 until arr("may_create").length()) {
            val c = arr("may_create").getJSONObject(i)
            val perms = c.getJSONArray("permissions").let { a -> (0 until a.length()).map { a.getString(it) } }
            assertEquals(c.getString("name"), c.getBoolean("want"), EnterpriseLogic.mayCreate(perms))
        }
        for (i in 0 until arr("create_conflict").length()) {
            val c = arr("create_conflict").getJSONObject(i)
            val after = EnterpriseLogic.parseVms(c.getJSONArray("after").toString())
            val g = EnterpriseLogic.resolveCreateConflict(c.getString("tried"), c.getString("me"), after)
            assertEquals(c.getString("name"), c.getString("want_kind"), g.kind)
            assertEquals(c.getString("name"), c.getString("want_value"), g.value)
        }
    }
}
