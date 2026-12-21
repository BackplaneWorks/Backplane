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
    private val vm1 = "0b0e4c2a-1111-4222-8333-444455556666"
    private val vm2 = "1b0e4c2a-1111-4222-8333-444455556666"
    private val vm3 = "2b0e4c2a-1111-4222-8333-444455556666"
    private val vm4 = "3b0e4c2a-1111-4222-8333-444455556666"
    private val vm5 = "4b0e4c2a-1111-4222-8333-444455556666"
    private val vm6 = "5b0e4c2a-1111-4222-8333-444455556666"
    private val vm7 = "6b0e4c2a-1111-4222-8333-444455556666"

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

    @Test fun normalizeOrgSlugChecks() {
        assertEquals("", EnterpriseLogic.normalizeOrgSlug(""))
        assertEquals("", EnterpriseLogic.normalizeOrgSlug("   "))
        assertEquals("acme-hw", EnterpriseLogic.normalizeOrgSlug("  Acme-HW  "))
        assertEquals("a1", EnterpriseLogic.normalizeOrgSlug("a1"))

        assertNull(EnterpriseLogic.normalizeOrgSlug("a"))
        assertNull(EnterpriseLogic.normalizeOrgSlug("-acme"))
        assertNull(EnterpriseLogic.normalizeOrgSlug("acme-"))
        assertNull(EnterpriseLogic.normalizeOrgSlug("ac--me"))
        assertNull(EnterpriseLogic.normalizeOrgSlug("ac_me"))
        assertNull(EnterpriseLogic.normalizeOrgSlug("a".repeat(64)))
    }

    @Test fun pkceChallengeMatchesRfc7636Vector() {
        // RFC 7636 Appendix B test vector
        val verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
        val expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        assertEquals(expected, EnterpriseLogic.pkceChallenge(verifier))
        assertTrue(EnterpriseLogic.isValidChallenge(expected))

        val v2 = EnterpriseLogic.generateCodeVerifier()
        val c2 = EnterpriseLogic.pkceChallenge(v2)
        assertTrue(v2.length >= 43)
        assertTrue(EnterpriseLogic.isValidChallenge(c2))
        assertFalse(EnterpriseLogic.isValidChallenge("short"))
    }

    @Test fun buildStartUrlsIncludeCallbackAndChallenge() {
        val c = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        assertEquals(
            "https://ent.example.com/v1/auth/oauth/start?org=acme&desktopRedirect=backplane%3A%2F%2Fenterprise%2Fcallback&desktopChallenge=$c&idpId=$vm1",
            EnterpriseLogic.startUrl("https://ent.example.com", org = " Acme ", provider = "", idp = vm1, challenge = c),
        )
        assertEquals(
            "https://ent.example.com/v1/auth/oauth/start?org=acme&desktopRedirect=backplane%3A%2F%2Fenterprise%2Fcallback&desktopChallenge=abc&provider=oidc",
            EnterpriseLogic.startUrl("https://ent.example.com", org = "acme", provider = "oidc", idp = "", challenge = "abc"),
        )
        assertEquals(
            "https://ent.example.com/v1/signup/start?provider=google&intent=login&desktopRedirect=backplane%3A%2F%2Fenterprise%2Fcallback&desktopChallenge=abc",
            EnterpriseLogic.startUrl("https://ent.example.com", org = "", provider = "google", idp = "", challenge = "abc"),
        )
        assertEquals(
            "https://ent.example.com/v1/signup/start?provider=github&intent=login&desktopRedirect=backplane%3A%2F%2Fenterprise%2Fcallback&desktopChallenge=abc",
            EnterpriseLogic.startUrl("https://ent.example.com", org = "  ", provider = "", idp = "", challenge = "abc"),
        )
    }

    @Test fun pickProviderMatchesSharedContract() {
        val list = listOf(
            EnterpriseLogic.EnterpriseProvider("a", "saml", "SAML"),
            EnterpriseLogic.EnterpriseProvider("b", "google", "Google"),
        )
        assertEquals("b", EnterpriseLogic.pickProvider(list, "google"))
        assertEquals("a", EnterpriseLogic.pickProvider(list, "oidc"))
        assertEquals("a", EnterpriseLogic.pickProvider(list.take(1), ""))
        assertEquals("", EnterpriseLogic.pickProvider(emptyList(), "google"))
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

    @Test fun parseProvidersSocialAndProfile() {
        val providers = EnterpriseLogic.parseProviders("""[{"id":"p1","provider":"google","displayName":"Acme Google"},{"id":"p2","provider":"oidc","displayName":""}]""")
        assertEquals(2, providers.size)
        assertEquals(EnterpriseLogic.EnterpriseProvider("p1", "google", "Acme Google"), providers[0])
        assertEquals(EnterpriseLogic.EnterpriseProvider("p2", "oidc", "oidc"), providers[1])

        val social = EnterpriseLogic.parseSocialConfig("""{"enabled":true,"providers":["google","github"]}""")
        assertTrue(social.enabled)
        assertEquals(listOf("google", "github"), social.providers)

        val prof = EnterpriseLogic.parseProfile("""{"email":"alex@example.com","displayName":"Alex","tenantName":"Acme","tenantSlug":"acme","role":"member"}""")
        assertEquals(EnterpriseLogic.EnterpriseProfile("alex@example.com", "Alex", "Acme", "acme", "member"), prof)
    }

    @Test fun parseVmsAndCloudHubStates() {
        val raw = """[
            {"id":"0B0E4C2A-1111-4222-8333-444455556666","name":"workstation-1","state":"running","tunnelState":"connected_mtls","region":"us-east-2"},
            {"id":"$vm2","name":"CI Hub","state":"running","tunnelState":"connected","region":"eu-west-1"},
            {"id":"$vm3","name":"Waking Hub","state":"running","tunnelState":"waking","region":"us-east-2"},
            {"id":"$vm4","name":"Provisioning Hub","state":"provisioning","tunnelState":"waking","region":"us-east-2"},
            {"id":"$vm5","name":"Stopping Hub","state":"stopping","tunnelState":"stopped","region":"us-east-2"},
            {"id":"$vm6","name":"Sleeping Hub","state":"stopped","tunnelState":"stopped","region":"us-east-2"},
            {"id":"$vm7","name":"","state":"stopped","tunnelState":"stopped","region":"us-east-2"},
            {"id":"0b0e4c2a-1111-4222-8333-444455556667","name":"My Boat VM","state":"stopped","tunnelState":"stopped","region":"us-east-2"},
            {"id":"0b0e4c2a-1111-4222-8333-444455556668","name":"Gone","state":"terminated","tunnelState":"stopped","region":"us-east-2"},
            {"id":"../../etc","name":"Bad","state":"running","tunnelState":"connected_mtls"}
        ]"""
        val vms = EnterpriseLogic.parseVms(raw)
        assertEquals(8, vms.size)

        // Uppercase UUID normalized to lowercase
        assertEquals(vm1, vms[0].id)
        assertEquals("workstation-1", vms[0].label)
        assertEquals(EnterpriseLogic.CloudHubStatus.ONLINE, vms[0].status)
        assertTrue(vms[0].canConnect)
        assertFalse(vms[0].canWake)

        assertEquals(EnterpriseLogic.CloudHubStatus.ONLINE, vms[1].status)
        assertTrue(vms[1].canConnect)

        assertEquals(EnterpriseLogic.CloudHubStatus.STARTING, vms[2].status)
        assertTrue(vms[2].isTransitioning)
        assertFalse(vms[2].canConnect)
        assertFalse(vms[2].canWake)

        assertEquals(EnterpriseLogic.CloudHubStatus.STARTING, vms[3].status)
        assertTrue(vms[3].isTransitioning)

        assertEquals(EnterpriseLogic.CloudHubStatus.STOPPING, vms[4].status)
        assertTrue(vms[4].isTransitioning)
        assertFalse(vms[4].canWake)

        assertEquals(EnterpriseLogic.CloudHubStatus.STOPPED, vms[5].status)
        assertTrue(vms[5].canWake)
        assertFalse(vms[5].canConnect)

        // Empty name falls back to first 8 chars of UUID
        assertEquals("6b0e4c2a", vms[6].label)

        // A name is the person's own: shown as typed whatever words are in it (as on iOS, the desktop and the web)
        assertEquals("My Boat VM", vms[7].name)
        assertEquals("My Boat VM", vms[7].label)
    }

    @Test fun cloudHubLinkGrammarAndKeys() {
        assertEquals("https://ent.example.com/v1/relay/hub/$vm1", EnterpriseLogic.cloudHubBase("https://ent.example.com/", vm1.uppercase()))
        val link = EnterpriseLogic.cloudHubLink("https://ent.example.com/", vm1, "bpe_u_abc_def")
        assertEquals("https://ent.example.com/v1/relay/hub/$vm1/#token=bpe_u_abc_def", link)

        assertEquals(vm1, EnterpriseLogic.relayVmId("/v1/relay/hub/$vm1/ws"))
        assertEquals(vm1, EnterpriseLogic.relayVmId("/v1/relay/hub/$vm1"))
        assertNull(EnterpriseLogic.relayVmId("/ws"))
        assertNull(EnterpriseLogic.relayVmId("/v1/relay/hub/.."))

        assertEquals("/v1/relay/hub/$vm1", EnterpriseLogic.relayBasePath("/v1/relay/hub/$vm1/ws"))
        assertEquals("", EnterpriseLogic.relayBasePath("/ws"))

        assertEquals("ent.example.com~$vm1", EnterpriseLogic.hubKey("ent.example.com", -1, "/v1/relay/hub/$vm1/ws"))
        assertEquals("127.0.0.1:4100~$vm1", EnterpriseLogic.hubKey("127.0.0.1", 4100, "/v1/relay/hub/$vm1/ws"))
        assertEquals("100.64.0.7:3787", EnterpriseLogic.hubKey("100.64.0.7", 3787, "/ws"))

        assertEquals("bpe_u_abc_def", EnterpriseLogic.extractToken("token=bpe_u_abc_def", null))
        assertEquals("0123456789abcdef", EnterpriseLogic.extractToken(null, "foo=1&token=0123456789abcdef"))
        assertNull(EnterpriseLogic.extractToken(null, null))

        assertTrue(FileFetch.sameRoute("/v1/relay/hub/$vm1/s/abc/out.pdf", "/s/abc/out.pdf", "/v1/relay/hub/$vm1"))
        assertTrue(FileFetch.sameRoute("/s/abc/out.pdf", "/s/abc/out.pdf"))
        assertFalse(FileFetch.sameRoute("/v1/relay/hub/$vm2/s/abc/out.pdf", "/s/abc/out.pdf", "/v1/relay/hub/$vm1"))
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
