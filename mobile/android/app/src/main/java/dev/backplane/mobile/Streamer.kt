package dev.backplane.mobile

internal data class StreamerChoice(val on: Boolean = false, val pending: Boolean = false) {
    fun choose(value: Boolean) = StreamerChoice(value, true)
    fun receive(value: Boolean) = if (pending) this else StreamerChoice(value)
    fun acknowledged(value: Boolean) = if (on == value) copy(pending = false) else this
}

internal object StreamerCommon {
    val hosts = setOf("desktop", "laptop", "server", "workstation", "computer", "home", "office", "mini", "macbook", "imac", "ubuntu", "debian", "fedora", "arch", "raspberrypi", "router", "nas", "localhost", "machine", "user")
    val locals = setOf("admin", "administrator", "root", "user", "info", "support", "help", "sales", "contact", "hello", "mail", "email", "team", "billing", "noreply", "no-reply", "postmaster", "webmaster", "hostmaster", "abuse", "security", "privacy", "accounts", "account", "service", "services", "office", "work", "home", "personal", "default", "claude", "codex", "build", "test", "demo", "guest", "member", "owner", "staff", "engineering", "design", "product", "hardware", "firmware", "software", "backplane", "system", "notifications", "alerts", "news", "updates", "feedback", "jobs", "careers", "press", "media", "legal", "finance", "orders", "order", "shop", "store", "github", "gitlab")
    val projects = setOf("backplane", "project", "projects", "group", "groups", "chats", "quick chats", "scratch", "default", "untitled", "pinned", "recent", "quiet", "active", "archived", "settled", "running", "snoozed", "needs you", "all projects", "documents", "desktop", "downloads", "repos", "workspace", "work", "code", "dev", "src", "home", "tmp", "temp", "test", "tests", "docs", "doc", "app", "web", "api", "lib", "bin", "out", "dist", "build", "hardware", "firmware", "software", "board", "boards", "mech", "extra", "mfg", "local", "share", "cache", "config", "settings", "main", "master", "personal", "private", "public", "shared", "common", "core", "notes", "tools", "scripts", "demo", "example", "examples", "sample", "samples", "template", "templates", "sandbox", "playground", "archive", "backup", "client", "clients", "server", "mobile", "android", "ios", "linux", "macos", "windows", "kicad", "solidcraft", "freecad", "altium", "claude", "codex", "user", "users", "admin", "root", "model", "models", "thread", "threads", "account", "accounts", "machine", "viewer", "files", "terminal", "browser", "plan", "review", "order")
    val groups = setOf("other", "misc", "general", "office", "team", "internal", "external", "cloud", "infra", "ops")
}

internal class StreamerMask(
    words: List<Pair<String, String>> = emptyList(),
    private val slots: Map<String, String> = emptyMap(),
    accounts: Set<String> = emptySet()
) {
    private companion object {
        val patterns = listOf(
        Regex("""(?i)(bp1:https?://[^\s]+):[^:\s]+:[^:\s]+""") to "$1:•••",
        Regex("""(?i)\b(?:backplane://|(?:https?|wss?)://(?=[^\s/]*@))[^\s]+""") to "•••",
        Regex("""(?i)(?!git@)(?<![a-z0-9])[\p{L}\p{N}_.+%'-]+@[\p{L}\p{N}_.-]+""") to "•••@•••",
        Regex("""(?i)\b(?:[a-z0-9_-]+\.)+ts\.net\b""") to "•••.ts.net",
        Regex("""(?i)(?:[a-z]:[\\/]users[\\/]|/(?:home|users)/)[^\s/\\]+""") to "~",
        Regex("""(?i)(?<![\w.])(?!(?:127\.|0\.|255\.255\.))(?<!ver )(?<!build )(?<!release )(?<!KiCad .)(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?(?![\d-])""") to "•.•.•.•",
        Regex("""(?i)(?<![\w:])(?!::1\b)(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?![\w:])""") to "•.•.•.•",
        Regex("""(?i)(\b(?:bearer|authorization:\s*basic|pairing code:?)\s+)[^\s]+""") to "$1•••",
        Regex("""(?i)(\b(?:api[_-]?key|token|invite|code|password|secret|signature|auth)\s*[:=]\s*["']?)(?!String\b|None\b|bool\b|fn\(|cfg\.pw\b|next_token\(|true$)[^"'\s,;&]+""") to "$1•••",
        Regex("""(?i)\b((?:api[_-]?key|code|token)=)true\b""") to "$1•••",
        Regex("""(?i)(?:sk-(?!learn\b)|gh[pousr]_|github_pat_|tskey-|AKIA|xox[baprs]-)[^\s]+""") to "•••",
        Regex("""(?i)\b(?:[a-f0-9]{32}|[a-f0-9]{48}|[a-f0-9]{64})\b""") to "•••",
        Regex("""(?i)\b[a-f0-9]{4,8}(?= · enter it)""") to "•••",
        Regex("""(?:\+?\d[\s()-]*){9,}\d""") to "•••",
        Regex("""\+\d(?:[ ()-]*\d){4,}(?=…|\.{3}|$)""") to "•••",
        Regex("""(?i)\b[\w-]+\.(?:local|lan|internal)\b""") to "machine"
        )
    }
    private val names = words.filter { it.first.isNotEmpty() }.sortedByDescending { it.first.length }.map { (word, label) ->
        Regex((if (word in accounts) "" else "(?i)") + """(?<![\p{L}\p{N}_])${Regex.escape(word)}(?![\p{L}\p{N}_])""") to label
    }
    fun shown(raw: String) = slots[raw.lowercase()] ?: (patterns + names).fold(raw) { text, (pattern, replacement) -> pattern.replace(text, replacement) }
}

internal fun streamed(text: String) = DataClient.display(text)

internal fun streamed(text: androidx.compose.ui.text.AnnotatedString): androidx.compose.ui.text.AnnotatedString {
    val shown = streamed(text.text)
    return if (shown == text.text) text else androidx.compose.ui.text.AnnotatedString(shown)
}
