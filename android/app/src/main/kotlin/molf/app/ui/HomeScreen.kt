package molf.app.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.layout.RowScope
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import molf.app.R
import molf.core.Current
import molf.core.ComputerInfo
import molf.core.ComputerAction
import molf.core.ComputerKind
import molf.core.ComputerReason
import molf.core.ComputerStatus
import molf.core.SessionRow

/// Home (D149): the sessions of the current computer, straight away —
/// there is no screen of computers to pass through. The bar names the
/// computer and, under it, one line: its link, else another computer's
/// agent waiting, else its address. The name is always the switch: it
/// raises the list of computers, which also holds Pair and Forget, so the
/// bar keeps "+" and ⋮, which leads to the phone's settings (D150, D214).
/// With none paired, the first-launch screen.
@Composable
fun HomeScreen(
    computers: List<ComputerInfo>,
    current: ComputerInfo?,
    sessions: List<SessionRow>,
    onChoose: (Current) -> Unit,
    onPair: () -> Unit,
    onLink: (String) -> Unit,
    onForget: (String) -> Unit,
    onNew: (String?) -> Unit,
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    onReorder: (String, SessionRow, Int, Boolean) -> Unit,
    /// Every computer's sessions, a section each (spec/remote.md RM16).
    all: Boolean = false,
    sessionsOf: (String) -> List<SessionRow> = { emptyList() },
    onSettings: () -> Unit = {},
    /// The list of computers is up from the start: for the screenshots.
    sheetUp: Boolean = false,
    /// Try again on a computer out of reach (D250).
    onRetry: (String) -> Unit = {},
    /// The computers a new session can open on, as the core says (S5).
    targets: List<String> = emptyList(),
    /// "All computers" is offered, as the core says (D149).
    allComputers: Boolean = false,
) {
    if (current == null && !all) {
        ConnectScreen(onScan = onPair, onLink = onLink)
        return
    }
    var sheet by remember { mutableStateOf(sheetUp) }
    var asking by remember { mutableStateOf(false) }
    if (all || current == null) {
        Column(Modifier.fillMaxSize().testTag("sessions")) {
            TopBar {
                Spacer(Modifier.width(4.dp))
                AllTitle(computers, onClick = { sheet = true }, modifier = Modifier.weight(1f))
                // Which computer the new session goes to is asked first.
                IconButton(onClick = { asking = true }, modifier = Modifier.testTag("new-session")) {
                    Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
                }
                Overflow(onSettings)
            }
            Spacer(Modifier.height(10.dp))
            AllSessions(computers, sessionsOf, onOpen = onOpen, menuFor = menuFor, modifier = Modifier.weight(1f))
        }
        if (sheet) {
            ComputersSheet(computers, null, allComputers, onPick = { sheet = false; onChoose(it) }, onPair = { sheet = false; onPair() }, onForget = {}, onDismiss = { sheet = false })
        }
        if (asking) {
            NewSessionOn(computers.filter { it.id in targets }, onPick = { asking = false; onNew(it) }, onDismiss = { asking = false })
        }
        return
    }
    var forgetting by remember { mutableStateOf(false) }
    val connected = current.status.kind == ComputerKind.CONNECTED
    val menu = menuFor(current.id)
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
            Spacer(Modifier.width(4.dp))
            ComputerTitle(current, computers, onClick = { sheet = true }, modifier = Modifier.weight(1f))
            // A shell in the computer's home, right away (MB-4).
            IconButton(onClick = { onNew(null) }, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
            Overflow(onSettings)
        }
        LineBanner(current, onRetry = { onRetry(current.id) }, onPair = onPair)
        Spacer(Modifier.height(10.dp))
        // No link: the list stays, as last seen, but dimmed. It takes the
        // rest of the screen, not its rows' height: a held row carried
        // below the last one is drawn outside the rows and would be cut
        // off, and the bottom edge that scrolls the list is the screen's.
        Column(Modifier.weight(1f).alpha(if (connected) 1f else 0.45f)) {
            if (sessions.isEmpty()) {
                Text(
                    stringResource(if (connected) R.string.no_sessions else R.string.no_sessions_yet),
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                )
            }
            SessionList(
                sessions,
                onOpen = { onOpen(current.id, it) },
                menu = menu,
                onReorder = { row, index, pinned -> onReorder(current.id, row, index, pinned) },
                modifier = Modifier.fillMaxSize(),
            )
        }
    }
    if (sheet) {
        ComputersSheet(
            computers,
            current,
            allComputers,
            onPick = {
                sheet = false
                onChoose(it)
            },
            onPair = {
                sheet = false
                onPair()
            },
            onForget = {
                sheet = false
                forgetting = true
            },
            onDismiss = { sheet = false },
        )
    }
    if (forgetting) {
        ForgetDialog(current, onDismiss = { forgetting = false }, onForget = {
            forgetting = false
            onForget(current.id)
        })
    }
}

/// The line to the current computer when it does not serve, as Android's
/// own "no connection" rows are: why, in one sentence, and the one thing to
/// do the core names — Try again for a computer out of reach (D250), Pair
/// again for one that no longer lets this phone in (D254, D260).
@Composable
private fun LineBanner(computer: ComputerInfo, onRetry: () -> Unit, onPair: () -> Unit) {
    val text = when (computer.status.reason) {
        ComputerReason.CONNECTED -> return
        ComputerReason.CONNECTING -> stringResource(R.string.computer_connecting_to, computer.name)
        ComputerReason.AWAY -> stringResource(R.string.computer_cant_reach_title, computer.name)
        ComputerReason.NOT_PAIRED -> stringResource(R.string.computer_not_paired_body, computer.name)
    }
    val action = when (computer.status.action) {
        ComputerAction.TRY_AGAIN -> stringResource(R.string.computer_try_again) to onRetry
        ComputerAction.PAIR_AGAIN -> stringResource(R.string.computer_pair_again) to onPair
        null -> null
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 20.dp, vertical = 4.dp).testTag("line-banner"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, style = MaterialTheme.typography.bodyMedium, color = Ayu.muted, modifier = Modifier.weight(1f))
        action?.let { (label, onClick) ->
            androidx.compose.material3.TextButton(onClick = onClick, modifier = Modifier.testTag("line-action")) {
                Text(label, color = Ayu.accent)
            }
        }
    }
}

/// The kind beside a computer when it is not simply there — Not connected
/// or Action needed, the window's words (D260) — and its colour: the
/// attention colour only for what the person has to settle.
@Composable
private fun kindWord(status: ComputerStatus): Pair<String, Color>? = when (status.kind) {
    ComputerKind.CONNECTED -> null
    ComputerKind.NOT_CONNECTED -> stringResource(R.string.computer_not_connected) to Ayu.muted
    ComputerKind.ACTION_NEEDED -> stringResource(R.string.computer_action_needed) to Ayu.orange
}

/// The computer's name with ▾ and the line under it: the button that
/// raises the list of computers, one computer or many.
@Composable
private fun ComputerTitle(current: ComputerInfo, computers: List<ComputerInfo>, onClick: () -> Unit, modifier: Modifier) {
    val others = computers.filter { it.id != current.id && it.waiting > 0u }
    val kind = kindWord(current.status)
    val (line, color) = when {
        kind != null -> kind
        others.size == 1 -> stringResource(R.string.waiting_elsewhere, others[0].name) to Ayu.orange
        others.size > 1 -> pluralStringResource(R.plurals.waiting_elsewhere_count, others.size, others.size) to Ayu.orange
        else -> address(current) to Ayu.cwd
    }
    Column(
        modifier
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClickLabel = stringResource(R.string.switch_computer), onClick = onClick)
            .padding(horizontal = 8.dp)
            .testTag("switch-computer"),
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                current.name,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = Ayu.muted, modifier = Modifier.size(18.dp))
        }
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("computer-line"))
    }
}

/// The list of computers, a sheet from the bottom as Google's account
/// switcher is: the current one on top, the others under it with the
/// line of their state in words, and Pair a computer last, as "Add
/// another account". Forget is rare and cannot be undone but by pairing
/// anew, so it waits behind the current one's dim ⋮ rather than taking
/// room of its own.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
private fun ComputersSheet(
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
private fun Overflow(onSettings: () -> Unit) {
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
private fun ComputerBadge(fill: Color, tint: Color) {
    Box(Modifier.size(40.dp).background(fill, CircleShape), contentAlignment = Alignment.Center) {
        Icon(ComputerIcon, contentDescription = null, tint = tint, modifier = Modifier.size(22.dp))
    }
}

@Composable
private fun RowScope.ComputerLines(computer: ComputerInfo, big: Boolean) {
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

/// Forgetting asks: the computer comes back only by pairing it again.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun ForgetDialog(computer: ComputerInfo, onDismiss: () -> Unit, onForget: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.forget_confirm_title, computer.name), style = MaterialTheme.typography.titleMedium) },
        text = { Text(stringResource(R.string.forget_confirm_body), style = MaterialTheme.typography.bodyMedium) },
        confirmButton = {
            TextButton(onClick = onForget, modifier = Modifier.testTag("forget-ok")) { Text(stringResource(R.string.forget), color = Ayu.red) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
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

/// The first launch, nothing paired: what the phone is for, the two
/// steps, and the camera only when asked for — no permission prompt
/// before the person chose to scan.
@Composable
private fun ConnectScreen(onScan: () -> Unit, onLink: (String) -> Unit) {
    val clipboard = LocalClipboardManager.current
    Column(Modifier.fillMaxSize().testTag("connect")) {
        TopBar {
            Spacer(Modifier.width(12.dp))
            Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium)
        }
        Column(
            Modifier.weight(1f).padding(horizontal = 28.dp),
            verticalArrangement = Arrangement.spacedBy(28.dp, Alignment.CenterVertically),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(R.string.connect_title), style = MaterialTheme.typography.titleMedium.copy(fontSize = 24.sp, lineHeight = 30.sp))
                Text(stringResource(R.string.connect_body), style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 22.sp), color = Ayu.muted)
            }
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                val command = stringResource(R.string.connect_step_open_command)
                val cli = stringResource(R.string.connect_step_open_cli)
                Step(1, marked(stringResource(R.string.connect_step_open, command, cli), command, cli))
                Step(2, AnnotatedString(stringResource(R.string.connect_step_scan)))
            }
        }
        Column(Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 28.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(
                onClick = onScan,
                colors = ButtonDefaults.buttonColors(containerColor = Ayu.accent, contentColor = Ayu.bg),
                modifier = Modifier.fillMaxWidth().height(48.dp).testTag("scan"),
            ) {
                Text(stringResource(R.string.scan_the_code), style = MaterialTheme.typography.titleMedium, color = Ayu.bg)
            }
            TextButton(onClick = { clipboard.getText()?.text?.let(onLink) }, modifier = Modifier.fillMaxWidth().height(48.dp).testTag("paste")) {
                Text(stringResource(R.string.paste_link), style = MaterialTheme.typography.bodyLarge)
            }
        }
    }
}

@Composable
private fun Step(number: Int, text: AnnotatedString) {
    Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Box(Modifier.size(24.dp).background(Ayu.row, RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            Text(number.toString(), style = MaterialTheme.typography.labelMedium.copy(fontSize = 13.sp), color = Ayu.accent)
        }
        Text(text, style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 22.sp))
    }
}

/// The sentence with the command's name in the accent and the command
/// line in the terminal's face: found where the translation put them.
private fun marked(sentence: String, command: String, cli: String): AnnotatedString = buildAnnotatedString {
    append(sentence)
    sentence.indexOf(command).takeIf { it >= 0 }?.let { addStyle(SpanStyle(color = Ayu.accent), it, it + command.length) }
    sentence.indexOf(cli).takeIf { it >= 0 }?.let { addStyle(SpanStyle(fontFamily = Lilex, fontSize = 13.sp, background = Ayu.row), it, it + cli.length) }
}

/// The first address without its port.
private fun address(computer: ComputerInfo): String = computer.addrs.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: ""

/// The bar while all computers are shown: the words, ▾, and under them
/// how many are reachable — or who is waiting.
@Composable
private fun AllTitle(computers: List<ComputerInfo>, onClick: () -> Unit, modifier: Modifier) {
    val waiting = computers.filter { it.waiting > 0u }
    val (line, color) = when {
        waiting.size == 1 -> stringResource(R.string.waiting_elsewhere, waiting[0].name) to Ayu.orange
        waiting.size > 1 -> pluralStringResource(R.plurals.waiting_elsewhere_count, waiting.size, waiting.size) to Ayu.orange
        else -> pluralStringResource(R.plurals.computers_count, computers.size, computers.size) to Ayu.cwd
    }
    Column(
        modifier
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClickLabel = stringResource(R.string.switch_computer), onClick = onClick)
            .padding(horizontal = 8.dp)
            .testTag("switch-computer"),
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.all_computers), style = MaterialTheme.typography.titleMedium, maxLines = 1)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = Ayu.muted, modifier = Modifier.size(18.dp))
        }
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("computer-line"))
    }
}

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

/// Every computer's sessions, a section each, as the desktop's list has
/// them: the computer's name and, beside it, its state in words; the
/// pinned rows first, a thin line, the others. A tap opens a session, its
/// ⋮ is its menu on its own computer. Moving rows is done in a computer's
/// own list: a row held here does nothing.
@Composable
private fun AllSessions(
    computers: List<ComputerInfo>,
    sessionsOf: (String) -> List<SessionRow>,
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    modifier: Modifier,
) {
    androidx.compose.foundation.lazy.LazyColumn(modifier.fillMaxWidth().testTag("all-sessions")) {
        computers.forEach { computer ->
            val rows = sessionsOf(computer.id)
            val pinned = rows.filter { it.pinned }
            val rest = rows.filter { !it.pinned }
            val menu = menuFor(computer.id)
            val away = computer.status.kind != ComputerKind.CONNECTED
            item(key = "computer-${computer.id}") { ComputerSection(computer) }
            items(pinned, key = { "${computer.id}-${it.id}" }) { row -> AllRow(row, away, onOpen = { onOpen(computer.id, row) }, menu = menu) }
            if (pinned.isNotEmpty() && rest.isNotEmpty()) {
                item(key = "line-${computer.id}") {
                    Box(Modifier.padding(horizontal = 20.dp, vertical = 4.dp).fillMaxWidth().height(1.dp).background(Ayu.border))
                }
            }
            items(rest, key = { "${computer.id}-${it.id}" }) { row -> AllRow(row, away, onOpen = { onOpen(computer.id, row) }, menu = menu) }
            item(key = "gap-${computer.id}") { Spacer(Modifier.height(10.dp)) }
        }
    }
}

/// A computer's head in the list of all: its name, and how it stands when
/// it is not simply there.
@Composable
private fun ComputerSection(computer: ComputerInfo) {
    val state = kindWord(computer.status)
    Row(
        Modifier.fillMaxWidth().height(32.dp).padding(horizontal = 20.dp).testTag("computer-section"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(computer.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        state?.let { (words, color) -> Text(words, style = MaterialTheme.typography.labelMedium, color = color, maxLines = 1) }
    }
}

@Composable
private fun androidx.compose.foundation.lazy.LazyItemScope.AllRow(session: SessionRow, away: Boolean, onOpen: () -> Unit, menu: SessionMenu) {
    Row(
        Modifier
            .animateItem()
            .padding(horizontal = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .alpha(if (away) 0.45f else 1f)
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClick = onOpen)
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

/// `+` while all computers are shown: which one the session goes to,
/// as a sheet of the reachable ones.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
private fun NewSessionOn(computers: List<ComputerInfo>, onPick: (String) -> Unit, onDismiss: () -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp),
        containerColor = Ayu.bar,
        scrimColor = Color(0x8C000000),
        modifier = Modifier.semantics { testTagsAsResourceId = true },
    ) {
        Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp).testTag("new-session-on")) {
            Text(
                stringResource(R.string.new_session_on),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
            computers.forEach { computer ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .clickable(onClick = { onPick(computer.id) })
                        .padding(horizontal = 12.dp, vertical = 6.dp)
                        .testTag("new-on-computer"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    ComputerBadge(Ayu.row, Ayu.muted)
                    ComputerLines(computer, big = false)
                }
            }
        }
    }
}

