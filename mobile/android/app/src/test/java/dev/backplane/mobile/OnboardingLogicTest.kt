package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class OnboardingLogicTest {
    private fun loadCases(): JSONObject {
        val candidates = listOf(
            File("../../../test/mobile/onboarding_cases.json"),
            File("../../test/mobile/onboarding_cases.json"),
            File("test/mobile/onboarding_cases.json"),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("onboarding_cases.json not found from ${File(".").absolutePath}")
        return JSONObject(file.readText())
    }

    private fun stepName(s: OnboardingLogic.Step): String = when (s) {
        OnboardingLogic.Step.WELCOME -> "welcome"
        OnboardingLogic.Step.CHOICE -> "choice"
        OnboardingLogic.Step.ENTERPRISE_SIGN_IN -> "enterpriseSignIn"
        OnboardingLogic.Step.LOCAL_SETUP -> "localSetup"
        OnboardingLogic.Step.READY -> "ready"
    }

    private fun modeName(m: OnboardingLogic.Mode): String = when (m) {
        OnboardingLogic.Mode.UNDECIDED -> "undecided"
        OnboardingLogic.Mode.ENTERPRISE -> "enterprise"
        OnboardingLogic.Mode.LOCAL -> "local"
    }

    private fun jsonList(arr: org.json.JSONArray): List<String> =
        (0 until arr.length()).map { arr.getString(it) }

    @Test fun sharedInitialCases() {
        val cases = loadCases().getJSONArray("initial")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val name = c.getString("name")
            val st = OnboardingLogic.initial(
                repair = c.getBoolean("repair"),
                adding = c.getBoolean("adding"),
                enterpriseSignedIn = c.getBoolean("enterpriseSignedIn"),
            )
            assertEquals("$name step", c.getString("expectStep"), stepName(st.step))
            assertEquals("$name mode", c.getString("expectMode"), modeName(st.mode))
            assertEquals("$name canGoBack", c.getBoolean("expectCanGoBack"), st.canGoBack)
            assertEquals("$name visibleSteps", jsonList(c.getJSONArray("expectVisibleSteps")), st.visibleSteps.map(::stepName))
            assertEquals("$name skippedSteps", jsonList(c.getJSONArray("expectSkippedSteps")), st.skippedSteps.map(::stepName))
        }
    }

    @Test fun sharedTransitionCases() {
        val cases = loadCases().getJSONArray("transitions")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val name = c.getString("name")
            val initObj = c.getJSONObject("initial")
            var st = OnboardingLogic.initial(
                repair = initObj.getBoolean("repair"),
                adding = initObj.getBoolean("adding"),
                enterpriseSignedIn = initObj.getBoolean("enterpriseSignedIn"),
            )
            val actions = c.getJSONArray("actions")
            for (j in 0 until actions.length()) {
                val a = actions.getJSONObject(j)
                st = when (a.getString("op")) {
                    "start" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
                    "chooseEnterprise" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
                    "chooseLocal" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseLocal)
                    "back" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.Back)
                    "enterpriseWaiting" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseWaiting)
                    "enterpriseCancelWait" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseCancelWait)
                    "enterpriseExpired" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseExpired)
                    "enterpriseSignedOut" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseSignedOut)
                    "switchToLocal" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.SwitchToLocal)
                    "localPaired" -> OnboardingLogic.reduce(st, OnboardingLogic.Action.LocalPaired(a.optString("hubName")))
                    "enterpriseSignedIn" -> OnboardingLogic.reduce(
                        st,
                        OnboardingLogic.Action.EnterpriseSignedIn(
                            orgName = a.optString("orgName"),
                            email = a.optString("email"),
                            policyState = a.optString("policyState"),
                            seatTier = a.optString("seatTier"),
                            pricingEnabled = a.optBoolean("pricingEnabled", false),
                        ),
                    )
                    else -> error("$name unknown op ${a.getString("op")}")
                }
            }
            assertEquals("$name step", c.getString("expectStep"), stepName(st.step))
            assertEquals("$name mode", c.getString("expectMode"), modeName(st.mode))
            assertEquals("$name canGoBack", c.getBoolean("expectCanGoBack"), st.canGoBack)
            assertEquals("$name visibleSteps", jsonList(c.getJSONArray("expectVisibleSteps")), st.visibleSteps.map(::stepName))
            assertEquals("$name skippedSteps", jsonList(c.getJSONArray("expectSkippedSteps")), st.skippedSteps.map(::stepName))
        }
    }

    @Test fun sharedOrgSummaryAndPricingAndPolicy() {
        val root = loadCases()
        val summaries = root.getJSONArray("orgSummary")
        for (i in 0 until summaries.length()) {
            val c = summaries.getJSONObject(i)
            val res = OnboardingLogic.orgSummary(c.getString("orgName"), c.getBoolean("hasCloudHub"))
            assertEquals(c.getString("expectKey"), res.key)
            assertEquals(c.getString("expectOrg"), res.org)
        }
        val pricing = root.getJSONArray("pricing")
        for (i in 0 until pricing.length()) {
            val c = pricing.getJSONObject(i)
            val got = OnboardingLogic.pricingKey(c.getString("seatTier"), c.getBoolean("pricingEnabled")) ?: ""
            assertEquals(c.getString("expectKey"), got)
        }
        val policies = root.getJSONArray("policyBlocking")
        for (i in 0 until policies.length()) {
            val c = policies.getJSONObject(i)
            assertEquals(c.getBoolean("expectBlocked"), OnboardingLogic.isPolicyBlocking(c.getString("policyState")))
        }
    }

    @Test fun stepProgressAndSignInStates() {
        var st = OnboardingLogic.initial(repair = false, adding = false, enterpriseSignedIn = false)
        assertNull(st.stepProgress)
        st = OnboardingLogic.reduce(st, OnboardingLogic.Action.Start)
        assertEquals(OnboardingLogic.StepProgress(1, 3), st.stepProgress)
        st = OnboardingLogic.reduce(st, OnboardingLogic.Action.ChooseEnterprise)
        assertEquals(OnboardingLogic.StepProgress(2, 3), st.stepProgress)
        st = OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseWaiting)
        assertTrue(st.signInStatus is OnboardingLogic.SignInStatus.Waiting)
        st = OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseCancelWait)
        assertTrue(st.signInStatus is OnboardingLogic.SignInStatus.Idle)
        st = OnboardingLogic.reduce(st, OnboardingLogic.Action.EnterpriseExpired)
        assertTrue(st.signInStatus is OnboardingLogic.SignInStatus.Expired)
        st = OnboardingLogic.reduce(
            st,
            OnboardingLogic.Action.EnterpriseSignedIn("Acme", "alex@acme.example", "active", "enterprise_full", true),
        )
        assertEquals(OnboardingLogic.StepProgress(3, 3), st.stepProgress)
        assertFalse(st.skippedSteps.isEmpty())
        assertTrue(OnboardingLogic.isExpiredError("Sign-in expired. Try again."))
        assertTrue(OnboardingLogic.isExpiredError("HTTP 401"))
        assertFalse(OnboardingLogic.isExpiredError("Cannot reach server"))
        assertTrue(OnboardingLogic.isUnreachableError("Cannot reach server. Check the address and try again."))
        assertFalse(OnboardingLogic.isUnreachableError("Invalid token"))
        val trunc = OnboardingLogic.middleTruncate("alexandra.k.engineering-lead@northwestern-precision-avionics.example.com", 40)
        assertEquals(40, trunc.length)
        assertTrue(trunc.contains("…"))
        assertTrue(trunc.startsWith("alexandra"))
        assertTrue(trunc.endsWith("example.com"))
    }

    @Test fun enterpriseProfileParsesPolicySeatAndPricing() {
        val full = EnterpriseLogic.parseProfile("""{"email":"a@acme.example","tenantName":"Acme","tenantSlug":"acme","policy":{"state":"active","seatTier":"enterprise_full","pricingEnabled":true}}""")
        assertEquals("active", full?.policyState)
        assertEquals("enterprise_full", full?.seatTier)
        assertEquals(true, full?.pricingEnabled)

        val revoked = EnterpriseLogic.parseProfile("""{"email":"b@acme.example","orgName":"Acme","policy_state":"revoked","seat_tier":"bot_only","pricing_enabled":false}""")
        assertEquals("revoked", revoked?.policyState)
        assertEquals("bot_only", revoked?.seatTier)
        assertEquals(false, revoked?.pricingEnabled)
        assertTrue(OnboardingLogic.isPolicyBlocking(revoked!!.policyState))
    }
}
