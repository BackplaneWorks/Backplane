package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.net.URLDecoder
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

// Pure Kotlin Backplane Enterprise auth, Cloud Hub models, PKCE S256, and relay link grammar.
// Zero Android framework imports so EnterpriseLogicTest runs directly on the JVM.
object EnterpriseLogic {
    data class TeamOverview(
        val organization: String,
        val identity: String,
        val state: String,
        val message: String,
        val fetchedAt: Long,
        val members: List<Pair<String, String>>,
    ) {
        val canRefresh get() = state in setOf("ok", "offline", "error")
    }

    /** A hub can supply cached data offline or after a server error. A refusal at either level hides that level's data. */
    fun teamOverview(reply: JSONObject): TeamOverview {
        val state = reply.optString("state", "error")
        val allowed = setOf("ok", "offline", "error")
        val data = reply.optJSONObject("data")?.takeIf { state in allowed }
        val me = data?.optJSONObject("me")
        val group = data?.optJSONObject("members")
        val memberState = group?.optString("state") ?: "error"
        val items = group?.optJSONArray("items")?.takeIf { memberState in allowed }
        fun JSONObject?.field(key: String) = (this?.opt(key) as? String).orEmpty().trim()
        val rows = buildList {
            if (items != null) for (i in 0 until items.length()) {
                val member = items.optJSONObject(i) ?: continue
                val name = member.field("display_name").ifBlank { member.field("email") }
                if (name.isNotEmpty()) add(name to listOf(member.field("role"), member.field("status")).filter { it.isNotBlank() }.joinToString(" · "))
            }
        }
        val overall = if (state == "ok" || (group != null && memberState !in allowed)) memberState else state
        return TeamOverview(
            data?.optJSONObject("org").field("name").ifBlank { me.field("tenant_name") },
            listOf(me.field("email").ifBlank { me.field("display_name") }, me.field("role")).filter { it.isNotBlank() }.joinToString(" · "),
            overall,
            listOf(reply.field("message"), group.field("message")).filter { it.isNotBlank() }.distinct().joinToString(" · "),
            if (state == "ok") group?.optLong("fetched_at") ?: 0L else reply.optLong("fetched_at"),
            rows,
        )
    }

    const val DEFAULT_URL = "https://enterprise.backplaneworks.com"
    const val CALLBACK_URI = "backplane://enterprise/callback"
    const val RELAY_HUB_PREFIX = "/v1/relay/hub/"

    private val random = SecureRandom()
    private val b64UrlNoPad = Base64.getUrlEncoder().withoutPadding()
    private val challengeRegex = Regex("^[A-Za-z0-9_-]{43}$")
    private val orgSlugRegex = Regex("^[a-z0-9](?:[a-z0-9]|-(?!-)){0,61}[a-z0-9]$")
    private val uuidRegex = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
    private val vmIdRegex = Regex("^[A-Za-z0-9-]+$")
    private val tokenRegex = Regex("(?:^|&)token=([A-Za-z0-9._-]+)")

    /** Normalize and validate an Enterprise server URL. Allows https:// or loopback http:// (127.0.0.1, localhost, ::1), no path/query/fragment. */
    fun normalizeUrl(raw: String): String? {
        if (raw.any { it.code < 0x20 || it.code == 0x7f }) return null
        val trimmed = raw.trim().trimEnd('/')
        if (trimmed.isEmpty()) return null
        if (trimmed.any { it <= ' ' }) return null
        if (trimmed.contains('?') || trimmed.contains('#')) return null

        val lower = trimmed.lowercase()
        val (isHttp, rest) = when {
            lower.startsWith("https://") -> false to trimmed.substring(8)
            lower.startsWith("http://") -> true to trimmed.substring(7)
            else -> return null
        }
        val scheme = if (isHttp) "http" else "https"
        if (rest.contains('/')) return null
        val authority = rest
        if (authority.isEmpty() || authority.contains('@')) return null

        val host = if (authority.startsWith("[")) {
            val close = authority.indexOf(']')
            if (close <= 1) return null
            val after = authority.substring(close + 1)
            if (after.isNotEmpty() && !after.startsWith(":")) return null
            if (after.startsWith(":") && !portValid(after.substring(1))) return null
            authority.substring(1, close)
        } else {
            val colon = authority.indexOf(':')
            if (colon >= 0) {
                if (authority.indexOf(':', colon + 1) >= 0) return null
                if (!portValid(authority.substring(colon + 1))) return null
                authority.substring(0, colon)
            } else {
                authority
            }
        }
        if (host.isEmpty()) return null
        if (isHttp && host.lowercase() !in setOf("127.0.0.1", "localhost", "::1")) return null
        return "$scheme://$authority"
    }

    private fun portValid(port: String): Boolean {
        if (port.isEmpty() || port.length > 5 || !port.all { it.isDigit() }) return false
        val n = port.toIntOrNull() ?: return false
        return n in 1..65535
    }

    /** Empty input defaults to DEFAULT_URL; otherwise validates with normalizeUrl. */
    fun resolveUrl(raw: String): String? = if (raw.trim().isEmpty()) DEFAULT_URL else normalizeUrl(raw)

    /** Normalize an optional org slug: empty stays "", else 2..63 lowercase [a-z0-9-] with no leading/trailing/double dashes. */
    fun normalizeOrgSlug(raw: String): String? {
        val s = raw.trim().lowercase()
        if (s.isEmpty()) return ""
        return if (orgSlugRegex.matches(s)) s else null
    }

    /** Generate a 48-byte (64 base64url char) PKCE code verifier. */
    fun generateCodeVerifier(): String {
        val bytes = ByteArray(48)
        random.nextBytes(bytes)
        return b64UrlNoPad.encodeToString(bytes)
    }

    /** Compute RFC 7636 S256 PKCE code challenge (43 base64url chars, unpadded). */
    fun pkceChallenge(verifier: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(verifier.toByteArray(Charsets.US_ASCII))
        return b64UrlNoPad.encodeToString(digest)
    }

    fun isValidChallenge(challenge: String): Boolean = challengeRegex.matches(challenge)

    private fun pctEncode(value: String): String =
        URLEncoder.encode(value, "UTF-8").replace("+", "%20")

    private fun pctDecode(value: String): String =
        runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)

    fun startUrl(
        base: String,
        org: String = "",
        provider: String = "",
        idp: String = "",
        challenge: String,
    ): String {
        val b = base.trimEnd('/')
        val cleanOrg = org.trim().lowercase()
        return if (cleanOrg.isNotEmpty()) {
            val tail = when {
                idp.isNotBlank() -> "&idpId=${pctEncode(idp.trim())}"
                provider.isNotBlank() -> "&provider=${pctEncode(provider.trim())}"
                else -> ""
            }
            "$b/v1/auth/oauth/start?org=${pctEncode(cleanOrg)}&desktopRedirect=${pctEncode(CALLBACK_URI)}&desktopChallenge=${pctEncode(challenge)}$tail"
        } else {
            val p = if (provider.trim().lowercase() == "google") "google" else "github"
            "$b/v1/signup/start?provider=$p&intent=login&desktopRedirect=${pctEncode(CALLBACK_URI)}&desktopChallenge=${pctEncode(challenge)}"
        }
    }

    fun buildOAuthStartUrl(
        baseUrl: String,
        orgSlug: String,
        idpId: String? = null,
        provider: String? = null,
        challenge: String,
    ): String = startUrl(baseUrl, org = orgSlug, provider = provider.orEmpty(), idp = idpId.orEmpty(), challenge = challenge)

    fun buildSocialStartUrl(
        baseUrl: String,
        provider: String,
        orgSlug: String = "",
        challenge: String,
    ): String {
        val b = baseUrl.trimEnd('/')
        val cleanOrg = orgSlug.trim().lowercase()
        if (cleanOrg.isEmpty()) return startUrl(b, org = "", provider = provider, challenge = challenge)
        val p = if (provider.trim().lowercase() == "google") "google" else "github"
        return "$b/v1/signup/start?provider=$p&intent=login&orgSlug=${pctEncode(cleanOrg)}&desktopRedirect=${pctEncode(CALLBACK_URI)}&desktopChallenge=${pctEncode(challenge)}"
    }

    fun isCallbackUri(raw: String): Boolean {
        val s = raw.trim()
        val prefix = CALLBACK_URI
        if (s.length < prefix.length) return false
        if (!s.substring(0, prefix.length).equals(prefix, ignoreCase = true)) return false
        if (s.length == prefix.length) return true
        val next = s[prefix.length]
        return next == '?' || next == '#'
    }

    sealed class CallbackResult {
        data class Code(val code: String) : CallbackResult()
        data class Error(val error: String, val description: String = "") : CallbackResult()
        object Missing : CallbackResult()
    }

    fun parseCallback(raw: String): CallbackResult {
        val s = raw.trim()
        if (!isCallbackUri(s)) return CallbackResult.Missing
        val query = s.substringAfter('?', "").substringBefore('#')
        if (query.isEmpty()) return CallbackResult.Missing
        var code = ""
        var error = ""
        var description = ""
        for (pair in query.split('&')) {
            val eq = pair.indexOf('=')
            val k = if (eq < 0) pctDecode(pair) else pctDecode(pair.substring(0, eq))
            val v = if (eq < 0) "" else pctDecode(pair.substring(eq + 1))
            when (k) {
                "code" -> if (code.isEmpty()) code = v
                "error" -> if (error.isEmpty()) error = v
                "error_description" -> if (description.isEmpty()) description = v
            }
        }
        if (error.isNotEmpty()) return CallbackResult.Error(error, description)
        if (code.isNotEmpty()) return CallbackResult.Code(code)
        return CallbackResult.Missing
    }

    data class EnterpriseProvider(val id: String, val provider: String, val displayName: String)

    fun parseProviders(json: String): List<EnterpriseProvider> {
        val arr = runCatching { JSONArray(json) }.getOrNull() ?: return emptyList()
        val out = mutableListOf<EnterpriseProvider>()
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val id = o.optString("id").trim()
            val provider = o.optString("provider").trim()
            val displayName = o.optString("displayName").trim().ifEmpty { provider }
            if (id.isNotEmpty()) out += EnterpriseProvider(id, provider, displayName)
        }
        return out
    }

    fun pickProvider(list: List<EnterpriseProvider>, wantKind: String = ""): String {
        val w = wantKind.trim()
        if (w.isNotEmpty()) {
            list.firstOrNull { it.provider.equals(w, ignoreCase = true) }?.let { return it.id }
        }
        return list.firstOrNull()?.id ?: ""
    }

    data class SocialConfig(val enabled: Boolean, val providers: List<String>)

    fun parseSocialConfig(json: String): SocialConfig {
        val o = runCatching { JSONObject(json) }.getOrNull() ?: return SocialConfig(false, emptyList())
        val enabled = o.optBoolean("enabled", false)
        val arr = o.optJSONArray("providers")
        val list = if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { arr.optString(it).trim().takeIf(String::isNotEmpty) }
        return SocialConfig(enabled, list)
    }

    data class EnterpriseProfile(
        val email: String,
        val displayName: String,
        val orgName: String,
        val orgSlug: String,
        val role: String,
        val policyState: String = "",
        val seatTier: String = "",
        val pricingEnabled: Boolean = false,
        val userId: String = "",
        val mayCreate: Boolean = false,
    )

    fun parseProfile(json: String): EnterpriseProfile? {
        val o = runCatching { JSONObject(json) }.getOrNull() ?: return null
        val email = o.optString("email").trim()
        val displayName = o.optString("displayName").trim()
        val orgName = o.optString("tenantName").ifEmpty { o.optString("orgName") }.trim()
        val orgSlug = o.optString("tenantSlug").ifEmpty { o.optString("orgSlug") }.trim()
        val role = o.optString("role").trim()
        val policyObj = o.optJSONObject("policy")
        val policyState = o.optString("policyState")
            .ifEmpty { o.optString("policy_state") }
            .ifEmpty { policyObj?.optString("state").orEmpty() }
            .trim()
        val seatTier = o.optString("seatTier")
            .ifEmpty { o.optString("seat_tier") }
            .ifEmpty { policyObj?.optString("seatTier").orEmpty() }
            .ifEmpty { o.optString("plan") }
            .trim()
        val pricingEnabled = o.optBoolean("pricingEnabled", false) ||
            o.optBoolean("pricing_enabled", false) ||
            o.optBoolean("showPricing", false) ||
            (policyObj?.optBoolean("pricingEnabled", false) == true)
        val rawUid = o.optString("userId").ifEmpty { o.optString("user_id") }.trim().lowercase()
        val userId = if (uuidRegex.matches(rawUid)) rawUid else ""
        val permsArr = o.optJSONArray("permissions")
        val perms = if (permsArr == null) emptyList() else (0 until permsArr.length()).map { permsArr.optString(it) }
        val canCreate = mayCreate(perms)
        if (email.isEmpty() && orgName.isEmpty() && orgSlug.isEmpty() && policyState.isEmpty() && userId.isEmpty()) return null
        return EnterpriseProfile(email, displayName, orgName, orgSlug, role, policyState, seatTier, pricingEnabled, userId, canCreate)
    }

    enum class CloudHubStatus { ONLINE, STARTING, STOPPING, STOPPED }

    data class CloudHub(
        val id: String,
        val name: String,
        val state: String,
        val tunnelState: String,
        val region: String,
        val assignedUserId: String = "",
        val kind: String = "",
    ) {
        val label: String get() = name.ifEmpty { id.take(8) }
        val status: CloudHubStatus get() = hubStatus(state, tunnelState)
        val canConnect: Boolean get() = status == CloudHubStatus.ONLINE
        val canWake: Boolean get() = status == CloudHubStatus.STOPPED
        val isTransitioning: Boolean get() = status == CloudHubStatus.STARTING || status == CloudHubStatus.STOPPING
    }

    fun hubStatus(state: String, tunnelState: String): CloudHubStatus {
        val st = state.trim().lowercase()
        val ts = tunnelState.trim().lowercase()
        return when {
            st == "running" && ts.startsWith("connected") -> CloudHubStatus.ONLINE
            st == "stopping" -> CloudHubStatus.STOPPING
            st == "provisioning" || st == "running" || ts == "waking" -> CloudHubStatus.STARTING
            else -> CloudHubStatus.STOPPED
        }
    }

    /** A Cloud Hub's name as the person typed it on the Enterprise page: one line, at most 80 characters, whatever words are in it (iOS:
     *  EnterpriseLogic.swift `hub`; the desktop and the web show it as typed too). Empty: the label is the id's start. */
    fun hubName(name: String): String = name.filter { it != '\n' && it != '\r' && it != '\u2028' && it != '\u2029' && it != '\u000B' && it != '\u000C' && it != '\u0085' }.take(80)

    fun parseVm(o: JSONObject): CloudHub? {
        val rawId = o.optString("id").trim()
        if (!uuidRegex.matches(rawId)) return null
        val id = rawId.lowercase()
        val state = o.optString("state").trim().lowercase()
        if (state == "terminated") return null
        val name = hubName(o.optString("name"))
        val tunnelState = o.optString("tunnelState").trim().lowercase()
        val region = o.optString("region").trim()
        val assignedUserId = o.optString("assignedUserId").ifEmpty { o.optString("assigned_user_id") }.trim().lowercase()
        val kind = o.optString("kind").trim().lowercase()
        return CloudHub(id, name, state, tunnelState, region, assignedUserId, kind)
    }

    fun parseVms(json: String): List<CloudHub> {
        val trimmed = json.trim()
        val arr = when {
            trimmed.startsWith("[") -> runCatching { JSONArray(trimmed) }.getOrNull()
            trimmed.startsWith("{") -> runCatching { JSONObject(trimmed).optJSONArray("vms") }.getOrNull()
            else -> null
        } ?: return emptyList()
        val out = mutableListOf<CloudHub>()
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            parseVm(o)?.let { out += it }
        }
        return out
    }

    /** Base URL for an Enterprise-relayed Cloud Hub: `https://<ent>/v1/relay/hub/<vmId>`. */
    fun cloudHubBase(baseUrl: String, vmId: String): String =
        "${baseUrl.trimEnd('/')}${RELAY_HUB_PREFIX}${vmId.lowercase()}"

    /** Canonical link grammar for an Enterprise-relayed Cloud Hub. */
    fun cloudHubLink(baseUrl: String, vmId: String, token: String): String =
        "${cloudHubBase(baseUrl, vmId)}/#token=$token"

    /** Extract the VM ID when a URL path targets `/v1/relay/hub/<vmId>(/...)`, else null. */
    fun relayVmId(path: String?): String? {
        if (path.isNullOrEmpty() || !path.startsWith(RELAY_HUB_PREFIX)) return null
        val rest = path.substring(RELAY_HUB_PREFIX.length)
        val seg = rest.substringBefore('/')
        if (seg.isEmpty() || !vmIdRegex.matches(seg)) return null
        return seg
    }

    /** Path prefix `/v1/relay/hub/<vmId>` when `path` targets a Cloud Hub relay, else "". */
    fun relayBasePath(path: String?): String =
        relayVmId(path)?.let { "${RELAY_HUB_PREFIX}$it" } ?: ""

    /** Hub key: `<host[:port]>~<vmId>` for Cloud Hubs so multiple hubs on one Enterprise server stay distinct. */
    fun hubKey(host: String, port: Int, path: String?): String {
        val hostPort = if (port > 0) "$host:$port" else host
        val vmId = relayVmId(path)
        return if (vmId != null) "$hostPort~$vmId" else hostPort
    }

    /** Extract a device or Enterprise token from URL fragment or query (supports both hex and `bpe_u_...`). */
    fun extractToken(fragment: String?, query: String?): String? {
        for (part in listOf(fragment, query)) {
            if (part.isNullOrEmpty()) continue
            val m = tokenRegex.find(part)
            if (m != null) return m.groupValues[1]
        }
        return null
    }

    // ---- 60s Cloud Hub Onboarding Progress (shared contract with iOS/GPUI/Web) ----

    enum class CloudPhase(val id: String) {
        SIGNING_IN("signing_in"),
        CREATING("creating"),
        BOOTING("booting"),
        PAIRING("pairing"),
        READY("ready"),
    }

    sealed class CloudProgressAction(val kind: String, open val hubId: String = "") {
        object None : CloudProgressAction("none")
        object CreateHub : CloudProgressAction("create_hub")
        data class WakeAndOpen(override val hubId: String) : CloudProgressAction("wake_and_open", hubId)
        data class OpenWorkspace(override val hubId: String) : CloudProgressAction("open_workspace", hubId)
        object Retry : CloudProgressAction("retry")
    }

    data class CloudProgress(
        val phase: CloudPhase,
        val completed: List<CloudPhase>,
        val action: CloudProgressAction,
        val failed: Boolean,
    )

    const val BASE_HUB_NAME = "Cloud Hub"

    /** Pick a Cloud Hub name not already in `taken` (case-insensitive, trimmed): `"Cloud Hub"`, `"Cloud Hub 2"`, ... */
    fun freshName(taken: List<String>): String {
        val lower = taken.map { it.trim().lowercase() }.toSet()
        if (BASE_HUB_NAME.lowercase() !in lower) return BASE_HUB_NAME
        for (i in 2 until 1000) {
            val cand = "$BASE_HUB_NAME $i"
            if (cand.lowercase() !in lower) return cand
        }
        return "$BASE_HUB_NAME 1000"
    }

    /** Body for `POST /v1/vms`: always binds `assignedUserId` (UUID-validated) so a member's hub is never created unassigned. */
    fun createBody(name: String, userId: String): JSONObject? {
        val uid = userId.trim().lowercase()
        if (!uuidRegex.matches(uid)) return null
        val cleanName = name.trim().ifEmpty { BASE_HUB_NAME }
        return JSONObject().put("name", cleanName).put("assignedUserId", uid)
    }

    /** True when `/v1/me` permissions include `vm_manage` (or `vm:manage`, as older answers say). */
    fun mayCreate(permissions: List<String>): Boolean =
        permissions.any { it.trim() == "vm_manage" || it.trim() == "vm:manage" }

    sealed class CreateConflictResolution(val kind: String, open val value: String) {
        data class Adopt(override val value: String) : CreateConflictResolution("adopt", value)
        object Fail : CreateConflictResolution("fail", "")
    }

    /**
     * Resolves HTTP 409 on `POST /v1/vms` after re-fetching `GET /v1/vms`:
     * if a non-terminated Cloud Hub assigned to `meUserId` already has `triedName`, adopt it; otherwise fail (never POST a duplicate).
     */
    fun resolveCreateConflict(triedName: String, meUserId: String, afterHubs: List<CloudHub>): CreateConflictResolution {
        val want = triedName.trim().lowercase()
        val me = meUserId.trim().lowercase()
        if (me.isNotEmpty()) {
            afterHubs.firstOrNull {
                it.kind != "desktop" &&
                    it.state != "terminated" &&
                    it.name.trim().lowercase() == want &&
                    it.assignedUserId.trim().lowercase() == me
            }?.let { return CreateConflictResolution.Adopt(it.id) }
        }
        return CreateConflictResolution.Fail
    }

    fun cloudProgress(
        signedIn: Boolean,
        signingIn: Boolean,
        hubsLoaded: Boolean,
        hubs: List<CloudHub>,
        creating: Boolean = false,
        waking: Boolean = false,
        pairing: Boolean = false,
        connected: Boolean = false,
        error: String = "",
        mayCreate: Boolean = true,
    ): CloudProgress {
        val hasErr = error.trim().isNotEmpty()
        if (!signedIn) {
            return CloudProgress(CloudPhase.SIGNING_IN, emptyList(), if (hasErr) CloudProgressAction.Retry else CloudProgressAction.None, hasErr)
        }
        if (connected) {
            return CloudProgress(CloudPhase.READY, CloudPhase.values().toList(), CloudProgressAction.None, false)
        }
        if (pairing) {
            return CloudProgress(
                CloudPhase.PAIRING,
                listOf(CloudPhase.SIGNING_IN, CloudPhase.CREATING, CloudPhase.BOOTING),
                if (hasErr) CloudProgressAction.Retry else CloudProgressAction.None,
                hasErr,
            )
        }
        hubs.firstOrNull { it.canConnect }?.let { online ->
            return CloudProgress(
                CloudPhase.READY,
                listOf(CloudPhase.SIGNING_IN, CloudPhase.CREATING, CloudPhase.BOOTING, CloudPhase.PAIRING),
                if (hasErr) CloudProgressAction.Retry else CloudProgressAction.OpenWorkspace(online.id),
                hasErr,
            )
        }
        if (creating || (!hubsLoaded && !hasErr)) {
            return CloudProgress(
                CloudPhase.CREATING,
                listOf(CloudPhase.SIGNING_IN),
                if (hasErr) CloudProgressAction.Retry else CloudProgressAction.None,
                hasErr,
            )
        }
        if (waking || hubs.any { it.status == CloudHubStatus.STARTING || it.status == CloudHubStatus.STOPPING }) {
            return CloudProgress(
                CloudPhase.BOOTING,
                listOf(CloudPhase.SIGNING_IN, CloudPhase.CREATING),
                if (hasErr) CloudProgressAction.Retry else CloudProgressAction.None,
                hasErr,
            )
        }
        hubs.firstOrNull { it.canWake }?.let { stopped ->
            return CloudProgress(
                CloudPhase.BOOTING,
                listOf(CloudPhase.SIGNING_IN, CloudPhase.CREATING),
                if (hasErr) CloudProgressAction.Retry else CloudProgressAction.WakeAndOpen(stopped.id),
                hasErr,
            )
        }
        if (!mayCreate) {
            return CloudProgress(
                CloudPhase.CREATING,
                listOf(CloudPhase.SIGNING_IN),
                CloudProgressAction.None,
                true,
            )
        }
        return CloudProgress(
            CloudPhase.CREATING,
            listOf(CloudPhase.SIGNING_IN),
            if (hasErr) CloudProgressAction.Retry else CloudProgressAction.CreateHub,
            hasErr,
        )
    }
}
