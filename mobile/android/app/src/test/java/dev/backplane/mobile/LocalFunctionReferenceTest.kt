package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/** Issue #3948: the schematic's tap handler went down as `::openSheet`, a local function of the screen. */
class LocalFunctionReferenceTest {
    private fun reference(rows: List<String>): (String) -> String? {
        fun open(id: String) = rows.firstOrNull { it == id }
        return ::open
    }
    private fun lambda(rows: List<String>): (String) -> String? {
        fun open(id: String) = rows.firstOrNull { it == id }
        return { id -> open(id) }
    }

    /** Why: Compose takes an equal argument for an unchanged one, and keeps the old one with what it captured. */
    @Test fun referencesToOneLocalFunctionAreEqualWhateverTheyCaptured() {
        val before = reference(emptyList()); val after = reference(listOf("sub"))
        assertEquals(before, after)
        assertEquals(null, before("sub")); assertEquals("sub", after("sub"))
        assertNotEquals(lambda(emptyList()), lambda(listOf("sub")))
    }

    /** A function declared in a composable, handed on by reference, goes stale: it is handed on as a lambda. */
    @Test fun noComposableHandsOnALocalFunctionByReference() {
        val found = File("src/main/java").walk().filter { it.extension == "kt" }.flatMap { f -> stale(f.readText()).map { "${f.name}: ::$it" } }.toList()
        assertTrue("hand these on as lambdas: $found", found.isEmpty())
    }

    @Test fun theScanSeesAComposablesOwnFunctionOnly() {
        assertEquals(listOf("open"), stale("@Composable\nfun Screen() {\n    val a = 1\n    fun open(id: String) { use(a, id) }\n    Page(::open)\n}\n"))
        assertEquals(emptyList<String>(), stale("@Composable\nfun Screen() {\n    fun turn(v: Int) = -v\n    val at = list.map(::turn)\n}\n"))
        assertEquals(emptyList<String>(), stale("fun parse() {\n    fun row(s: String) = s\n    list.map(::row)\n}\n"))
        assertEquals(emptyList<String>(), stale("@Composable\nfun Screen() {\n    fun open(id: String) { use(id) }\n    Page { id -> open(id) }\n}\n"))
    }

    /** The functions declared inside a top-level composable of this source that it also hands on as `::name`; one a call like `.map(::name)` uses at once is fine. */
    private fun stale(text: String): List<String> {
        val source = text.lines().joinToString("\n") { it.substringBefore("// ") }
        return Regex("""^@Composable\n(?:@.*\n)*.*\bfun [\s\S]*?^\}""", RegexOption.MULTILINE).findAll(source).flatMap { m ->
            Regex("""^\s+(?:suspend )?fun (\w+)\(""", RegexOption.MULTILINE).findAll(m.value).map { it.groupValues[1] }
                .filter { Regex("""(?<![\w>)]|\.\w{1,20}\(\s{0,20})::$it\b""").containsMatchIn(m.value) }
        }.toList()
    }
}
