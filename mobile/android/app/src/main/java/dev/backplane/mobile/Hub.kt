package dev.backplane.mobile

import android.net.Uri

// A pairing link as the desktop shows it (http://host:3787/#token=abc)
// becomes the hub's socket address (ws://host:3787/ws?token=abc).
object Pairing {
    /** routes: every address to try it at, the link's own first (HubList.routes) */
    data class Invitation(val origin: String, val secret: String, val routes: List<String> = emptyList())
    fun invitation(text: String): Invitation? {
        var raw = text.trim()
        if ((raw.startsWith("backplane://") || raw.startsWith(BuildConfig.URL_SCHEME + "://"))) raw = Uri.parse(raw).getQueryParameter("url") ?: return null
        val u = Uri.parse(raw)
        if (u.scheme !in setOf("http", "https") || u.host.isNullOrEmpty() || u.userInfo != null) return null
        val f = Uri.parse("https://pair/?" + (u.encodedFragment ?: ""))
        val secret = f.getQueryParameter("invite") ?: f.getQueryParameter("code") ?: return null
        if (!Regex("(?:[a-f0-9]{32}|[A-Z2-9]{8})").matches(secret)) return null
        val origin = u.buildUpon().path("").clearQuery().fragment(null).build().toString().trimEnd('/')
        return Invitation(origin, secret, (listOf(origin) + HubList.routes(raw)).distinct())
    }
    fun malformedInvitation(text: String): Boolean {
        var raw = text.trim()
        if ((raw.startsWith("backplane://") || raw.startsWith(BuildConfig.URL_SCHEME + "://"))) raw = Uri.parse(raw).getQueryParameter("url") ?: return false
        val fields = Uri.parse("https://pair/?" + (Uri.parse(raw).encodedFragment ?: ""))
        return fields.queryParameterNames.any { it == "invite" || it == "code" }
    }
    /** A short code on its own: it names no hub, and must not be taken for an address. */
    fun bareCode(text: String): Boolean = Regex("[A-Z2-9]{4}[- ]?[A-Z2-9]{4}").matches(text.trim())
    fun codeLink(address: String, code: String): String? {
        val compact = code.replace(" ", "").replace("-", "").uppercase()
        if (!Regex("[A-Z2-9]{8}").matches(compact)) return null
        // string rules (HubList.origin: http(s), a host, no user info), so PairingLinkTest runs it on the JVM; the "=" stays as it is
        // (Uri.Builder's fragment() would write %3D, and invitation() would find no code)
        val o = HubList.origin(if (address.contains("://")) address.trim() else "http://" + address.trim()) ?: return null
        if (o.substringAfter("://").substringBefore(':').isEmpty()) return null
        return "$o/pair#code=$compact"
    }
    fun message(error: String): String = when(error) {
        "wrong_code" -> "That code is not correct. Check it and try again."
        "expired_code" -> "This invitation expired. Create another in Settings → Devices."
        "used_code" -> "This invitation has already been used. Create a new one."
        "revoked_code" -> "This invitation was revoked. Create a new one in Settings → Devices."
        "rate_limited" -> "Too many attempts. Wait a minute and try again."
        "pairing_required" -> "Re-pair this device with a new invitation."
        else -> "Hub unreachable. Check its address, LAN or tailnet connection."
    }
    /** The invitation tried at each address in turn: one that cannot be reached gives way to the next; the first hub that answers decides
     *  (a refusal is final: the next address is the same hub, and every guess counts against its limit). The link kept names the address that answered. */
    suspend fun exchange(invite: Invitation, at: List<String> = listOf(invite.origin)): String {
        var last: Exception = IllegalArgumentException(message("hub_unreachable"))
        for (origin in at.ifEmpty { listOf(invite.origin) }) {
            try { return exchangeAt(invite, origin) } catch (e: java.io.IOException) { last = IllegalArgumentException(message("hub_unreachable")) }
        }
        throw last
    }
    private suspend fun exchangeAt(invite: Invitation, origin: String): String = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
        val r = okhttp3.Request.Builder().url(origin + "/auth/enroll")
            .post(okhttp3.RequestBody.create(null, ByteArray(0))).header("Authorization", "Bearer " + invite.secret)
            .header("X-Backplane-Client", "native").header("X-Backplane-Name", android.os.Build.MODEL.filter { it.code in 32..126 }).build()
        val client = okhttp3.OkHttpClient.Builder().followRedirects(false).followSslRedirects(false).callTimeout(8, java.util.concurrent.TimeUnit.SECONDS).build()
        client.newCall(r).execute().use { response ->
            val json = org.json.JSONObject(response.body?.string() ?: "{}")
            val token = json.optString("token")
            if (!response.isSuccessful || !Regex("[a-f0-9]{32}").matches(token)) throw IllegalArgumentException(message(json.optString("error")))
            origin + "/#token=" + token
        }
    }
    fun basePath(link: String): String {
        val u = Uri.parse(socket(link) ?: return "")
        return EnterpriseLogic.relayBasePath(u.path)
    }

    fun isRelayHub(link: String): Boolean = basePath(link).isNotEmpty()

    fun socket(link: String): String? {
        var s = link.trim()
        if (s.isEmpty()) return null
        if ((s.startsWith("backplane://") || s.startsWith(BuildConfig.URL_SCHEME + "://"))) s = Uri.parse(s).getQueryParameter("url") ?: return null
        if (!s.contains("://")) s = "http://$s"
        val u = Uri.parse(s)
        val host = u.host ?: return null
        val token = EnterpriseLogic.extractToken(u.fragment, u.query)
        val scheme = if (u.scheme == "https" || u.scheme == "wss") "wss" else "ws"
        val port = if (u.port > 0) ":${u.port}" else ""
        val basePath = EnterpriseLogic.relayBasePath(u.path)
        return "$scheme://$host$port$basePath/ws" + (token?.let { "?token=$it" } ?: "")
    }

    // an HTTP address on the hub (its token along, unless token is false)
    fun http(link: String, path: String, query: String = "", token: Boolean = true): String? {
        val w = Uri.parse(socket(link) ?: return null)
        val scheme = if (w.scheme == "wss") "https" else "http"
        val port = if (w.port > 0) ":${w.port}" else ""
        val basePath = EnterpriseLogic.relayBasePath(w.path)
        val q = listOfNotNull(if (token) w.getQueryParameter("token")?.let { "token=$it" } else null, query.ifEmpty { null })
        return "$scheme://${w.host}$port$basePath$path" + (if (q.isEmpty()) "" else "?" + q.joinToString("&"))
    }

    fun token(link: String): String? = socket(link)?.let { Uri.parse(it).getQueryParameter("token") }

    // the hub's key: host:port (or host:port~vmId for a Cloud Hub), the same for every link to it
    fun key(link: String): String? {
        val u = Uri.parse(socket(link) ?: return null)
        val host = u.host ?: return null
        return EnterpriseLogic.hubKey(host, u.port, u.path)
    }
}
