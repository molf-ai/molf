package molf.app.ui

import android.util.Log
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyItemScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import kotlin.math.sign
import kotlinx.coroutines.flow.collectLatest
import molf.app.BuildConfig
import molf.app.R
import molf.core.SessionRow
import molf.core.carry
import molf.core.stepRow

/// The sessions of one host, in the person's order, each row with
/// the agent's dot, the name, the folder and a ⋮ with the session's menu.
/// A tap opens the session.
///
/// Holding a row picks it up: it lifts, the rest dim, and it
/// follows the finger; the others make room, and `onReorder` says where it
/// landed — its index in the list. Near an edge the list scrolls on its
/// own. TalkBack gets Move up and Move down on each row instead.
@Composable
fun SessionList(
    sessions: List<SessionRow>,
    onOpen: (SessionRow) -> Unit,
    menu: SessionMenu,
    onReorder: (SessionRow, Int) -> Unit,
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
    // Keyed by which band, not by "in a band": a loop that stopped at the
    // top of the list must start again when the finger is carried straight
    // into the bottom band.
    LaunchedEffect(drag, edge, step) {
        snapshotFlow { sign(drag.edgeSpeed(edge)) }.collectLatest { band ->
            while (band != 0f) {
                withFrameNanos {}
                val by = drag.edgeSpeed(edge) * step
                if (by == 0f || listState.scrollBy(by) == 0f) break
                drag.rearrange()
            }
        }
    }
    val shown = drag.shown()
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
                landed?.let { (row, index) -> if (!drag.unmoved(row, index)) onReorder(row, index) }
            }
        },
    ) {
        items(shown, key = { it.id.toLong() }) { row ->
            SessionRowView(row, shown, drag, onOpen = { onOpen(row) }, menu = menu, onReorder = onReorder)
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
/// What the row is over is this geometry's; where it then stands is the
/// core's (`carry`), asked only when what it is over changes, not on every
/// frame of the finger.
private class DragState(private val listState: LazyListState) {
    /// The daemon's list as the screen last drew it.
    var sessions: List<SessionRow> = emptyList()
    var id by mutableStateOf<ULong?>(null)
        private set
    private var grabbedTop = 0f
    private var fingerAt = 0f
    private var size = 0
    private var travelled by mutableFloatStateOf(0f)
    private var order by mutableStateOf<List<ULong>>(emptyList())
    /// The list as dropped, until the daemon's own replaces it.
    var settled by mutableStateOf<List<SessionRow>?>(null)
    /// What the core was last asked: the row it was over, which side, and
    /// in which order. The same again needs no answer.
    private var asked: Triple<ULong, Boolean, List<ULong>>? = null

    fun shown(): List<SessionRow> {
        if (id == null) return settled ?: sessions
        val byId = sessions.associateBy { it.id }
        val ids = order.filter { it in byId } + sessions.map { it.id }.filter { it !in order }
        return ids.map { byId.getValue(it) }
    }

    /// Picks up the row under `y`, if a row is there.
    fun start(y: Float): Boolean {
        val item = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key is Long && y >= it.offset && y < it.offset + it.size } ?: return false
        val base = shown()
        val row = base.firstOrNull { it.id.toLong() == item.key } ?: return false
        order = base.map { it.id }
        grabbedTop = item.offset.toFloat()
        fingerAt = y
        size = item.size
        travelled = 0f
        asked = null
        id = row.id
        return true
    }

    fun lifted(row: SessionRow) = id == row.id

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
        val key = (under.key as? Long)?.toULong() ?: return
        val centre = under.offset + under.size / 2f
        val above = under.offset < mine.offset
        val after = when {
            above && middle < centre -> false
            !above && middle > centre -> true
            else -> return
        }
        val asking = Triple(key, after, order)
        if (asking == asked) return
        asked = asking
        val index = carry(order, me, key, after) ?: return
        val newOrder = order.filter { it != me }.toMutableList().apply { add(index.toInt(), me) }
        if (newOrder != order) order = newOrder
    }

    /// Where the row landed: its index in the list.
    fun drop(): Pair<SessionRow, Int>? {
        val me = id ?: return null
        val shown = shown()
        val index = shown.indexOfFirst { it.id == me }
        settled = shown
        id = null
        val row = sessions.firstOrNull { it.id == me }
        return if (row != null && index >= 0) Pair(row, index) else null
    }

    /// Put back where it was: nothing to keep.
    fun unmoved(row: SessionRow, index: Int): Boolean = sessions.indexOfFirst { it.id == row.id } == index
}

@Composable
private fun LazyItemScope.SessionRowView(
    session: SessionRow,
    shown: List<SessionRow>,
    drag: DragState,
    onOpen: () -> Unit,
    menu: SessionMenu,
    onReorder: (SessionRow, Int) -> Unit,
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
            .clickable(onClick = onOpen)
            .semantics { customActions = moves(session, shown, moveUp, moveDown, onReorder) }
            .padding(start = 12.dp, top = 6.dp, bottom = 6.dp)
            .testTag("session"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AgentDotView(session.mark)
        Spacer(Modifier.width(12.dp))
        TwoLines(session.name, session.cwd)
        SessionMenuButton(session, menu)
    }
}

/// A row one step up or down without dragging, for TalkBack. The step and
/// where it lands are the core's (`stepRow`); an action is offered only
/// where a step goes somewhere.
private fun moves(
    session: SessionRow,
    shown: List<SessionRow>,
    up: String,
    down: String,
    onReorder: (SessionRow, Int) -> Unit,
): List<CustomAccessibilityAction> {
    val rows = shown.map { it.id }
    val action = { label: String, upward: Boolean ->
        stepRow(rows, session.id, upward)?.let { index ->
            CustomAccessibilityAction(label) {
                onReorder(session, index.toInt())
                true
            }
        }
    }
    return listOfNotNull(action(up, true), action(down, false))
}
