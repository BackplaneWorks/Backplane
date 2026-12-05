package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Pure project breadcrumb resolution for thread and swarm headers (local, remote, hub-qualified, section fallback, and non-projects). */
class ProjectBreadcrumbTest {
    private val projects = listOf(
        DProject(id = "p1", title = "Sensor", root = "/home/user/sensor", threadCount = 2, updatedAt = 1L, waiting = 0, key = "github.com/o/sensor"),
        DProject(id = "desk~p8", title = "Remote Board", root = "/home/user/remote", threadCount = 1, updatedAt = 2L, waiting = 0, key = "desk/p8"),
        DProject(id = "p2", title = "FromSection", root = "/home/user/sec", threadCount = 1, updatedAt = 3L, waiting = 0, key = ""),
    )
    private val sections = listOf(
        DSection(
            id = "active",
            kind = "projects",
            title = "Active",
            count = 2,
            fold = false,
            open = true,
            toggle = "",
            group = "",
            rename = false,
            rows = listOf(
                DSecRow.of(JSONObject("""{"id":"h|p2","key":"laptop/p2","title":"FromSection"}""")),
                DSecRow.of(JSONObject("""{"id":"h|p3","key":"laptop/p3","title":"SectionOnly"}""")),
            ),
        ),
    )

    @Test fun resolvesLocalRemoteQualifiedAndSectionFallbackProjects() {
        assertEquals(
            ProjectBreadcrumbTarget("github.com/o/sensor", "Sensor"),
            projectBreadcrumbTarget("p1", projects = projects, sections = sections, hasSections = true),
        )
        assertEquals(
            ProjectBreadcrumbTarget("github.com/o/sensor", "Sensor"),
            projectBreadcrumbTarget("h|p1", projects = projects, sections = sections, hasSections = true),
        )
        assertEquals(
            ProjectBreadcrumbTarget("desk/p8", "Remote Board"),
            projectBreadcrumbTarget("desk~p8", projects = projects, sections = sections, hasSections = true),
        )
        assertEquals(
            ProjectBreadcrumbTarget("laptop/p2", "FromSection"),
            projectBreadcrumbTarget("p2", projects = projects, sections = sections, hasSections = true),
        )
        assertEquals(
            ProjectBreadcrumbTarget("laptop/p3", "SectionOnly"),
            projectBreadcrumbTarget("p3", projects = projects, sections = sections, hasSections = true),
        )
        val row = projectBreadcrumbTarget("desk~p8", projects = projects, sections = sections, hasSections = true)!!.toSecRow()
        assertEquals("desk/p8", row.key)
        assertEquals("Remote Board", row.title)
    }

    @Test fun rejectsChatsScratchHistoryUnboundRemovedAndNoSections() {
        assertNull(projectBreadcrumbTarget("chats", projects = projects, sections = sections, hasSections = true))
        assertNull(projectBreadcrumbTarget("scratch", projects = projects, sections = sections, hasSections = true))
        assertNull(projectBreadcrumbTarget("p1", history = true, projects = projects, sections = sections, hasSections = true))
        assertNull(projectBreadcrumbTarget("", projects = projects, sections = sections, hasSections = true))
        assertNull(projectBreadcrumbTarget("removed", projects = projects, sections = sections, hasSections = true))
        assertNull(projectBreadcrumbTarget("p1", projects = projects, sections = sections, hasSections = false))
    }
}
