package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import kotlinx.coroutines.delay

// Reference words (`@bot >thread %project #room &model ~machine $skill`) drawn as pills (docs/PHONE-DATA.md, Pills): in a sent message (LinkText) and
// in the composer's text (ComposerField). Every kind looks the same.
// The characters stay in the text, so the layout, the selection and what is copied are the text's own: a pill is the word's colours and a
// rounded box drawn behind it from the text's layout, one box for each line the word is on. Which words, and how the caret treats one:
// SkillPills.kt.

/** A pill's colours: the sigil, the name, the box's fill and its line (dashed for a `$word` that names no skill). */
internal data class PillLook(val sigil: Color, val name: Color, val tint: Color, val line: Color, val dashed: Boolean)
/** Every kind: the accent's tint and a hairline of it. A `missing` skill: dim, no fill, a dashed line. */
@Composable
internal fun pillLook(missing: Boolean): PillLook =
    if (missing) PillLook(dcs.onSurfaceVariant, dcs.onSurfaceVariant, Color.Transparent, dcs.outline, true)
    else PillLook(dcs.primary, dcs.onSurface, dcs.primary.copy(alpha = 0.14f), dcs.primary.copy(alpha = 0.45f), false)

/** A word to draw as a pill. */
internal data class DrawnPill(val range: PillRange, val look: PillLook)

private fun AnnotatedString.Builder.pillStyle(p: DrawnPill) {
    addStyle(SpanStyle(color = p.look.sigil, fontWeight = FontWeight.SemiBold), p.range.start, p.range.start + 1)
    addStyle(SpanStyle(color = p.look.name), p.range.start + 1, p.range.end)
}

/** Where `[start, end)` is in a laid-out text: a box for each line it is on, as tall as the line. Empty when the layout is of another text. */
internal fun pillBoxes(layout: TextLayoutResult, start: Int, end: Int): List<Rect> {
    if (start < 0 || start >= end || end > layout.layoutInput.text.length) return emptyList()
    val first = layout.getLineForOffset(start); val last = layout.getLineForOffset(end - 1)
    return (first..last).mapNotNull { line ->
        val a = maxOf(start, layout.getLineStart(line)); val b = minOf(end, layout.getLineEnd(line, visibleEnd = true))
        if (a >= b) return@mapNotNull null
        val l = layout.getBoundingBox(a); val r = layout.getBoundingBox(b - 1)
        Rect(minOf(l.left, r.left), layout.getLineTop(line), maxOf(l.right, r.right), layout.getLineBottom(line))
    }
}

/** The width of the white space at `at` when it is drawn on `line` (a space or a tab beside a word), else null: a line's edge, a line break, the text's end, or no white space. */
private fun spaceWidth(layout: TextLayoutResult, text: CharSequence, at: Int, line: Int): Float? {
    if (at < 0 || at >= text.length || !text[at].isWhitespace() || layout.getLineForOffset(at) != line) return null
    return layout.getBoundingBox(at).width.takeIf { it > 0f }
}

/**
 * The boxes behind the pills of a laid-out text: a little wider than the word where white space (or the line's edge) gives the room, but never
 * so wide that less than 1.5 dp of that space stays clear (in a proportional font a space is narrow, and the box would sit against the next
 * word), tight where a bracket or a comma stands right against it, and never taller than its line (pills on two lines do not touch).
 */
internal fun DrawScope.drawPills(layout: TextLayoutResult, pills: List<DrawnPill>) {
    if (pills.isEmpty()) return
    val text = layout.layoutInput.text; val font = layout.layoutInput.style.fontSize
    val wide = 2.5.dp.toPx(); val tight = 1.dp.toPx(); val clear = 1.5.dp.toPx(); val w = 1.dp.toPx()
    val dash = PathEffect.dashPathEffect(floatArrayOf(3.dp.toPx(), 2.dp.toPx()))
    pills.forEach { p ->
        val boxes = pillBoxes(layout, p.range.start, p.range.end)
        if (boxes.isEmpty()) return@forEach
        val s = p.range.start; val e = p.range.end
        // beside white space: as far as the space lets it (half of it when the next word is a pill too); at the text's or a line's edge: wide;
        // against a bracket or a comma: tight
        val before = if (s == 0 || text[s - 1].isWhitespace()) SkillPills.reach(spaceWidth(layout, text, s - 1, layout.getLineForOffset(s)), clear, tight, wide, pills.any { it.range.end == s - 1 }) else tight
        val after = if (e >= text.length || text[e].isWhitespace()) SkillPills.reach(spaceWidth(layout, text, e, layout.getLineForOffset(e - 1)), clear, tight, wide, pills.any { it.range.start == e + 1 }) else tight
        boxes.forEachIndexed { i, b ->
            val l = if (i == 0) before else wide; val r = if (i == boxes.lastIndex) after else wide
            val h = minOf(b.height - 1.dp.toPx(), if (font.isSpecified) font.toPx() * 1.32f else b.height)
            val top = b.top + (b.height - h) / 2; val rad = minOf(dRPill.toPx(), h / 2)
            val at = Offset(b.left - l, top); val size = Size(b.width + l + r, h)
            if (p.look.tint.alpha > 0f) drawRoundRect(p.look.tint, at, size, CornerRadius(rad))
            drawRoundRect(p.look.line, Offset(at.x + w / 2, at.y + w / 2), Size(size.width - w, size.height - w), CornerRadius(rad - w / 2),
                style = Stroke(w, pathEffect = if (p.look.dashed) dash else null))
        }
    }
}

// ---- in a sent message

/** What TalkBack says for a pill: its kind and the name of what it points at ("Thread Fix perf lag", "Skill pdf"), not the word spelled with its sigil. */
internal fun pillSpoken(r: DPillRef): String = when (r.kind) {
    "bot" -> Msg.pill_label_bot(r.label); "thread" -> Msg.pill_label_thread(r.label); "project" -> Msg.pill_label_project(r.label)
    "room" -> Msg.pill_label_room(r.label); "model" -> Msg.pill_label_model(r.label); "machine" -> Msg.pill_label_machine(r.label)
    else -> Msg.skill_pill_label(r.label)
}
/** The lower-case word for a pill's kind, on its popup. */
internal fun pillKind(r: DPillRef): String = when (r.kind) {
    "bot" -> Msg.pill_kind_bot; "thread" -> Msg.pill_kind_thread; "project" -> Msg.pill_kind_project
    "room" -> Msg.pill_kind_room; "model" -> Msg.pill_kind_model; "machine" -> Msg.pill_kind_machine
    else -> Msg.skill_pill_kind
}

/** A sent message's pills: each word the hub resolved, wherever it stands in the text. */
internal class MessagePills(val text: String, val pills: List<Pair<DrawnPill, DPillRef>>) {
    var layout by mutableStateOf<TextLayoutResult?>(null)
    var open by mutableStateOf<Int?>(null)
    /** Whether `[start, end)` touches a pill: what the text's own link finder made of those characters (a path in a model's name) gives way to the pill. */
    fun covers(start: Int, end: Int) = pills.any { (p, _) -> start < p.range.end && end > p.range.start }
    /** The pills' colours, and a tap on one (the text under it stays the text: it is selected and copied as written). */
    fun style(b: AnnotatedString.Builder) = pills.forEachIndexed { i, (p, _) ->
        b.pillStyle(p); b.addLink(LinkAnnotation.Clickable("pill:$i", null) { open = i }, p.range.start, p.range.end)
    }
    /** What TalkBack says of the message: each pill by its kind and name ("Skill pdf", "Thread Fix perf lag"), not the word spelled with its sigil. */
    val spoken: String get() = StringBuilder(text).also { s -> pills.asReversed().forEach { (p, r) -> s.replace(p.range.start, p.range.end, pillSpoken(r)) } }.toString()
    private val drawn = pills.map { it.first }
    val modifier: Modifier = Modifier.drawBehind { layout?.let { drawPills(it, drawn) } }.semantics { contentDescription = spoken }
}

/** The pills of a message's text, null when it has none (the text is then drawn as it always was). */
@Composable
internal fun rememberMessagePills(text: String, refs: List<DPillRef>): MessagePills? {
    if (refs.isEmpty()) return null
    val ok = pillLook(false); val gone = pillLook(true)
    return remember(text, refs, ok, gone) {
        val by = refs.associateBy { it.word }
        val found = SkillPills.pillTokens(text).mapNotNull { t -> by[t.word]?.let { DrawnPill(PillRange(t.start, t.end), if (it.missing) gone else ok) to it } }
        if (found.isEmpty()) null else MessagePills(text, found)
    }
}

/** Under the pill, or over it when there is no room below; kept inside the window. */
private class PillPopupPlace(val pill: IntRect, val gap: Int, val margin: Int) : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize): IntOffset {
        val x = (anchorBounds.left + pill.left).coerceIn(margin, maxOf(margin, windowSize.width - popupContentSize.width - margin))
        val below = anchorBounds.top + pill.bottom + gap
        val y = if (below + popupContentSize.height <= windowSize.height - margin) below else anchorBounds.top + pill.top - gap - popupContentSize.height
        return IntOffset(x, maxOf(0, y))
    }
}

/**
 * A tap on a pill, called beside the text it belongs to. A skill: its name, how it stands in this thread, and its description when it has one.
 * The other kinds: the name of what the word points at, what kind of thing it is, the line about it when there is one, and Open for a thread, a
 * project, a bot or a room (the hub says what opens: DataLinks.kt `openLink`). `thread`: the thread the message is in.
 */
@Composable
internal fun MessagePillPopup(m: MessagePills, thread: String) {
    val at = m.open ?: return
    val (p, ref) = m.pills.getOrNull(at) ?: return
    val box = m.layout?.let { pillBoxes(it, p.range.start, p.range.end).firstOrNull() } ?: return
    val d = LocalDensity.current
    val place = remember(box, d) { with(d) { PillPopupPlace(IntRect(box.left.toInt(), box.top.toInt(), box.right.toInt(), box.bottom.toInt()), 4.dp.roundToPx(), 8.dp.roundToPx()) } }
    Popup(place, onDismissRequest = { m.open = null }, properties = PopupProperties(focusable = true)) {
        Column(Modifier.widthIn(max = 280.dp).shadow(6.dp, dShapeCard).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
            .padding(horizontal = 12.dp, vertical = 10.dp).testTag(if (ref.skill) "skill.pill.popup" else "pill.popup")) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                DMono(ref.word.take(1), if (ref.missing) dcs.onSurfaceVariant else dcs.primary, 13, bold = true)
                if (ref.skill) DMono(ref.label, dcs.onSurface, 13, Modifier.weight(1f, fill = false), bold = true)
                else Text(streamed(ref.label), Modifier.padding(start = 5.dp).weight(1f, fill = false).testTag("pill.popup.label"), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.width(8.dp)); DMono(pillKind(ref), dfaint, 10, Modifier.testTag("pill.popup.kind"))
            }
            if (ref.skill) Text(streamed(when (ref.state) { "missing" -> Msg.skill_pill_missing; "file" -> Msg.skill_pill_file; else -> Msg.skill_pill_ok }),
                Modifier.padding(top = 4.dp).testTag("skill.pill.state"), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp)
            if (ref.desc.isNotEmpty()) Text(streamed(ref.desc), Modifier.padding(top = 6.dp).testTag(if (ref.skill) "skill.pill.desc" else "pill.popup.desc"), color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, lineHeight = 18.sp)
            ref.link?.let { url -> DBtn(Msg.pill_open, primary = true, small = true, modifier = Modifier.padding(top = 10.dp).testTag("pill.popup.open")) { m.open = null; DataClient.openLink(url, thread) } }
        }
    }
}

// ---- in the composer

internal val composerMinHeight = 48.dp

/** The pills' colours over the draft's own characters: every offset is the text's, so the keyboard, the caret and the selection see the text as typed. */
private class PillColours(val pills: List<DrawnPill>) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText =
        TransformedText(buildAnnotatedString { append(text); pills.forEach { if (it.range.end <= text.length) pillStyle(it) } }, OffsetMapping.Identity)
    override fun equals(other: Any?) = other is PillColours && other.pills == pills
    override fun hashCode() = pills.hashCode()
}

/** What the box keeps between changes: the value it last showed and the word being typed (its start), which stays text. */
private class PillField(var seen: TextFieldValue) { var live: Int? = null }
private fun TextFieldValue.rules() = SkillPills.Value(text, selection.start, selection.end, composition != null)

/**
 * The thread composer's box: DField's look, with the draft's reference words (every sigil) drawn as pills in place (feature `skillrefs`). The value is the
 * text as typed (`on` gets what DataClient.setField keeps), a pill is one thing to the caret (SkillPills.edit), and the word being typed
 * stays text until the caret leaves it. The box grows to `lines` lines and then scrolls: the scroll is this box's own, so the pills'
 * boxes move with the text.
 */
@Composable
internal fun ComposerField(tid: String, v: TextFieldValue, on: (TextFieldValue) -> Unit, hint: String, modifier: Modifier = Modifier, lines: Int = 6, line: Color = Color.Unspecified, bare: Boolean = false) {
    val style = TextStyle(color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp)
    var focused by remember { mutableStateOf(false) }
    val known = if (DataClient.has("skillrefs")) DataClient.pillRefs(tid) else emptyMap()
    val st = remember(tid) { PillField(v) }
    // a value this box did not make (the hub's write, a pick, dictation): the word being typed by the same rule, the caret as it was given
    if (st.seen != v) { st.live = SkillPills.nextLive(st.live, st.seen.text, v.text, v.selection.end); st.seen = v }
    val live = st.live; val ok = pillLook(false); val gone = pillLook(true)
    val tokens = remember(v.text) { SkillPills.pillTokens(v.text) }
    val pills = remember(tokens, live, known, ok, gone) {
        tokens.filter { it.start != live }.mapNotNull { t -> known[t.word]?.let { DrawnPill(PillRange(t.start, t.end), if (it.missing) gone else ok) } }
    }
    // the hub is asked about the words it has not been asked about, a moment after the last change
    val scope = remember(tokens) { SkillPills.machineScope(tokens) }
    var resolvedScope by remember(tid) { mutableStateOf("") }
    val unknown = remember(tokens, known, resolvedScope) {
        tokens.map { it.word }.distinct().filter { it !in known || (scope != resolvedScope && it.first() in "%>") }
    }
    val online = DataClient.conn == DataClient.Conn.ONLINE
    LaunchedEffect(tid, unknown, online, scope) {
        if (unknown.isNotEmpty() && online) {
            delay(150)
            runCatching { DataClient.pillResolve(tid, tokens, unknown) }.onSuccess { resolvedScope = scope }
        }
    }

    val measurer = rememberTextMeasurer(); val density = LocalDensity.current
    val tallest = remember(style, density, lines) { with(density) { (measurer.measure("", style).size.height * lines).toDp() } }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    // the caret stays in view as the draft grows past the box and as it moves (the scroll is this box's own, so the text field's does not do it);
    // the IME can also shrink the viewport without changing the text. Do not follow the person's own scrolling.
    val scroll = rememberScrollState(); val caret by rememberUpdatedState(v.selection.end)
    LaunchedEffect(scroll) {
        snapshotFlow { Triple(layout, caret, scroll.viewportSize) }.collect { (l, at, view) ->
            if (l == null || view == 0 || scroll.maxValue == 0) return@collect
            val r = l.getCursorRect(at.coerceIn(0, l.layoutInput.text.length))
            if (r.top < scroll.value) scroll.scrollTo(r.top.toInt()) else if (r.bottom > scroll.value + view) scroll.scrollTo((r.bottom - view).toInt() + 1)
        }
    }
    // The padding belongs to the editable surface so a tap anywhere inside the border focuses the field.
    BasicTextField(v, { n ->
        val e = SkillPills.edit({ known[it] != null }, st.live, st.seen.rules(), n.rules())
        val out = when {
            e.rewritten -> TextFieldValue(e.text, TextRange(e.start, e.end))
            e.start == n.selection.start && e.end == n.selection.end -> n
            else -> n.copy(selection = TextRange(e.start, e.end)) // the keyboard's composition stays as it gave it
        }
        st.live = e.live; st.seen = out; on(out)
    }, textStyle = style, cursorBrush = SolidColor(dcs.primary),
        visualTransformation = if (pills.isEmpty()) VisualTransformation.None else remember(pills) { PillColours(pills) },
        onTextLayout = { layout = it },
        modifier = modifier.fillMaxWidth().heightIn(min = composerMinHeight)
            .then(if (bare) Modifier else Modifier.clip(dShape).background(dview).border(dFieldLine(line, focused), dShape)) // bare: the composer's own shell is around it
            .onFocusChanged { focused = it.isFocused },
        decorationBox = { inner ->
            Box(if (bare) Modifier.padding(horizontal = 4.dp, vertical = 12.dp) else Modifier.padding(10.dp), contentAlignment = Alignment.CenterStart) {
                if (v.text.isEmpty()) Text(streamed(hint), color = dfaint, fontFamily = BpUi, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Box(Modifier.fillMaxWidth().heightIn(max = tallest).verticalScroll(scroll).drawBehind { layout?.let { drawPills(it, pills) } }) {
                    inner()
                }
            }
        })
}
