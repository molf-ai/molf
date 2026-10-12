package molf.app.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import molf.app.R
import molf.core.ComputerInfo
import molf.core.ComputerKind
import molf.core.ComputerStatus
import molf.core.Current

// What both homes share: the sheet of computers, a computer's badge
// and lines, its state in words and the bar's ⋮.

/// The kind beside a computer when it is not simply there — Not connected
/// or Action needed, the window's words (D260) — and its colour: the
/// attention colour only for what the person has to settle.
@Composable
internal fun kindWord(status: ComputerStatus): Pair<String, Color>? = when (status.kind) {
    ComputerKind.CONNECTED -> null
    ComputerKind.NOT_CONNECTED -> stringResource(R.string.computer_not_connected) to Ayu.muted
    ComputerKind.ACTION_NEEDED -> stringResource(R.string.computer_action_needed) to Ayu.orange
}

/// The list of computers, a sheet from the bottom as Google's account
/// switcher is: the current one on top, the others under it with the
/// line of their state in words, and Pair a computer last, as "Add
/// another account". Forget is rare and cannot be undone but by pairing
/// anew, so it waits behind the current one's dim ⋮ rather than taking
/// room of its own.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
internal fun ComputersSheet(
    computers: List<ComputerInfo>,
    /// `null` while all computers are shown.
    current: ComputerInfo?,
    allComputers: Boolean,
    onPick: (Current) -> Unit,
    onPair: () -> Unit,
    onForget: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp),
        containerColor = Ayu.bar,
        scrimColor = Color(0x8C000000),
        dragHandle = {
            Box(Modifier.height(20.dp).fillMaxWidth(), contentAlignment = Alignment.Center) {
                Box(Modifier.size(width = 32.dp, height = 4.dp).background(Ayu.keyBorder, RoundedCornerShape(2.dp)))
            }
        },
        modifier = Modifier.semantics { testTagsAsResourceId = true },
    ) {
        Column(Modifier.padding(start = 8.dp, end = 8.dp, top = 4.dp, bottom = 16.dp).testTag("computers")) {
            // On top while there are two to put together (spec/remote.md
            // RM16): the core's rule, the one home's current is kept by.
            if (allComputers) AllComputersRow(selected = current == null, onClick = { onPick(Current.All) })
            current?.let { CurrentComputer(it, onForget) }
            computers.filter { it.id != current?.id }.forEach { computer ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .clickable(onClick = { onPick(Current.Computer(computer.id)) })
                        .padding(horizontal = 12.dp, vertical = 6.dp)
                        .testTag("computer"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    ComputerBadge(Ayu.row, Ayu.muted)
                    ComputerLines(computer, big = false)
                }
            }
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(onClick = onPair)
                    .padding(horizontal = 12.dp, vertical = 6.dp)
                    .testTag("sheet-pair"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    Modifier.size(40.dp).border(1.dp, Ayu.keyBorder, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Filled.Add, contentDescription = null, tint = Ayu.accent, modifier = Modifier.size(20.dp))
                }
                Text(stringResource(R.string.pair_a_computer), style = MaterialTheme.typography.bodyLarge)
            }
        }
    }
}

/// The current computer, on a card of its own: which one the list below
/// switches away from, and the only place its ⋮ lives.
@Composable
private fun CurrentComputer(computer: ComputerInfo, onForget: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Row(
        Modifier
            .padding(start = 4.dp, end = 4.dp, bottom = 8.dp)
            .fillMaxWidth()
            .background(Ayu.row, RoundedCornerShape(12.dp))
            .padding(start = 12.dp, top = 10.dp, bottom = 10.dp, end = 0.dp)
            .testTag("current-computer"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ComputerBadge(Ayu.badge, Ayu.accent)
        ComputerLines(computer, big = true)
        Box {
            IconButton(onClick = { menu = true }, modifier = Modifier.testTag("computer-more")) {
                Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.computer_actions), tint = Ayu.dim)
            }
            DropdownMenu(
                expanded = menu,
                onDismissRequest = { menu = false },
                shape = RoundedCornerShape(6.dp),
                containerColor = Ayu.row,
                border = BorderStroke(1.dp, Ayu.keyBorder),
                modifier = Modifier.width(220.dp),
            ) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(48.dp)
                        .clickable {
                            menu = false
                            onForget()
                        }
                        .padding(horizontal = 16.dp)
                        .testTag("forget"),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    Text(stringResource(R.string.forget_on_phone), style = MaterialTheme.typography.bodyLarge, maxLines = 1)
                }
            }
        }
    }
}

/// ⋮ in the bar: what is rare and the phone's own — its settings (D214).
@Composable
internal fun Overflow(onSettings: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, modifier = Modifier.testTag("home-more")) {
            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more), tint = Ayu.text)
        }
        DropdownMenu(
            expanded = open,
            onDismissRequest = { open = false },
            shape = RoundedCornerShape(6.dp),
            containerColor = Ayu.row,
            border = BorderStroke(1.dp, Ayu.keyBorder),
            modifier = Modifier.width(200.dp),
        ) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(48.dp)
                    .clickable {
                        open = false
                        onSettings()
                    }
                    .padding(horizontal = 16.dp)
                    .testTag("open-settings"),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(stringResource(R.string.settings), style = MaterialTheme.typography.bodyLarge, maxLines = 1)
            }
        }
    }
}

/// A computer's picture in a circle: the same shape for every one, so
/// the names are what tells them apart.
@Composable
internal fun ComputerBadge(fill: Color, tint: Color) {
    Box(Modifier.size(40.dp).background(fill, CircleShape), contentAlignment = Alignment.Center) {
        Icon(ComputerIcon, contentDescription = null, tint = tint, modifier = Modifier.size(22.dp))
    }
}

@Composable
internal fun RowScope.ComputerLines(computer: ComputerInfo, big: Boolean) {
    val count = computer.sessions.toInt()
    val kind = kindWord(computer.status)
    val (line, color) = when {
        kind != null -> kind
        computer.waiting > 0u -> pluralStringResource(R.plurals.waiting_sessions_count, count, count) to Ayu.orange
        else -> pluralStringResource(R.plurals.address_sessions_count, count, address(computer), count) to Ayu.cwd
    }
    Column(Modifier.weight(1f)) {
        Text(
            computer.name,
            style = if (big) MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp) else MaterialTheme.typography.bodyLarge,
            color = if (computer.status.kind == ComputerKind.NOT_CONNECTED) Ayu.muted else Ayu.text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/// A monitor on its stand, drawn here: the core icon set has none.
private val ComputerIcon: ImageVector = ImageVector.Builder("Computer", 24.dp, 24.dp, 24f, 24f).apply {
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round) {
        moveTo(5f, 4f)
        lineTo(19f, 4f)
        arcTo(2f, 2f, 0f, false, true, 21f, 6f)
        lineTo(21f, 14f)
        arcTo(2f, 2f, 0f, false, true, 19f, 16f)
        lineTo(5f, 16f)
        arcTo(2f, 2f, 0f, false, true, 3f, 14f)
        lineTo(3f, 6f)
        arcTo(2f, 2f, 0f, false, true, 5f, 4f)
        close()
        moveTo(8f, 20f)
        lineTo(16f, 20f)
        moveTo(12f, 16f)
        lineTo(12f, 20f)
    }
}.build()

/// The first address without its port.
internal fun address(computer: ComputerInfo): String = computer.addrs.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: ""

/// "All computers" at the top of the sheet: a row like a computer's, the
/// accent when it is what home shows.
@Composable
private fun AllComputersRow(selected: Boolean, onClick: () -> Unit) {
    Row(
        Modifier
            .padding(start = 4.dp, end = 4.dp, bottom = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(if (selected) Ayu.row else Color.Transparent)
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .testTag("all-computers"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ComputerBadge(if (selected) Ayu.badge else Ayu.row, if (selected) Ayu.accent else Ayu.muted)
        Text(stringResource(R.string.all_computers), style = MaterialTheme.typography.bodyLarge)
    }
}
