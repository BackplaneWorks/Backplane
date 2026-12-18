package dev.backplane.mobile

import java.net.URLDecoder

/** Pure deep-link target parsed from Android notification Intent extras or `backplane://` URIs. */
data class PushTarget(
    val thread: String = "",
    val ask: String = "",
    val sub: String = "",
    val room: String = "",
    val account: String = "",
    val settings: String = "",
    val link: String = "",
    val hub: String = "",
    val botId: String = "",
) {
    val isEmpty: Boolean
        get() = thread.isEmpty() && botId.isEmpty() && room.isEmpty() && account.isEmpty() && settings.isEmpty() && link.isEmpty()

    companion object {
        private val SCHEMES = listOf("backplane://", "bpgpui://", "backplane-gpui://")

        private fun pctDecode(s: String): String =
            runCatching { URLDecoder.decode(s.replace("+", "%2B"), "UTF-8") }.getOrDefault(s)

        fun parseUrl(raw: String?): PushTarget {
            val trimmed = raw?.trim().orEmpty()
            val scheme = SCHEMES.firstOrNull { trimmed.startsWith(it) } ?: return PushTarget()
            val rest = trimmed.removePrefix(scheme)
            val withoutFrag = rest.substringBefore('#')
            val path = withoutFrag.substringBefore('?')
            val query = withoutFrag.substringAfter('?', "")

            var thread = ""
            var ask = ""
            var sub = ""
            var room = ""
            var account = ""
            var settings = ""

            if (query.isNotEmpty()) {
                for (pair in query.split('&')) {
                    val eq = pair.indexOf('=')
                    if (eq <= 0) continue
                    val k = pair.substring(0, eq)
                    val v = pctDecode(pair.substring(eq + 1))
                    when (k) {
                        "ask" -> if (v.isNotEmpty()) ask = v
                        "sub" -> if (v.isNotEmpty()) sub = v
                        "thread" -> if (v.isNotEmpty()) thread = v
                        "room" -> if (v.isNotEmpty()) room = v
                    }
                }
            }

            fun seg(prefix: String): String =
                pctDecode(path.removePrefix(prefix).trimEnd('/'))

            when {
                path.startsWith("thread/") -> seg("thread/").takeIf { it.isNotEmpty() }?.let { thread = it }
                path.startsWith("room/") -> seg("room/").takeIf { it.isNotEmpty() }?.let { room = it }
                path.startsWith("account/") -> seg("account/").takeIf { it.isNotEmpty() }?.let { account = it }
                path.startsWith("settings/") -> seg("settings/").takeIf { it.isNotEmpty() }?.let { settings = it }
            }

            return PushTarget(
                thread = thread,
                ask = ask,
                sub = sub,
                room = room,
                account = account,
                settings = settings,
                link = trimmed,
            )
        }

        fun fromFields(
            thread: String? = null,
            ask: String? = null,
            sub: String? = null,
            room: String? = null,
            link: String? = null,
            url: String? = null,
            hub: String? = null,
            botId: String? = null,
        ): PushTarget {
            val cleanLink = link?.trim().orEmpty()
            val cleanUrl = url?.trim().orEmpty()
            val fromUrl = parseUrl(cleanUrl.ifEmpty { cleanLink })
            val finalThread = thread?.trim().orEmpty().ifEmpty { fromUrl.thread }
            val finalAsk = ask?.trim().orEmpty().ifEmpty { fromUrl.ask }
            val finalSub = sub?.trim().orEmpty().ifEmpty { fromUrl.sub }
            val finalRoom = room?.trim().orEmpty().ifEmpty { fromUrl.room }
            val finalAccount = fromUrl.account.ifEmpty {
                if (cleanLink.startsWith("account:")) cleanLink.removePrefix("account:").trim() else ""
            }
            return PushTarget(
                thread = finalThread,
                ask = finalAsk,
                sub = finalSub,
                room = finalRoom,
                account = finalAccount,
                settings = fromUrl.settings,
                link = cleanLink.ifEmpty { fromUrl.link },
                hub = hub?.trim().orEmpty(),
                botId = botId?.trim().orEmpty(),
            )
        }
    }
}
