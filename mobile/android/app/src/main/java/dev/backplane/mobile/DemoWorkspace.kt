package dev.backplane.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Fill
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt

// Offline read-only demo workspace for App Access review and first-launch exploration.
// Self-contained: zero network calls, zero hub required, zero billing/upgrade links.

private enum class DemoTab { THREAD, BOARD, MODEL }

private data class DemoToolEntry(
    val id: String,
    val tool: String,
    val target: String,
    val summary: String,
    val detail: String,
)

private const val DEMO_PATHS = "boards/sensor-node · mech/enclosure.step"
private const val DEMO_TOOL_TAGS = "kicad_edit · drc · solidcraft"
private const val DEMO_STEP_FILE = "mech/enclosure.step"
private const val DEMO_LAYER_FCU = "F.Cu"
private const val DEMO_LAYER_BCU = "B.Cu"
private const val DEMO_LAYER_SILK = "F.SilkS"
private const val DEMO_LAYER_EDGE = "Edge.Cuts"

@Composable
internal fun DemoWorkspaceScreen(onExit: () -> Unit) {
    BackHandler(onBack = onExit)
    var tab by remember { mutableStateOf(DemoTab.THREAD) }
    var toolsExpanded by remember { mutableStateOf(true) }

    val tools = remember {
        listOf(
            DemoToolEntry(
                id = "kicad",
                tool = "kicad_edit",
                target = "boards/sensor-node/sensor-node.kicad_pcb",
                summary = Msg.native_demo_tools_kicad_summary,
                detail = "move(U2, x: 39.5, y: 22.0, rot: 0)\nplace(R3, 36.2, 20.5) · place(R4, 36.2, 23.5)\nroute(I2C_SDA, F.Cu, 0.18mm) · route(I2C_SCL, F.Cu, 0.18mm)",
            ),
            DemoToolEntry(
                id = "drc",
                tool = "kicad-cli pcb drc",
                target = "boards/sensor-node/sensor-node.kicad_pcb",
                summary = Msg.native_demo_tools_drc_summary,
                detail = "violations: 0 · unconnected: 0 · schematic_parity: ok",
            ),
            DemoToolEntry(
                id = "cad",
                tool = "solidcraft_execute",
                target = DEMO_STEP_FILE,
                summary = Msg.native_demo_tools_cad_summary,
                detail = "shell(52.0 x 34.0 x 14.0 mm, wall: 1.8 mm)\ncutout(usb_c, x: 0, y: 17.0, z: 5.2) · vents(bme280, 4 slots)",
            ),
        )
    }

    Column(Modifier.fillMaxSize().background(dcs.background).testTag("demo.workspace")) {
        // Header bar
        Row(
            Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            BrandMark(true)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    DText(Msg.native_demo_project_title, dcs.onSurface, 15, bold = true, lines = 1, modifier = Modifier.weight(1f, fill = false))
                    Spacer(Modifier.width(6.dp))
                    DMono(
                        Msg.native_demo_badge,
                        dcs.primary,
                        10,
                        bold = true,
                        modifier = Modifier
                            .background(dcs.primary.copy(alpha = 0.14f), RoundedCornerShape(6.dp))
                            .padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
                DText(Msg.native_demo_project_subtitle, dcs.onSurfaceVariant, 12, lines = 1)
            }
            Spacer(Modifier.width(8.dp))
            Box(
                Modifier
                    .clip(dShape)
                    .background(dcs.primary)
                    .clickable(onClick = onExit)
                    .padding(horizontal = 12.dp, vertical = 8.dp)
                    .testTag("demo.exit"),
            ) {
                DText(Msg.native_demo_exit, dcs.onPrimary, 12, bold = true, lines = 1)
            }
        }
        DLine()

        // Offline demo banner
        Row(
            Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(7.dp).background(dok, CircleShape))
            Spacer(Modifier.width(8.dp))
            DMono(Msg.native_demo_banner, dcs.onSurfaceVariant, 11, lines = 1)
        }
        DLine()

        // Tab strip
        Row(
            Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            DemoTabButton(Msg.native_demo_tab_thread, Icons.Filled.ChatBubbleOutline, tab == DemoTab.THREAD, Modifier.weight(1f).testTag("demo.tab.0")) { tab = DemoTab.THREAD }
            DemoTabButton(Msg.native_demo_tab_board, Icons.Filled.Memory, tab == DemoTab.BOARD, Modifier.weight(1f).testTag("demo.tab.1")) { tab = DemoTab.BOARD }
            DemoTabButton(Msg.native_demo_tab_model, Icons.Filled.ViewInAr, tab == DemoTab.MODEL, Modifier.weight(1f).testTag("demo.tab.2")) { tab = DemoTab.MODEL }
        }
        DLine()

        // Tab content
        Box(Modifier.weight(1f).fillMaxWidth()) {
            when (tab) {
                DemoTab.THREAD -> DemoThreadContent(
                    tools = tools,
                    toolsExpanded = toolsExpanded,
                    onToggleTools = { toolsExpanded = !toolsExpanded },
                    onOpenBoard = { tab = DemoTab.BOARD },
                    onOpenModel = { tab = DemoTab.MODEL },
                )
                DemoTab.BOARD -> DemoBoardPreview()
                DemoTab.MODEL -> DemoModelPreview()
            }
        }
    }
}

@Composable
private fun DemoTabButton(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    selected: Boolean,
    modifier: Modifier,
    onClick: () -> Unit,
) {
    Row(
        modifier
            .height(34.dp)
            .clip(dShape)
            .background(if (selected) dcs.primary else dcs.surfaceContainerHigh)
            .border(BorderStroke(1.dp, if (selected) dcs.primary else dcs.outlineVariant), dShape)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = if (selected) dcs.onPrimary else dcs.onSurfaceVariant, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(5.dp))
        DText(label, if (selected) dcs.onPrimary else dcs.onSurfaceVariant, 13, bold = selected, lines = 1)
    }
}

@Composable
private fun DemoThreadContent(
    tools: List<DemoToolEntry>,
    toolsExpanded: Boolean,
    onToggleTools: () -> Unit,
    onOpenBoard: () -> Unit,
    onOpenModel: () -> Unit,
) {
    Column(Modifier.fillMaxSize()) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                DText(Msg.native_demo_thread_title, dcs.onSurface, 17, bold = true)
                DMono(DEMO_PATHS, dcs.onSurfaceVariant, 11)
            }

            // User prompt bubble
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                Box(
                    Modifier
                        .widthIn(max = 320.dp)
                        .clip(dShapeCard)
                        .background(dcs.surfaceContainerHigh)
                        .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                        .padding(12.dp),
                ) {
                    DText(Msg.native_demo_thread_prompt, dcs.onSurface, 14)
                }
            }

            // Expandable tool drawer
            Column(
                Modifier
                    .fillMaxWidth()
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard),
            ) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clickable(onClick = onToggleTools)
                        .padding(horizontal = 12.dp, vertical = 10.dp)
                        .testTag("demo.tools.toggle"),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        if (toolsExpanded) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
                        null,
                        tint = dcs.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    Box(Modifier.size(7.dp).background(dok, CircleShape))
                    Spacer(Modifier.width(8.dp))
                    DMono(Msg.native_demo_tools_header, dcs.onSurface, 12, bold = true)
                    Spacer(Modifier.width(8.dp))
                    Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                        DMono(DEMO_TOOL_TAGS, dcs.onSurfaceVariant, 10, lines = 1)
                    }
                }

                if (toolsExpanded) {
                    DLine()
                    Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        tools.forEachIndexed { idx, item ->
                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Icon(Icons.Filled.CheckCircle, null, tint = dok, modifier = Modifier.size(13.dp))
                                    Spacer(Modifier.width(6.dp))
                                    DMono(item.tool, dcs.primary, 12, bold = true)
                                    Spacer(Modifier.width(8.dp))
                                    Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                                        DMono(item.target, dcs.onSurfaceVariant, 10, lines = 1)
                                    }
                                }
                                DText(item.summary, dcs.onSurface, 13)
                                Box(
                                    Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(dview)
                                        .padding(8.dp),
                                ) {
                                    DMono(item.detail, dcs.onSurfaceVariant, 11, lines = 4)
                                }
                            }
                            if (idx != tools.lastIndex) DLine()
                        }
                    }
                }
            }

            // Agent markdown reply
            Box(
                Modifier
                    .fillMaxWidth()
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .padding(12.dp),
            ) {
                MdText(Msg.native_demo_thread_reply)
            }

            // Quick open Board / 3D buttons
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                DemoQuickLink(Msg.native_demo_tab_board, Icons.Filled.Memory, Modifier.weight(1f), onOpenBoard)
                DemoQuickLink(Msg.native_demo_tab_model, Icons.Filled.ViewInAr, Modifier.weight(1f), onOpenModel)
            }
        }

        DLine()
        Row(
            Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Filled.Lock, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(14.dp))
            Spacer(Modifier.width(8.dp))
            DText(Msg.native_demo_readonly, dcs.onSurfaceVariant, 12)
        }
    }
}

@Composable
private fun DemoQuickLink(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    modifier: Modifier,
    onClick: () -> Unit,
) {
    Row(
        modifier
            .height(38.dp)
            .clip(dShape)
            .background(dcs.surfaceContainerHigh)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
            .clickable(onClick = onClick),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = dcs.primary, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(6.dp))
        DText(label, dcs.primary, 13, bold = true, lines = 1)
    }
}

// Interactive KiCad PCB board preview
@Composable
private fun DemoBoardPreview() {
    var showFCu by remember { mutableStateOf(true) }
    var showBCu by remember { mutableStateOf(true) }
    var showSilk by remember { mutableStateOf(true) }
    var showOutline by remember { mutableStateOf(true) }
    var scale by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }

    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier
                .fillMaxWidth()
                .background(dcs.surfaceVariant)
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            DemoLayerChip(DEMO_LAYER_FCU, Color(0xFFD9403D), showFCu) { showFCu = !showFCu }
            DemoLayerChip(DEMO_LAYER_BCU, Color(0xFF3D8FEB), showBCu) { showBCu = !showBCu }
            DemoLayerChip(DEMO_LAYER_SILK, Color(0xFFE6EBDC), showSilk) { showSilk = !showSilk }
            DemoLayerChip(DEMO_LAYER_EDGE, Color(0xFFEBC240), showOutline) { showOutline = !showOutline }

            Box(
                Modifier
                    .size(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(dcs.surfaceContainerHigh)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp))
                    .clickable { scale = min(2.4f, scale + 0.25f) },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Filled.ZoomIn, Msg.native_demo_zoom_in, tint = dcs.onSurface, modifier = Modifier.size(15.dp))
            }
            Box(
                Modifier
                    .size(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(dcs.surfaceContainerHigh)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp))
                    .clickable { scale = max(0.75f, scale - 0.25f) },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Filled.ZoomOut, Msg.native_demo_zoom_out, tint = dcs.onSurface, modifier = Modifier.size(15.dp))
            }
            Box(
                Modifier
                    .height(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(dcs.surfaceContainerHigh)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp))
                    .clickable { scale = 1f; pan = Offset.Zero }
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                DMono(Msg.native_demo_model_reset, dcs.onSurfaceVariant, 11)
            }
        }
        DLine()

        Canvas(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .background(Color(0xFF0D0F14))
                .pointerInput(Unit) {
                    detectDragGestures { change, dragAmount ->
                        change.consume()
                        pan = Offset(pan.x + dragAmount.x, pan.y + dragAmount.y)
                    }
                },
        ) {
            val pad = 24.dp.toPx()
            val fit = min((size.width - pad * 2f) / 52f, (size.height - pad * 2f) / 34f) * scale
            val bw = 52f * fit
            val bh = 34f * fit
            val ox = (size.width - bw) / 2f + pan.x
            val oy = (size.height - bh) / 2f + pan.y

            fun pt(x: Float, y: Float) = Offset(ox + x * fit, oy + y * fit)

            // Grid
            val step = 4f * fit
            if (step > 8f) {
                var gx = ox % step
                while (gx < size.width) {
                    drawLine(Color.White.copy(alpha = 0.05f), Offset(gx, 0f), Offset(gx, size.height), strokeWidth = 1f)
                    gx += step
                }
                var gy = oy % step
                while (gy < size.height) {
                    drawLine(Color.White.copy(alpha = 0.05f), Offset(0f, gy), Offset(size.width, gy), strokeWidth = 1f)
                    gy += step
                }
            }

            // Board solder mask
            drawRoundRect(
                color = Color(0xFF123624),
                topLeft = pt(0f, 0f),
                size = Size(bw, bh),
                cornerRadius = CornerRadius(2.2f * fit, 2.2f * fit),
            )

            // Mounting holes (M2.5)
            val holes = listOf(3.5f to 3.5f, 48.5f to 3.5f, 3.5f to 30.5f, 48.5f to 30.5f)
            for ((hx, hy) in holes) {
                drawCircle(Color(0xFFD6B557), radius = 2.1f * fit, center = pt(hx, hy))
                drawCircle(Color(0xFF0D0F14), radius = 1.25f * fit, center = pt(hx, hy))
            }

            // B.Cu traces
            if (showBCu) {
                val bTrace = Path().apply {
                    moveTo(pt(14.5f, 25.5f).x, pt(14.5f, 25.5f).y)
                    lineTo(pt(24.0f, 25.5f).x, pt(24.0f, 25.5f).y)
                    lineTo(pt(24.0f, 19.0f).x, pt(24.0f, 19.0f).y)
                    moveTo(pt(24.0f, 25.5f).x, pt(24.0f, 25.5f).y)
                    lineTo(pt(39.5f, 25.5f).x, pt(39.5f, 25.5f).y)
                    lineTo(pt(39.5f, 22.0f).x, pt(39.5f, 22.0f).y)
                }
                drawPath(bTrace, Color(0xFF3D8FEB).copy(alpha = 0.85f), style = Stroke(width = max(2f, 0.55f * fit), cap = StrokeCap.Round, join = StrokeJoin.Round))
            }

            // F.Cu traces & vias
            if (showFCu) {
                val fTrace = Path().apply {
                    moveTo(pt(7.5f, 16.0f).x, pt(7.5f, 16.0f).y)
                    lineTo(pt(15.0f, 16.0f).x, pt(15.0f, 16.0f).y)
                    moveTo(pt(7.5f, 18.0f).x, pt(7.5f, 18.0f).y)
                    lineTo(pt(15.0f, 18.0f).x, pt(15.0f, 18.0f).y)
                    moveTo(pt(7.5f, 20.0f).x, pt(7.5f, 20.0f).y)
                    lineTo(pt(11.0f, 20.0f).x, pt(11.0f, 20.0f).y)
                    lineTo(pt(11.0f, 25.5f).x, pt(11.0f, 25.5f).y)
                    moveTo(pt(31.0f, 19.5f).x, pt(31.0f, 19.5f).y)
                    lineTo(pt(36.2f, 19.5f).x, pt(36.2f, 19.5f).y)
                    lineTo(pt(39.5f, 20.8f).x, pt(39.5f, 20.8f).y)
                    moveTo(pt(31.0f, 21.5f).x, pt(31.0f, 21.5f).y)
                    lineTo(pt(36.2f, 21.5f).x, pt(36.2f, 21.5f).y)
                    lineTo(pt(39.5f, 22.8f).x, pt(39.5f, 22.8f).y)
                }
                drawPath(fTrace, Color(0xFFDB423D).copy(alpha = 0.9f), style = Stroke(width = max(1.8f, 0.42f * fit), cap = StrokeCap.Round, join = StrokeJoin.Round))

                val vias = listOf(14.5f to 25.5f, 24.0f to 19.0f, 39.5f to 25.5f, 34.0f to 16.0f)
                for ((vx, vy) in vias) {
                    drawCircle(Color(0xFFE0BD5C), radius = 0.65f * fit, center = pt(vx, vy))
                    drawCircle(Color(0xFF0D0F14), radius = 0.3f * fit, center = pt(vx, vy))
                }
            }

            // Packages & ENIG gold pads
            val gold = Color(0xFFE0BD5C)
            val pkg = Color(0xFF242933)
            // J1 USB-C
            drawRoundRect(Color(0xFF8F99A8), pt(0.5f, 12.5f), Size(7.5f * fit, 9.0f * fit), CornerRadius(0.7f * fit, 0.7f * fit))
            // U1 ESP32-S3-WROOM
            drawRoundRect(Color(0xFF75808F), pt(15.0f, 7.5f), Size(16.0f * fit, 15.0f * fit), CornerRadius(0.6f * fit, 0.6f * fit))
            drawRect(Color(0xFF1F242B), pt(15.0f, 7.5f), Size(16.0f * fit, 4.2f * fit))
            for (i in 0 until 7) {
                val py = 12.6f + i * 1.4f
                drawRect(gold, pt(14.3f, py), Size(1.0f * fit, 0.75f * fit))
                drawRect(gold, pt(30.7f, py), Size(1.0f * fit, 0.75f * fit))
            }
            // U2 BME280
            drawRoundRect(Color(0xFF9EA6B2), pt(38.0f, 19.5f), Size(4.2f * fit, 4.2f * fit), CornerRadius(0.4f * fit, 0.4f * fit))
            drawCircle(Color(0xFF1F242B), radius = 0.5f * fit, center = pt(40.1f, 21.6f))
            // U3 LDO
            drawRoundRect(pkg, pt(9.5f, 23.8f), Size(3.6f * fit, 3.2f * fit), CornerRadius(0.3f * fit, 0.3f * fit))
            drawRect(gold, pt(9.0f, 24.4f), Size(0.7f * fit, 2.0f * fit))
            drawRect(gold, pt(12.9f, 24.4f), Size(0.7f * fit, 2.0f * fit))
            // R3, R4, C1, C2
            val passives = listOf(35.3f to 18.8f, 35.3f to 21.0f, 13.8f to 27.5f, 38.8f to 16.6f)
            for ((px, py) in passives) {
                drawRect(pkg, pt(px, py), Size(1.8f * fit, 1.0f * fit))
                drawRect(gold, pt(px - 0.35f, py), Size(0.45f * fit, 1.0f * fit))
                drawRect(gold, pt(px + 1.7f, py), Size(0.45f * fit, 1.0f * fit))
            }

            // Silkscreen markers
            if (showSilk) {
                val silk = Color(0xFFEBF0E0)
                // Pin-1 orientation dots and component courtyard outlines
                drawCircle(silk, radius = 0.45f * fit, center = pt(15.6f, 21.8f))
                drawCircle(silk, radius = 0.35f * fit, center = pt(38.4f, 19.9f))
                drawRect(silk.copy(alpha = 0.5f), pt(14.5f, 7.0f), Size(17.0f * fit, 16.0f * fit), style = Stroke(width = max(1f, 0.16f * fit)))
                drawRect(silk.copy(alpha = 0.5f), pt(37.5f, 19.0f), Size(5.2f * fit, 5.2f * fit), style = Stroke(width = max(1f, 0.16f * fit)))
            }

            // Edge.Cuts
            if (showOutline) {
                drawRoundRect(
                    color = Color(0xFFEBC240),
                    topLeft = pt(0f, 0f),
                    size = Size(bw, bh),
                    cornerRadius = CornerRadius(2.2f * fit, 2.2f * fit),
                    style = Stroke(width = max(1.8f, 0.35f * fit)),
                )
            }
        }

        DLine()
        Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 14.dp, vertical = 10.dp)) {
            DMono(Msg.native_demo_board_meta, dcs.onSurface, 12, bold = true)
            Spacer(Modifier.height(2.dp))
            DText(Msg.native_demo_board_hint, dcs.onSurfaceVariant, 12)
        }
    }
}

@Composable
private fun DemoLayerChip(name: String, color: Color, active: Boolean, onClick: () -> Unit) {
    Row(
        Modifier
            .height(28.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(if (active) dcs.surfaceContainerHigh else dview)
            .border(BorderStroke(1.dp, if (active) color.copy(alpha = 0.65f) else dcs.outlineVariant), RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(7.dp).background(if (active) color else dfaint, CircleShape))
        Spacer(Modifier.width(5.dp))
        DMono(name, if (active) dcs.onSurface else dcs.onSurfaceVariant, 11, bold = active)
    }
}

// Interactive 3D STEP / SolidCraft enclosure preview
private data class DemoVec3(val x: Float, val y: Float, val z: Float)
private data class DemoBox3D(val min: DemoVec3, val max: DemoVec3, val r: Float, val g: Float, val b: Float, val a: Float)

private val DEMO_3D_BOXES = listOf(
    DemoBox3D(DemoVec3(-26f, -17f, -7f), DemoVec3(26f, 17f, 1.5f), 0.48f, 0.54f, 0.62f, 0.92f),
    DemoBox3D(DemoVec3(-25.2f, -16.2f, 1.5f), DemoVec3(25.2f, 16.2f, 7.0f), 0.58f, 0.64f, 0.72f, 0.34f),
    DemoBox3D(DemoVec3(-23.5f, -14.5f, -2.5f), DemoVec3(23.5f, 14.5f, -0.9f), 0.12f, 0.45f, 0.28f, 0.96f),
    DemoBox3D(DemoVec3(-9.5f, -7.5f, -0.9f), DemoVec3(6.5f, 7.5f, 2.3f), 0.76f, 0.80f, 0.85f, 0.98f),
    DemoBox3D(DemoVec3(-26.2f, -4.5f, -0.9f), DemoVec3(-18.5f, 4.5f, 2.3f), 0.68f, 0.72f, 0.77f, 0.98f),
    DemoBox3D(DemoVec3(13.5f, 2.0f, -0.9f), DemoVec3(18.0f, 6.5f, 0.9f), 0.85f, 0.72f, 0.35f, 0.98f),
)

private val DEMO_FACE_INDICES = listOf(
    intArrayOf(0, 1, 2, 3),
    intArrayOf(4, 5, 6, 7),
    intArrayOf(0, 1, 5, 4),
    intArrayOf(2, 3, 7, 6),
    intArrayOf(1, 2, 6, 5),
    intArrayOf(3, 0, 4, 7),
)

@Composable
private fun DemoModelPreview() {
    var yaw by remember { mutableFloatStateOf(-0.62f) }
    var pitch by remember { mutableFloatStateOf(0.48f) }
    var wireframe by remember { mutableStateOf(false) }

    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .height(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(if (!wireframe) dcs.primary else dcs.surfaceContainerHigh)
                    .clickable { wireframe = false }
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                DMono(Msg.native_demo_model_shaded, if (!wireframe) dcs.onPrimary else dcs.onSurfaceVariant, 11, bold = !wireframe)
            }
            Box(
                Modifier
                    .height(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(if (wireframe) dcs.primary else dcs.surfaceContainerHigh)
                    .clickable { wireframe = true }
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                DMono(Msg.native_demo_model_wireframe, if (wireframe) dcs.onPrimary else dcs.onSurfaceVariant, 11, bold = wireframe)
            }
            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                DMono(DEMO_STEP_FILE, dcs.onSurfaceVariant, 11, lines = 1)
            }
            Box(
                Modifier
                    .height(28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(dcs.surfaceContainerHigh)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp))
                    .clickable { yaw = -0.62f; pitch = 0.48f }
                    .padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                DMono(Msg.native_demo_model_reset, dcs.onSurfaceVariant, 11, lines = 1)
            }
        }
        DLine()

        Canvas(
            Modifier
                .weight(1f)
                .fillMaxWidth()
                .background(Color(0xFF0F1217))
                .pointerInput(Unit) {
                    detectDragGestures { change, dragAmount ->
                        change.consume()
                        yaw += dragAmount.x * 0.01f
                        pitch = (pitch + dragAmount.y * 0.01f).coerceIn(-1.2f, 1.2f)
                    }
                },
        ) {
            val scale = min(size.width, size.height) / 76f
            val cx = size.width / 2f
            val cy = size.height / 2f
            val cyaw = cos(yaw); val syaw = sin(yaw)
            val cpitch = cos(pitch); val spitch = sin(pitch)

            fun rotate(v: DemoVec3): DemoVec3 {
                val x1 = v.x * cyaw - v.y * syaw
                val y1 = v.x * syaw + v.y * cyaw
                val z1 = v.z
                val y2 = y1 * cpitch - z1 * spitch
                val z2 = y1 * spitch + z1 * cpitch
                return DemoVec3(x1, y2, z2)
            }

            fun project(v: DemoVec3): Offset {
                val persp = 1f / (1f - v.y / 240f)
                return Offset(cx + v.x * scale * persp, cy - v.z * scale * persp)
            }

            data class FaceDraw(val depth: Float, val pts: List<Offset>, val fill: Color, val stroke: Color)
            val faces = ArrayList<FaceDraw>(DEMO_3D_BOXES.size * 6)
            val lx = 0.45f; val ly = -0.55f; val lz = 0.70f

            for (box in DEMO_3D_BOXES) {
                val c = listOf(
                    DemoVec3(box.min.x, box.min.y, box.min.z),
                    DemoVec3(box.max.x, box.min.y, box.min.z),
                    DemoVec3(box.max.x, box.max.y, box.min.z),
                    DemoVec3(box.min.x, box.max.y, box.min.z),
                    DemoVec3(box.min.x, box.min.y, box.max.z),
                    DemoVec3(box.max.x, box.min.y, box.max.z),
                    DemoVec3(box.max.x, box.max.y, box.max.z),
                    DemoVec3(box.min.x, box.max.y, box.max.z),
                ).map(::rotate)

                for (idx in DEMO_FACE_INDICES) {
                    val p0 = c[idx[0]]; val p1 = c[idx[1]]; val p2 = c[idx[2]]; val p3 = c[idx[3]]
                    val depth = (p0.y + p1.y + p2.y + p3.y) / 4f
                    val ux = p1.x - p0.x; val uy = p1.y - p0.y; val uz = p1.z - p0.z
                    val vx = p2.x - p0.x; val vy = p2.y - p0.y; val vz = p2.z - p0.z
                    val nx = uy * vz - uz * vy
                    val ny = uz * vx - ux * vz
                    val nz = ux * vy - uy * vx
                    val nlen = max(1e-5f, sqrt(nx * nx + ny * ny + nz * nz))
                    val ndotl = abs((nx * lx + ny * ly + nz * lz) / nlen)
                    val shade = 0.48f + 0.52f * ndotl
                    val fill = Color(
                        red = min(1f, box.r * shade),
                        green = min(1f, box.g * shade),
                        blue = min(1f, box.b * shade),
                        alpha = if (wireframe) 0.06f else box.a,
                    )
                    val stroke = Color(
                        red = min(1f, box.r + 0.22f),
                        green = min(1f, box.g + 0.22f),
                        blue = min(1f, box.b + 0.22f),
                        alpha = if (wireframe) 0.92f else 0.45f,
                    )
                    faces.add(FaceDraw(depth, listOf(p0, p1, p2, p3).map(::project), fill, stroke))
                }
            }

            faces.sortByDescending { it.depth }
            for (f in faces) {
                val path = Path().apply {
                    moveTo(f.pts[0].x, f.pts[0].y)
                    lineTo(f.pts[1].x, f.pts[1].y)
                    lineTo(f.pts[2].x, f.pts[2].y)
                    lineTo(f.pts[3].x, f.pts[3].y)
                    close()
                }
                drawPath(path, f.fill, style = Fill)
                drawPath(path, f.stroke, style = Stroke(width = if (wireframe) 2.2f else 1.3f))
            }

            // Orientation axis triad in bottom-left
            val triad = Offset(34.dp.toPx(), size.height - 34.dp.toPx())
            val axisLen = 20.dp.toPx()
            val axes = listOf(
                DemoVec3(axisLen, 0f, 0f) to Color(0xFFEB5757),
                DemoVec3(0f, axisLen, 0f) to Color(0xFF57D17A),
                DemoVec3(0f, 0f, axisLen) to Color(0xFF5CA3FA),
            )
            for ((vec, col) in axes) {
                val r = rotate(vec)
                drawLine(col, triad, Offset(triad.x + r.x, triad.y - r.z), strokeWidth = 3f)
            }
        }

        DLine()
        Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 14.dp, vertical = 10.dp)) {
            DMono(Msg.native_demo_model_meta, dcs.onSurface, 12, bold = true)
            Spacer(Modifier.height(2.dp))
            DText(Msg.native_demo_model_hint, dcs.onSurfaceVariant, 12)
        }
    }
}
