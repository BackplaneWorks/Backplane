package dev.backplane.mobile

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONObject
import java.io.IOException
import java.util.concurrent.TimeUnit

// Backplane Enterprise sign-in (OIDC PKCE S256 via Custom Tabs + deep-link callback backplane://enterprise/callback,
// plus personal API token fallback), Cloud Hub discovery, wake + poll, and 1-tap connect over the Enterprise relay.
object EnterpriseAuth {
    private const val PENDING_TTL_MS = 10 * 60 * 1000L
    private const val POLL_INTERVAL_MS = 3_000L
    private const val MAX_POLLS = 30

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val http = OkHttpClient.Builder()
        .followRedirects(false)
        .followSslRedirects(false)
        .callTimeout(15, TimeUnit.SECONDS)
        .build()

    var signedIn by mutableStateOf(false); private set
    var baseUrl by mutableStateOf(EnterpriseLogic.DEFAULT_URL); private set
    var orgSlug by mutableStateOf(""); private set
    var orgName by mutableStateOf(""); private set
    var email by mutableStateOf(""); private set
    var displayName by mutableStateOf(""); private set
    var policyState by mutableStateOf(""); private set
    var seatTier by mutableStateOf(""); private set
    var pricingEnabled by mutableStateOf(false); private set
    var userId by mutableStateOf(""); private set
    var mayCreate by mutableStateOf(false); private set

    var providers by mutableStateOf<List<EnterpriseLogic.EnterpriseProvider>>(emptyList()); private set
    var socialProviders by mutableStateOf<List<String>>(listOf("google", "github")); private set
    var hubs by mutableStateOf<List<EnterpriseLogic.CloudHub>>(emptyList()); private set
    var hubsLoaded by mutableStateOf(false); private set
    var loadingHubs by mutableStateOf(false); private set
    var creatingHub by mutableStateOf(false); private set
    var wakingIds by mutableStateOf<Set<String>>(emptySet()); private set
    var autoConnectHubId by mutableStateOf<String?>(null); private set
    var signingIn by mutableStateOf(false); private set
    var busy by mutableStateOf(false); private set
    var error by mutableStateOf(""); private set

    private var pollJob: Job? = null
    private var initialized = false

    fun init(ctx: Context) {
        if (initialized) return
        initialized = true
        EnterpriseStore.init(ctx)
        val acct = EnterpriseStore.loadAccount()
        val tok = EnterpriseStore.loadToken()
        if (acct != null && tok != null) {
            baseUrl = acct.url
            orgSlug = acct.orgSlug
            orgName = acct.orgName
            email = acct.email
            displayName = acct.displayName
            policyState = acct.policyState
            seatTier = acct.seatTier
            pricingEnabled = acct.pricingEnabled
            userId = acct.userId
            mayCreate = acct.mayCreate
            signedIn = true
            scope.launch {
                refreshProfile()
                refreshHubs()
            }
        } else {
            val pending = EnterpriseStore.loadPending()
            if (pending != null && System.currentTimeMillis() - pending.atMs < PENDING_TTL_MS) {
                baseUrl = pending.url
                orgSlug = pending.orgSlug
                signingIn = true
            } else {
                EnterpriseStore.clearPending()
            }
        }
    }

    fun clearError() {
        error = ""
    }

    fun resetProviders() {
        providers = emptyList()
    }

    fun displayNameForKey(key: String): String? {
        if (!key.contains('~')) return null
        val vmId = key.substringAfter('~').lowercase()
        if (vmId.isEmpty()) return null
        hubs.firstOrNull { it.id == vmId }?.label?.takeIf { it.isNotEmpty() }?.let { return it }
        return EnterpriseStore.vmName(vmId)
    }

    fun hubKeyFor(vmId: String): String? =
        Pairing.key(EnterpriseLogic.cloudHubLink(baseUrl, vmId, "t"))

    fun startSso(ctx: Context, rawUrl: String, rawOrg: String) {
        val url = EnterpriseLogic.resolveUrl(rawUrl)
        if (url == null) { error = Msg.ios_enterprise_url_https; return }
        val org = EnterpriseLogic.normalizeOrgSlug(rawOrg)
        if (org == null) { error = Msg.mobile_enterprise_org_unknown; return }
        if (org.isEmpty()) {
            // No org specified: load available social providers (Google / GitHub)
            scope.launch { loadSocialConfig(url) }
            return
        }
        if (busy) return
        busy = true
        error = ""
        providers = emptyList()
        scope.launch {
            try {
                val (code, body) = get(url, "/v1/auth/providers?org=${java.net.URLEncoder.encode(org, "UTF-8")}", null)
                if (code == 0) {
                    error = Msg.mobile_enterprise_err_unreachable
                    return@launch
                }
                if (code == 429) {
                    error = Msg.ios_enterprise_too_many
                    return@launch
                }
                if (code !in 200..299) {
                    error = Msg.mobile_enterprise_org_unknown
                    return@launch
                }
                val list = EnterpriseLogic.parseProviders(body)
                if (list.isEmpty()) {
                    error = Msg.mobile_enterprise_org_unknown
                    return@launch
                }
                if (list.size == 1) {
                    launchOAuth(ctx, url, org, list[0].id)
                } else {
                    providers = list
                }
            } finally {
                if (isActive) busy = false
            }
        }
    }

    fun startProvider(ctx: Context, rawUrl: String, rawOrg: String, idpId: String) {
        val url = EnterpriseLogic.resolveUrl(rawUrl) ?: run { error = Msg.ios_enterprise_url_https; return }
        val org = EnterpriseLogic.normalizeOrgSlug(rawOrg) ?: run { error = Msg.mobile_enterprise_org_unknown; return }
        if (org.isEmpty()) { error = Msg.mobile_enterprise_org_unknown; return }
        launchOAuth(ctx, url, org, idpId)
    }

    fun startSocial(ctx: Context, rawUrl: String, rawOrg: String, provider: String) {
        val url = EnterpriseLogic.resolveUrl(rawUrl) ?: run { error = Msg.ios_enterprise_url_https; return }
        val org = EnterpriseLogic.normalizeOrgSlug(rawOrg) ?: run { error = Msg.mobile_enterprise_org_unknown; return }
        val verifier = EnterpriseLogic.generateCodeVerifier()
        val challenge = EnterpriseLogic.pkceChallenge(verifier)
        if (!EnterpriseStore.savePending(url, org, verifier, System.currentTimeMillis())) {
            error = Msg.ios_enterprise_token_unsaved
            return
        }
        baseUrl = url
        orgSlug = org
        error = ""
        signingIn = true
        val startUrl = EnterpriseLogic.buildSocialStartUrl(url, provider, org, challenge)
        launchBrowser(ctx, startUrl)
    }

    private fun launchOAuth(ctx: Context, base: String, org: String, idpId: String) {
        val verifier = EnterpriseLogic.generateCodeVerifier()
        val challenge = EnterpriseLogic.pkceChallenge(verifier)
        if (!EnterpriseStore.savePending(base, org, verifier, System.currentTimeMillis())) {
            error = Msg.ios_enterprise_token_unsaved
            return
        }
        baseUrl = base
        orgSlug = org
        error = ""
        signingIn = true
        val startUrl = EnterpriseLogic.buildOAuthStartUrl(base, org, idpId = idpId, challenge = challenge)
        launchBrowser(ctx, startUrl)
    }

    private fun launchBrowser(ctx: Context, url: String) {
        val uri = Uri.parse(url)
        val customTab = Intent(Intent.ACTION_VIEW, uri).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            putExtras(Bundle().apply { putBinder("android.support.customtabs.extra.SESSION", null) })
        }
        val opened = runCatching { ctx.startActivity(customTab) }.isSuccess ||
            runCatching { ctx.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess
        if (!opened) {
            EnterpriseStore.clearPending()
            signingIn = false
            error = Msg.mobile_enterprise_err_unreachable
        }
    }

    fun cancelSignIn() {
        EnterpriseStore.clearPending()
        signingIn = false
        error = Msg.mobile_enterprise_cancelled
    }

    fun handleCallback(uriString: String) {
        if (!EnterpriseLogic.isCallbackUri(uriString)) return
        when (val parsed = EnterpriseLogic.parseCallback(uriString)) {
            is EnterpriseLogic.CallbackResult.Error -> {
                EnterpriseStore.clearPending()
                signingIn = false
                error = Msg.mobile_enterprise_failed
            }
            EnterpriseLogic.CallbackResult.Missing -> {
                EnterpriseStore.clearPending()
                signingIn = false
                error = Msg.mobile_enterprise_failed
            }
            is EnterpriseLogic.CallbackResult.Code -> {
                val pending = EnterpriseStore.loadPending()
                if (pending == null || System.currentTimeMillis() - pending.atMs >= PENDING_TTL_MS) {
                    EnterpriseStore.clearPending()
                    signingIn = false
                    error = Msg.mobile_enterprise_failed
                    return
                }
                if (busy) return
                busy = true
                error = ""
                scope.launch {
                    try {
                        val deviceName = Build.MODEL.filter { it.code in 32..126 }.ifEmpty { "Android" }
                        val payload = JSONObject()
                            .put("code", parsed.code)
                            .put("codeVerifier", pending.verifier)
                            .put("deviceName", deviceName)
                            .toString()
                        val (code, body) = post(pending.url, "/v1/auth/desktop/token", null, payload)
                        when (code) {
                            200 -> {
                                val j = runCatching { JSONObject(body) }.getOrNull()
                                val token = j?.optString("token").orEmpty().trim()
                                val expiresAt = j?.optString("expiresAt").orEmpty()
                                if (token.isEmpty()) {
                                    error = Msg.mobile_enterprise_failed
                                    return@launch
                                }
                                if (!EnterpriseStore.saveToken(token)) {
                                    error = Msg.ios_enterprise_token_unsaved
                                    return@launch
                                }
                                EnterpriseStore.clearPending()
                                baseUrl = pending.url
                                orgSlug = pending.orgSlug
                                EnterpriseStore.saveAccount(pending.url, pending.orgSlug, orgName, email, displayName, expiresAt)
                                signedIn = true
                                signingIn = false
                                providers = emptyList()
                                refreshProfile()
                                refreshHubs()
                            }
                            401, 403 -> {
                                EnterpriseStore.clearPending()
                                error = Msg.mobile_enterprise_failed
                            }
                            429 -> error = Msg.ios_enterprise_too_many
                            0 -> error = Msg.mobile_enterprise_err_unreachable
                            else -> {
                                EnterpriseStore.clearPending()
                                error = "${Msg.ios_enterprise_server_answered} ($code)"
                            }
                        }
                    } finally {
                        if (isActive) {
                            signingIn = false
                            busy = false
                        }
                    }
                }
            }
        }
    }

    fun signInWithToken(rawUrl: String, rawToken: String) {
        val url = EnterpriseLogic.resolveUrl(rawUrl) ?: run { error = Msg.ios_enterprise_url_https; return }
        val tok = rawToken.trim()
        if (tok.isEmpty()) { error = Msg.ios_enterprise_token_enter; return }
        if (busy) return
        busy = true
        error = ""
        scope.launch {
            try {
                val (code, body) = get(url, "/v1/me", tok)
                when (code) {
                    200 -> {
                        if (!EnterpriseStore.saveToken(tok)) {
                            error = Msg.ios_enterprise_token_unsaved
                            return@launch
                        }
                        val prof = EnterpriseLogic.parseProfile(body)
                        baseUrl = url
                        email = prof?.email.orEmpty()
                        displayName = prof?.displayName.orEmpty()
                        orgName = prof?.orgName.orEmpty()
                        orgSlug = prof?.orgSlug.orEmpty()
                        policyState = prof?.policyState.orEmpty()
                        seatTier = prof?.seatTier.orEmpty()
                        pricingEnabled = prof?.pricingEnabled == true
                        userId = prof?.userId.orEmpty()
                        mayCreate = prof?.mayCreate == true
                        EnterpriseStore.saveAccount(url, orgSlug, orgName, email, displayName, "", policyState, seatTier, pricingEnabled, userId, mayCreate)
                        EnterpriseStore.clearPending()
                        signedIn = true
                        signingIn = false
                        providers = emptyList()
                        refreshHubs()
                    }
                    401, 403 -> error = Msg.ios_enterprise_token_refused
                    429 -> error = Msg.ios_enterprise_too_many
                    0 -> error = Msg.mobile_enterprise_err_unreachable
                    else -> error = "${Msg.ios_enterprise_server_answered} ($code)"
                }
            } finally {
                if (isActive) busy = false
            }
        }
    }

    suspend fun loadSocialConfig(rawUrl: String) {
        val url = EnterpriseLogic.resolveUrl(rawUrl) ?: return
        val (code, body) = get(url, "/v1/signup/config", null)
        if (code == 200) {
            val cfg = EnterpriseLogic.parseSocialConfig(body)
            if (cfg.providers.isNotEmpty()) {
                socialProviders = cfg.providers
            }
        }
    }

    suspend fun refreshProfile() {
        val tok = EnterpriseStore.loadToken() ?: return
        val (code, body) = get(baseUrl, "/v1/me", tok)
        when (code) {
            200 -> {
                val prof = EnterpriseLogic.parseProfile(body) ?: return
                email = prof.email
                displayName = prof.displayName
                if (prof.orgName.isNotEmpty()) orgName = prof.orgName
                if (prof.orgSlug.isNotEmpty()) orgSlug = prof.orgSlug
                policyState = prof.policyState
                seatTier = prof.seatTier
                pricingEnabled = prof.pricingEnabled
                userId = prof.userId
                mayCreate = prof.mayCreate
                EnterpriseStore.saveAccount(baseUrl, orgSlug, orgName, email, displayName, "", policyState, seatTier, pricingEnabled, userId, mayCreate)
            }
            401, 403 -> error = Msg.mobile_enterprise_expired
        }
    }

    fun refreshHubs() {
        val tok = EnterpriseStore.loadToken() ?: return
        if (loadingHubs) return
        if (hubs.isEmpty()) hubsLoaded = false
        loadingHubs = true
        scope.launch {
            try {
                val (code, body) = get(baseUrl, "/v1/vms", tok)
                when (code) {
                    200 -> {
                        val list = EnterpriseLogic.parseVms(body)
                        hubs = list
                        hubsLoaded = true
                        EnterpriseStore.putVmNames(list.associate { it.id to it.name })
                        if (error == Msg.mobile_enterprise_expired || error == Msg.mobile_enterprise_err_unreachable) {
                            error = ""
                        }
                        if (list.any { it.isTransitioning }) ensurePolling() else pollJob?.cancel()
                    }
                    401, 403 -> {
                        hubsLoaded = false
                        error = Msg.mobile_enterprise_expired
                    }
                    0 -> error = Msg.mobile_enterprise_err_unreachable
                    else -> error = "${Msg.ios_enterprise_server_answered} ($code)"
                }
            } finally {
                if (isActive) loadingHubs = false
            }
        }
    }

    fun clearAutoConnect() {
        autoConnectHubId = null
    }

    fun createHub(autoConnect: Boolean = true) {
        val tok = EnterpriseStore.loadToken() ?: return
        if (creatingHub) return
        creatingHub = true
        error = ""
        scope.launch {
            try {
                if (userId.isEmpty() || !mayCreate) refreshProfile()
                if (!mayCreate) {
                    error = Msg.cloud_onboard_err_admin
                    return@launch
                }
                val name = EnterpriseLogic.BASE_HUB_NAME
                val bodyObj = EnterpriseLogic.createBody(name, userId)
                if (bodyObj == null) {
                    error = Msg.cloud_onboard_err_create
                    return@launch
                }
                val (code, body) = post(baseUrl, "/v1/vms", tok, bodyObj.toString())
                if (code == 409) {
                    val (listCode, listBody) = get(baseUrl, "/v1/vms", tok)
                    if (listCode == 200) {
                        val after = EnterpriseLogic.parseVms(listBody)
                        hubs = after
                        hubsLoaded = true
                        EnterpriseStore.putVmNames(after.associate { it.id to it.name })
                    }
                    when (val res = EnterpriseLogic.resolveCreateConflict(name, userId, hubs)) {
                        is EnterpriseLogic.CreateConflictResolution.Adopt -> {
                            if (autoConnect) autoConnectHubId = res.value
                            val existing = hubs.firstOrNull { it.id == res.value }
                            if (existing != null && existing.canWake) wakeHub(res.value)
                            else ensurePolling()
                            return@launch
                        }
                        EnterpriseLogic.CreateConflictResolution.Fail -> {
                            error = Msg.cloud_onboard_err_create
                            return@launch
                        }
                    }
                }
                when (code) {
                    in 200..299 -> {
                        val created = runCatching { JSONObject(body) }.getOrNull()?.let { EnterpriseLogic.parseVm(it) }
                        if (created != null) {
                            hubs = listOf(created) + hubs.filterNot { it.id == created.id }
                            hubsLoaded = true
                            if (autoConnect) autoConnectHubId = created.id
                        }
                        ensurePolling()
                    }
                    401 -> error = Msg.mobile_enterprise_expired
                    402 -> error = Msg.cloud_onboard_err_quota
                    403 -> error = Msg.cloud_onboard_err_admin
                    429 -> error = Msg.ios_enterprise_too_many
                    0 -> error = Msg.mobile_enterprise_err_unreachable
                    else -> error = Msg.cloud_onboard_err_create
                }
            } finally {
                if (isActive) creatingHub = false
            }
        }
    }

    fun wakeAndOpen(vmId: String) {
        autoConnectHubId = vmId
        wakeHub(vmId)
    }

    fun wakeHub(vmId: String) {
        val tok = EnterpriseStore.loadToken() ?: return
        if (vmId in wakingIds) return
        wakingIds = wakingIds + vmId
        error = ""
        scope.launch {
            try {
                val (code, body) = post(baseUrl, "/v1/vms/$vmId/wake", tok, "{}")
                when (code) {
                    in 200..299 -> {
                        val updated = runCatching { JSONObject(body) }.getOrNull()?.let { EnterpriseLogic.parseVm(it) }
                        if (updated != null) {
                            hubs = hubs.map { if (it.id == vmId) updated else it }
                        }
                        ensurePolling()
                    }
                    401 -> error = Msg.mobile_enterprise_expired
                    403, 404 -> error = Msg.mobile_enterprise_err_notyours
                    429 -> error = Msg.ios_enterprise_too_many
                    0 -> error = Msg.mobile_enterprise_err_unreachable
                    else -> error = Msg.mobile_enterprise_err_wake
                }
            } finally {
                if (isActive) wakingIds = wakingIds - vmId
            }
        }
    }

    fun connectHub(hub: EnterpriseLogic.CloudHub): Boolean {
        val tok = EnterpriseStore.loadToken() ?: run { error = Msg.mobile_enterprise_expired; return false }
        if (hub.name.isNotEmpty()) EnterpriseStore.putVmNames(mapOf(hub.id to hub.name))
        val link = EnterpriseLogic.cloudHubLink(baseUrl, hub.id, tok)
        DataClient.connectEnterpriseHub(link)
        return true
    }

    fun signOut() {
        val tok = EnterpriseStore.loadToken()
        val url = baseUrl
        // Discard profile, discovery, creation and wake replies from the outgoing account.
        scope.coroutineContext.cancelChildren()
        busy = false
        loadingHubs = false
        pollJob = null
        DataClient.forgetEnterpriseHubs(url)
        EnterpriseStore.clear()
        signedIn = false
        signingIn = false
        baseUrl = EnterpriseLogic.DEFAULT_URL
        orgSlug = ""
        orgName = ""
        email = ""
        displayName = ""
        policyState = ""
        seatTier = ""
        pricingEnabled = false
        userId = ""
        mayCreate = false
        providers = emptyList()
        hubs = emptyList()
        hubsLoaded = false
        creatingHub = false
        wakingIds = emptySet()
        autoConnectHubId = null
        error = ""
        if (tok != null && url.isNotEmpty()) {
            scope.launch { post(url, "/v1/auth/logout", tok, "{}") }
        }
    }

    private fun ensurePolling() {
        if (pollJob?.isActive == true) return
        pollJob = scope.launch {
            for (i in 0 until MAX_POLLS) {
                delay(POLL_INTERVAL_MS)
                if (!isActive || !signedIn) return@launch
                val tok = EnterpriseStore.loadToken() ?: return@launch
                val (code, body) = get(baseUrl, "/v1/vms", tok)
                if (code == 200) {
                    val list = EnterpriseLogic.parseVms(body)
                    hubs = list
                    EnterpriseStore.putVmNames(list.associate { it.id to it.name })
                    if (list.none { it.isTransitioning }) return@launch
                } else if (code == 401 || code == 403) {
                    error = Msg.mobile_enterprise_expired
                    return@launch
                }
            }
        }
    }

    private suspend fun get(base: String, path: String, token: String?): Pair<Int, String> = withContext(Dispatchers.IO) {
        try {
            val rb = Request.Builder()
                .url(base.trimEnd('/') + path)
                .header("Accept", "application/json")
            if (!token.isNullOrEmpty()) rb.header("Authorization", "Bearer $token")
            http.newCall(rb.build()).execute().use { r -> r.code to (r.body?.string().orEmpty()) }
        } catch (_: CancellationException) {
            throw CancellationException()
        } catch (_: IOException) {
            0 to ""
        }
    }

    private suspend fun post(base: String, path: String, token: String?, jsonBody: String): Pair<Int, String> = withContext(Dispatchers.IO) {
        try {
            val rb = Request.Builder()
                .url(base.trimEnd('/') + path)
                .header("Accept", "application/json")
                .post(jsonBody.toRequestBody("application/json".toMediaType()))
            if (!token.isNullOrEmpty()) rb.header("Authorization", "Bearer $token")
            http.newCall(rb.build()).execute().use { r -> r.code to (r.body?.string().orEmpty()) }
        } catch (_: CancellationException) {
            throw CancellationException()
        } catch (_: IOException) {
            0 to ""
        }
    }
}
