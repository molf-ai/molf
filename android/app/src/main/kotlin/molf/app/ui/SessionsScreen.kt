package molf.app.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import molf.app.R
import molf.core.HostInfo
import molf.core.SessionRow

/// The Sessions screen (mockup 2): the host in the bar, then Pinned and
/// Sessions as the desktop's list has them (D115), each row with the
/// agent's dot, the name and the folder. A tap opens the session, a long
/// press shows its actions — and nothing else: one press, one meaning.
///
/// Order is changed in a mode of its own (D145), entered from the bar or
/// from a row's actions: every row gets a handle, a finger on it carries
/// the row at once, across the line between the sections too (S3), and
/// `onReorder` says where it landed — its index in the whole list and the
/// section. Rows neither open nor show actions there; Done or Back leaves.
@Composable
fun SessionsScreen(
    host: HostInfo?,
    sessions: List<SessionRow>,
    onBack: () -> Unit,
    onOpen: (SessionRow) -> Unit,
    onNew: () -> Unit,
    onActions: (SessionRow) -> Unit,
    reordering: Boolean = false,
    onReorderMode: (Boolean) -> Unit = {},
    onReorder: (SessionRow, Int, Boolean) -> Unit = { _, _, _ -> },
) {
    val listState = rememberLazyListState()
    val drag = remember(listState) { DragState(listState) }
    // Plain, not a state: read in the same composition right below, and
    // by the rows' gestures later.
    drag.sessions = sessions
    // The daemon's order comes back as a new list once the move is
    // confirmed; until then the list stays as it was dropped, or a frame
    // of the old order would flash in between.
    LaunchedEffect(sessions) { drag.settled = null }
    val shown = drag.shown()
    val pinned = shown.filter { it.pinned }
    val rest = shown.filter { !it.pinned }
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        if (reordering) {
            TopBar {
                IconButton(onClick = { onReorderMode(false) }, modifier = Modifier.testTag("back")) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
                }
                Text(
                    stringResource(R.string.reorder_title),
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = { onReorderMode(false) }, modifier = Modifier.testTag("reorder-done")) {
                    Text(stringResource(R.string.reorder_done), color = Ayu.accent)
                }
            }
            Text(
                stringResource(R.string.reorder_hint),
                style = MaterialTheme.typography.bodySmall,
                color = Ayu.muted,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
        } else TopBar {
            IconButton(onClick = onBack, modifier = Modifier.testTag("back")) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
            }
            Column(Modifier.weight(1f)) {
                Text(host?.name ?: "", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    host?.addrs?.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: "",
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (sessions.size > 1) {
                TextButton(onClick = { onReorderMode(true) }, modifier = Modifier.testTag("reorder")) {
                    Text(stringResource(R.string.reorder), color = Ayu.text)
                }
            }
            // A shell in the host's home, right away (MB-4).
            IconButton(onClick = onNew, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
        }
        Spacer(Modifier.height(10.dp))
        LazyColumn(state = listState) {
            if (pinned.isNotEmpty()) {
                item(key = DragState.PINNED) { Section(stringResource(R.string.pinned), pinned.size) }
                items(pinned, key = { it.id.toLong() }) { row ->
                    SessionRowView(row, drag, reordering, onOpen = { onOpen(row) }, onActions = { onActions(row) }, onReorder = onReorder)
                }
                item(key = DragState.GAP) { Spacer(Modifier.height(10.dp)) }
            }
            item(key = DragState.SESSIONS) { Section(stringResource(R.string.sessions), rest.size) }
            if (sessions.isEmpty()) {
                item {
                    Text(
                        stringResource(R.string.no_sessions),
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
            }
            items(rest, key = { it.id.toLong() }) { row ->
                SessionRowView(row, drag, reordering, onOpen = { onOpen(row) }, onActions = { onActions(row) }, onReorder = onReorder)
            }
        }
    }
}

/// A row being dragged: which, where it was grabbed, how far the finger
/// went, and the order the list shows meanwhile. The slots are the
/// layout as it was when the row was picked up: where the finger holds
/// the row's middle among *those* decides the order, worked out afresh on
/// every move. Judging by the live layout instead — the trick most
/// reorderable lists play — swaps a neighbour back and forth when two
/// moves arrive before a frame has moved it, and the finger never
/// scrolls the list, so the slots hold still. The list does not scroll
/// itself while a row is held near its edge: on a phone it is short, and
/// the finger can let go and pick the row up again.
private class DragState(private val listState: LazyListState) {
    /// The daemon's list as the screen last drew it.
    var sessions: List<SessionRow> = emptyList()
    var id by mutableStateOf<ULong?>(null)
        private set
    private var grabbedAt = 0
    private var size = 0
    private var slots: List<Slot> = emptyList()
    private var original: List<ULong> = emptyList()
    private var travelled by mutableStateOf(0f)
    private var order by mutableStateOf<List<ULong>>(emptyList())
    private var pinned by mutableStateOf(false)
    /// The list as dropped, until the daemon's own replaces it.
    var settled by mutableStateOf<List<SessionRow>?>(null)

    private class Slot(val key: Any, val top: Int, val bottom: Int)

    fun shown(): List<SessionRow> {
        val me = id ?: return settled ?: sessions
        val byId = sessions.associateBy { it.id }
        val ids = order.filter { it in byId } + sessions.map { it.id }.filter { it !in order }
        return ids.map { one -> byId.getValue(one).let { if (it.id == me) it.copy(pinned = pinned) else it } }
    }

    fun start(row: SessionRow) {
        val items = listState.layoutInfo.visibleItemsInfo
        val item = items.firstOrNull { it.key == row.id.toLong() } ?: return
        id = row.id
        grabbedAt = item.offset
        size = item.size
        slots = items.map { Slot(it.key, it.offset, it.offset + it.size) }
        original = sessions.map { it.id }
        travelled = 0f
        order = original
        pinned = row.pinned
    }

    /// How far below its slot the dragged row is drawn.
    fun offsetOf(row: SessionRow): Float {
        if (row.id != id) return 0f
        val item = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == row.id.toLong() } ?: return 0f
        return grabbedAt + travelled - item.offset
    }

    fun move(dy: Float) {
        val me = id ?: return
        travelled += dy
        val middle = grabbedAt + travelled + size / 2f
        val rows = slots.filter { it.key is Long && it.key != me.toLong() }
        val under = slots.firstOrNull { it.key != me.toLong() && middle >= it.top && middle < it.bottom }
            ?: rows.lastOrNull()?.takeIf { middle >= it.bottom }
            ?: rows.firstOrNull()?.takeIf { middle < it.top }
            ?: return
        val pinnedOf = sessions.associate { it.id to it.pinned }
        val without = original.filter { it != me }
        val wasPinned = pinnedOf[me] ?: false
        when (val key = under.key) {
            is Long -> {
                // Over a neighbour: its slot, on its side of the line.
                val other = key.toULong()
                val at = without.indexOf(other)
                if (at < 0) return
                order = without.toMutableList().apply { add(if (under.top > grabbedAt) at + 1 else at, me) }
                pinned = pinnedOf[other] ?: pinned
            }
            PINNED -> {
                order = listOf(me) + without
                pinned = true
            }
            else -> {
                // Over the line between the sections, from either side: the
                // row changes sides and stands next to the line.
                val firstLoose = without.indexOfFirst { pinnedOf[it] == false }.let { if (it < 0) without.size else it }
                order = without.toMutableList().apply { add(firstLoose, me) }
                pinned = !wasPinned
            }
        }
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

    fun cancel() {
        id = null
    }

    /// Put back where it was: nothing to tell the daemon.
    fun unmoved(row: SessionRow, index: Int, pinned: Boolean): Boolean =
        sessions.indexOfFirst { it.id == row.id } == index && row.pinned == pinned

    companion object {
        const val PINNED = "pinned"
        const val GAP = "gap"
        const val SESSIONS = "sessions"
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun LazyItemScope.SessionRowView(
    session: SessionRow,
    drag: DragState,
    reordering: Boolean,
    onOpen: () -> Unit,
    onActions: () -> Unit,
    onReorder: (SessionRow, Int, Boolean) -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    val dragging = drag.id == session.id
    Row(
        Modifier
            .zIndex(if (dragging) 1f else 0f)
            .graphicsLayer { translationY = drag.offsetOf(session) }
            // The others slide into place; the held one goes with the finger.
            .then(if (dragging) Modifier else Modifier.animateItem())
            .padding(horizontal = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .background(if (dragging) Ayu.key else Ayu.bg, RoundedCornerShape(6.dp))
            .then(
                if (reordering) {
                    Modifier
                } else {
                    Modifier.combinedClickable(
                        onClick = onOpen,
                        onLongClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            onActions()
                        },
                    )
                },
            )
            .padding(start = 12.dp, top = 6.dp, bottom = 6.dp, end = if (reordering) 0.dp else 12.dp)
            .testTag("session"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AgentDotView(session.agent)
        Spacer(Modifier.width(12.dp))
        TwoLines(session.name, session.cwd)
        if (reordering) DragHandle(session, drag, onReorder)
    }
}

/// The row's handle in the reorder mode. A finger on it carries the row
/// at once — no long press to wait for, since in this mode touching the
/// handle means nothing else — and the rest of the row still scrolls the
/// list. Every move is taken in the first pass, before the list could
/// scroll on it: `drag()` of the library looks in the main pass, where a
/// move had already been consumed under it on the device.
@Composable
private fun DragHandle(session: SessionRow, drag: DragState, onReorder: (SessionRow, Int, Boolean) -> Unit) {
    val haptics = LocalHapticFeedback.current
    Box(
        Modifier
            .size(48.dp)
            .pointerInput(session.id) {
                awaitEachGesture {
                    val down = awaitFirstDown(pass = PointerEventPass.Initial)
                    down.consume()
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                    drag.start(session)
                    var released = false
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        if (change.changedToUpIgnoreConsumed()) {
                            change.consume()
                            released = true
                            break
                        }
                        val dy = change.position.y - change.previousPosition.y
                        if (dy != 0f) {
                            change.consume()
                            drag.move(dy)
                        }
                    }
                    if (!released) {
                        drag.cancel()
                        return@awaitEachGesture
                    }
                    // Logged: what the live layer reads when a drag on the
                    // emulator went nowhere.
                    val landed = drag.drop()
                    android.util.Log.i("molf", "row dropped: $landed")
                    landed?.let { (row, index, pinned) -> if (!drag.unmoved(row, index, pinned)) onReorder(row, index, pinned) }
                }
            }
            .testTag("drag-handle"),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Filled.Menu, contentDescription = stringResource(R.string.drag_handle), tint = Ayu.muted)
    }
}
