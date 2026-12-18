package dev.backplane.mobile

internal data class StreamerChoice(val on: Boolean = false, val pending: Boolean = false) {
    fun choose(value: Boolean) = StreamerChoice(value, true)
    fun receive(value: Boolean) = if (pending) this else StreamerChoice(value)
    fun acknowledged(value: Boolean) = if (on == value) copy(pending = false) else this
}

internal class StreamerMask(words: List<Pair<String, String>> = emptyList()) {
    private companion object {
        val patterns = listOf(
        Regex("""(?i)\b(?:https?://(?=[^\s/]*(?:\.ts\.net|@|\.local|:\d+))|wss?://|backplane://)[^\s]+""") to "•••",
        Regex("""(?i)(?!git@)(?<![a-z0-9])[\p{L}\p{N}_.+%'-]+@[\p{L}\p{N}_.-]+""") to "•••@•••",
        Regex("""(?i)\b(?:[a-z0-9_-]+\.)+ts\.net\b(?::\d+)?""") to "•••.ts.net",
        Regex("""(?i)(?:[a-z]:[\\/]users[\\/]|/(?:home|users)/)[^\s/\\]+""") to "~",
        Regex("""(?i)(?<![\w~:/])(?:[a-z]:[\\/]|/(?!/)|\\\\)[^\s]+""") to "•••",
        Regex("""(?i)(?<![\w.])(?!(?:127\.|0\.|255\.255\.))(?<!ver )(?<!build )(?<!release )(?<!KiCad .)(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?(?![\d-])""") to "•.•.•.•",
        Regex("""(?i)(?<![\w:])(?!::1\b)(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?![\w:])""") to "•.•.•.•",
        Regex("""(?i)(\b(?:bearer|authorization:\s*basic|pairing code:?)\s+)[^\s]+""") to "$1•••",
        Regex("""(?i)(\b(?:api[_-]?key|token|invite|code|password|secret|signature|auth)\s*[:=]\s*["']?)(?!String\b|None\b|bool\b|fn\(|cfg\.pw\b|next_token\(|true$)[^"'\s,;&]+""") to "$1•••",
        Regex("""(?i)\b((?:api[_-]?key|code|token)=)true\b""") to "$1•••",
        Regex("""(?i)(?:bp1:|sk-(?!learn\b)|gh[pousr]_|github_pat_|tskey-|AKIA|xox[baprs]-)[^\s]+""") to "•••",
        Regex("""(?i)\b(?![a-f0-9]{40}\b)[a-z0-9_=+-]{32,}\b""") to "•••",
        Regex("""(?i)\b[a-f0-9]{4,8}(?= · enter it)""") to "•••",
        Regex("""(?:\+?\d[\s()-]*){9,}\d""") to "•••",
        Regex("""(?i)\b[\w-]+\.(?:local|lan|internal)\b""") to "machine"
        )
    }
    private val names = words.filter { it.first.isNotEmpty() }.sortedByDescending { it.first.length }.map { (word, label) ->
        Regex("""(?i)(?<![\p{L}\p{N}_])${Regex.escape(word)}(?![\p{L}\p{N}_])""") to label
    }
    fun shown(raw: String) = (patterns + names).fold(raw) { text, (pattern, replacement) -> pattern.replace(text, replacement) }
}
