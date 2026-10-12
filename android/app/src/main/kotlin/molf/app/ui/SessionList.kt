package molf.app.ui

import android.util.Log
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyItemScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import kotlinx.coroutines.flow.collectLatest
import molf.app.BuildConfig
import molf.app.R
import molf.core.Over
import molf.core.SessionRow
import molf.core.ShownRow
import molf.core.carry

/// The sessions of one computer: Pinned and Sessions as the desktop's
/// list has them (D115), each row with the agent's dot, the name, the
/// folder and a ⋮ with the session's menu. A tap opens the session.
///
/// Holding a row picks it up (D149): it lifts, the rest dim, and it
/// follows the finger; the others make room, across the line between the
/// sections too (S3), and `onReorder` says where it landed — its index in
/// the whole list and the section. Near an edge the list scrolls on its
/// own. TalkBack gets Move up and Move down on each row instead.
///
/// A section with nothing in it is not drawn at rest, but while a row is
/// carried it opens as a dashed slot: Pinned above when nothing is
/// pinned, Sessions below when everything is. The desktop keeps its empty
/// Pinned slot in view all the time; a phone has no room to spare for a
/// target used this rarely, so it shows up only when there is something
/// to drop, the way a launcher's Remove shows up only during a drag.
@Composable
fun SessionList(
    sessions: List<SessionRow>,
    onOpen: (SessionRow) -> Unit,
    menu: SessionMenu,
    onReorder: (SessionRow, Int, Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val listState = rememberLazyListState()
    val drag = remember(listState) { DragState(listState) }
    val haptics = LocalHapticFeedback.current
    val edge = with(LocalDensity.current) { EDGE.toPx() }
    val step = with(LocalDensity.current) { SCROLL_STEP.toPx() }
    // Plain, not a state: read in the same composition right below, and
    // by the gesture later.
    drag.sessions = sessions
    // The daemon's order comes back as a new list once the move is
    // confirmed; until then the list stays as it was dropped, or a frame
    // of the old order would flash in between.
    LaunchedEffect(sessions) { drag.settled = null }
    // A held row near an edge scrolls the list, faster the closer it is.
    // Frames are asked for only while the finger is in an edge band and
    // the list still goes that way: an idle loop would keep them coming.
    LaunchedEffect(drag, edge, step) {
        snapshotFlow { drag.edgeSpeed(edge) != 0f }.collectLatest { atEdge ->
            while (atEdge) {
                withFrameNanos {}
                val by = drag.edgeSpeed(edge) * step
                if (by == 0f || listState.scrollBy(by) == 0f) break
                drag.rearrange()
            }
        }
    }
    val shown = drag.shown()
    val pinned = shown.filter { it.pinned }
    val rest = shown.filter { !it.pinned }
    val carrying = drag.id != null
    LazyColumn(
        state = listState,
        modifier = modifier.pointerInput(drag) {
            awaitEachGesture {
                // Watched in the first pass, before the rows and the list
                // itself: nothing is taken until the press has lasted, and
                // from then on every change is taken, so the row does not
                // open on release and the list does not scroll under it.
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                val released = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                    while (true) {
                        val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id } ?: break
                        if (!change.pressed || (change.position - down.position).getDistance() > viewConfiguration.touchSlop) break
                    }
                    true
                }
                if (released != null) return@awaitEachGesture
                if (!drag.start(down.position.y)) return@awaitEachGesture
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                while (true) {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    val change = event.changes.firstOrNull { it.id == down.id }
                    event.changes.forEach { it.consume() }
                    if (change == null || !change.pressed) break
                    val dy = change.position.y - change.previousPosition.y
                    if (dy != 0f) drag.move(dy)
                }
                // Logged in a debug build: what the live layer reads when a
                // drag on the emulator went nowhere.
                val landed = drag.drop()
                if (BuildConfig.DEBUG) Log.i("molf", "row dropped: $landed")
                landed?.let { (row, index, pinned) -> if (!drag.unmoved(row, index, pinned)) onReorder(row, index, pinned) }
            }
        },
    ) {
        if (pinned.isNotEmpty() || carrying) {
            item(key = DragState.PINNED) { Section(stringResource(R.string.pinned), pinned.size) }
            if (pinned.isEmpty()) item(key = DragState.PIN_ZONE) { DropZone(stringResource(R.string.drop_to_pin)) }
            items(pinned, key = { it.id.toLong() }) { row ->
                SessionRowView(row, shown, drag, alone = pinned.size == 1, onOpen = { onOpen(row) }, menu = menu, onReorder = onReorder)
            }
            item(key = DragState.GAP) { Spacer(Modifier.height(10.dp)) }
        }
        if (rest.isNotEmpty() || carrying) {
            item(key = DragState.SESSIONS) { Section(stringResource(R.string.sessions), rest.size) }
            items(rest, key = { it.id.toLong() }) { row ->
                SessionRowView(row, shown, drag, alone = rest.size == 1, onOpen = { onOpen(row) }, menu = menu, onReorder = onReorder)
            }
            if (rest.isEmpty()) item(key = DragState.LOOSE_ZONE) { DropZone(stringResource(R.string.drop_to_unpin)) }
        }
    }
}

/// How close to an edge of the list a held row starts it scrolling, and
/// how far one frame scrolls it at the very edge.
private val EDGE = 48.dp
private val SCROLL_STEP = 10.dp

/// A row being dragged: which, where its top was when picked up, how far
/// the finger went, and the order the list shows meanwhile.
///
/// Where the row goes is judged by the live layout, the way the Compose
/// team's own drag-and-drop list does it, since the list scrolls under a
/// held row and a layout frozen at the pickup would go stale. Two guards
/// keep a neighbour from swapping back and forth: the row takes a
/// neighbour's slot only once its middle is past the neighbour's middle,
/// and no new move is judged until the layout shows the last one.
///
/// What the row is over is this geometry's; where it then stands — which
/// section, the pinned first, the line — is the core's (`carry`), asked
/// only when what it is over changes, not on every frame of the finger.
private class DragState(private val listState: LazyListState) {
    /// The daemon's list as the screen last drew it.
    var sessions: List<SessionRow> = emptyList()
    var id by mutableStateOf<ULong?>(null)
        private set
    private var grabbedTop = 0f
    private var fingerAt = 0f
    private var size = 0
    private var travelled by mutableStateOf(0f)
    private var order by mutableStateOf<List<ULong>>(emptyList())
    private var pinned by mutableStateOf(false)
    /// The section the row was picked up from.
    private var pickedPinned = false
    /// Which section each of the others is in: as shown at the pickup.
    private var pinnedOf: Map<ULong, Boolean> = emptyMap()
    /// The list as dropped, until the daemon's own replaces it.
    var settled by mutableStateOf<List<SessionRow>?>(null)
    /// What the core was last asked: what the row was over, in which
    /// order and section. The same again needs no answer.
    private var asked: Triple<Over, List<ULong>, Boolean>? = null

    fun shown(): List<SessionRow> {
        val me = id ?: return settled ?: sessions
        val byId = sessions.associateBy { it.id }
        val ids = order.filter { it in byId } + sessions.map { it.id }.filter { it !in order }
        return ids.map { one -> byId.getValue(one).let { it.copy(pinned = if (it.id == me) pinned else pinnedOf[it.id] ?: it.pinned) } }
    }

    /// Picks up the row under `y`, if a row is there.
    fun start(y: Float): Boolean {
        val item = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key is Long && y >= it.offset && y < it.offset + it.size } ?: return false
        val base = shown()
        val row = base.firstOrNull { it.id.toLong() == item.key } ?: return false
        pinnedOf = base.associate { it.id to it.pinned }
        order = base.map { it.id }
        pinned = row.pinned
        pickedPinned = row.pinned
        // Nothing pinned, the list at its top: the empty Pinned slot about
        // to open above would open out of sight, since a list keeps its
        // first visible item in place. The held row stays under the
        // finger; the rest moves down to make room.
        if (!row.pinned && base.none { it.pinned } && listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0) {
            listState.requestScrollToItem(0)
        }
        grabbedTop = item.offset.toFloat()
        fingerAt = y
        size = item.size
        travelled = 0f
        asked = null
        id = row.id
        return true
    }

    fun lifted(row: SessionRow) = id == row.id

    /// The held row sits where an empty section's slot was: let go, it
    /// changes section.
    fun inZone(row: SessionRow, alone: Boolean) = lifted(row) && alone && pinned != pickedPinned

    /// How far below its slot the dragged row is drawn: where the finger
    /// holds it, whatever the list did underneath.
    fun offsetOf(row: SessionRow): Float {
        if (row.id != id) return 0f
        val item = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == row.id.toLong() } ?: return 0f
        return grabbedTop + travelled - item.offset
    }

    fun move(dy: Float) {
        travelled += dy
        rearrange()
    }

    /// −1…1: how deep the finger is into the top or the bottom edge band.
    fun edgeSpeed(edge: Float): Float {
        if (id == null || travelled == 0f) return 0f
        val finger = fingerAt + travelled
        val end = listState.layoutInfo.viewportEndOffset.toFloat()
        return when {
            finger < edge -> -((edge - finger) / edge).coerceAtMost(1f)
            finger > end - edge -> ((finger - (end - edge)) / edge).coerceAtMost(1f)
            else -> 0f
        }
    }

    fun rearrange() {
        val me = id ?: return
        val items = listState.layoutInfo.visibleItemsInfo
        val mine = items.firstOrNull { it.key == me.toLong() } ?: return
        val shownIds = shown().map { it.id }
        val visible = items.mapNotNull { (it.key as? Long)?.toULong() }
        if (visible != shownIds.filter { it in visible }) return
        val middle = grabbedTop + travelled + size / 2f
        val others = items.filter { it.key != me.toLong() }
        val under = others.firstOrNull { middle >= it.offset && middle < it.offset + it.size }
            ?: others.firstOrNull()?.takeIf { middle < it.offset }
            ?: others.lastOrNull()?.takeIf { middle >= it.offset + it.size }
            ?: return
        val centre = under.offset + under.size / 2f
        val over = when (val key = under.key) {
            is Long -> {
                val above = under.offset < mine.offset
                when {
                    above && middle < centre -> Over.Row(key.toULong(), false)
                    !above && middle > centre -> Over.Row(key.toULong(), true)
                    else -> return
                }
            }
            // The slot opens at the height of the row that was on top, so
            // the row goes in only once it is carried up past the slot's
            // middle, not at the first twitch of the finger.
            PINNED, PIN_ZONE -> if (middle < centre) Over.Top else return
            // The line between the sections — the gap and the Sessions
            // heading — is crossed at the heading's middle.
            else -> {
                val line = items.firstOrNull { it.key == SESSIONS }?.let { it.offset + it.size / 2f } ?: centre
                Over.Line(middle > line)
            }
        }
        val asking = Triple(over, order, pinned)
        if (asking == asked) return
        asked = asking
        val rows = order.map { ShownRow(it, if (it == me) pinned else pinnedOf[it] ?: false) }
        val slot = carry(rows, me, over) ?: return
        val atTop = listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0
        place(order.filter { it != me }.toMutableList().apply { add(slot.index.toInt(), me) }, slot.pinned, atTop)
    }

    private fun place(newOrder: List<ULong>, newPinned: Boolean, atTop: Boolean) {
        if (newOrder == order && newPinned == pinned) return
        order = newOrder
        pinned = newPinned
        // A list keeps its first visible item in place, so the Pinned
        // heading appearing above the Sessions one at the very top would
        // open out of sight, taking the held row with it.
        if (atTop) listState.requestScrollToItem(0)
    }

    /// Where the row landed: its index in the whole list, and its section.
    fun drop(): Triple<SessionRow, Int, Boolean>? {
        val me = id ?: return null
        val shown = shown()
        val index = shown.indexOfFirst { it.id == me }
        settled = shown
        id = null
        val row = sessions.firstOrNull { it.id == me }
        return if (row != null && index >= 0) Triple(row, index, pinned) else null
    }

    /// Put back where it was: nothing to tell the daemon.
    fun unmoved(row: SessionRow, index: Int, pinned: Boolean): Boolean =
        sessions.indexOfFirst { it.id == row.id } == index && row.pinned == pinned

    companion object {
        const val PINNED = "pinned"
        const val GAP = "gap"
        const val SESSIONS = "sessions"
        const val PIN_ZONE = "pin-zone"
        const val LOOSE_ZONE = "loose-zone"
    }
}

@Composable
private fun LazyItemScope.SessionRowView(
    session: SessionRow,
    shown: List<SessionRow>,
    drag: DragState,
    alone: Boolean,
    onOpen: () -> Unit,
    menu: SessionMenu,
    onReorder: (SessionRow, Int, Boolean) -> Unit,
) {
    val lifted = drag.lifted(session)
    val dimmed = drag.id != null && !lifted
    val shape = RoundedCornerShape(6.dp)
    val moveUp = stringResource(R.string.move_up)
    val moveDown = stringResource(R.string.move_down)
    Row(
        Modifier
            .zIndex(if (lifted) 1f else 0f)
            .graphicsLayer {
                translationY = drag.offsetOf(session)
                alpha = if (dimmed) 0.6f else 1f
            }
            // The others slide into place; the held one goes with the finger.
            .then(if (lifted) Modifier else Modifier.animateItem())
            .padding(horizontal = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .then(if (lifted) Modifier.shadow(10.dp, shape).background(Ayu.lifted, shape) else Modifier.background(Ayu.bg, shape))
            .then(if (drag.inZone(session, alone)) Modifier.dashed(Ayu.accent, 6.dp) else Modifier)
            .clickable(onClick = onOpen)
            .semantics { customActions = moves(session, shown, moveUp, moveDown, onReorder) }
            .padding(start = 12.dp, top = 6.dp, bottom = 6.dp)
            .testTag("session"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AgentDotView(session.agent)
        Spacer(Modifier.width(12.dp))
        TwoLines(session.name, session.cwd)
        SessionMenuButton(session, menu)
    }
}

/// An empty section's slot, open only while a row is carried.
@Composable
private fun LazyItemScope.DropZone(text: String) {
    Row(
        Modifier
            .animateItem()
            .padding(horizontal = 8.dp)
            .fillMaxWidth()
            .height(56.dp)
            .dashed(Ayu.zone, 6.dp)
            .testTag("drop-zone"),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(painterResource(R.drawable.ic_pin), contentDescription = null, tint = Ayu.cwd, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(8.dp))
        Text(text, style = MaterialTheme.typography.bodyMedium, color = Ayu.cwd)
    }
}

/// A dashed rounded edge, drawn inside the bounds.
private fun Modifier.dashed(color: Color, radius: Dp) = drawBehind {
    val width = 1.5.dp.toPx()
    val inset = width / 2
    drawRoundRect(
        color = color,
        topLeft = Offset(inset, inset),
        size = Size(size.width - width, size.height - width),
        cornerRadius = CornerRadius(radius.toPx()),
        style = Stroke(width = width, pathEffect = PathEffect.dashPathEffect(floatArrayOf(6.dp.toPx(), 4.dp.toPx()))),
    )
}

/// A row one step up or down without dragging, for TalkBack: over the
/// row above or below, or over the line when that is the next step — the
/// section changing, in place. Where it lands is the core's, as for a drag.
private fun moves(
    session: SessionRow,
    shown: List<SessionRow>,
    up: String,
    down: String,
    onReorder: (SessionRow, Int, Boolean) -> Unit,
): List<CustomAccessibilityAction> {
    val index = shown.indexOfFirst { it.id == session.id }
    if (index < 0) return emptyList()
    val above = shown.getOrNull(index - 1)
    val below = shown.getOrNull(index + 1)
    val step = { over: Over ->
        val slot = carry(shown.map { ShownRow(it.id, it.pinned) }, session.id, over)
        if (slot != null) onReorder(session, slot.index.toInt(), slot.pinned)
        slot != null
    }
    val upOver = when {
        !session.pinned && (above == null || above.pinned) -> Over.Line(false)
        above != null -> Over.Row(above.id, false)
        else -> null
    }
    val downOver = when {
        session.pinned && (below == null || !below.pinned) -> Over.Line(true)
        below != null -> Over.Row(below.id, true)
        else -> null
    }
    return listOfNotNull(
        upOver?.let { over -> CustomAccessibilityAction(up) { step(over) } },
        downOver?.let { over -> CustomAccessibilityAction(down) { step(over) } },
    )
}
