package molf.app.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Check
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
import molf.core.HostInfo
import molf.core.HostState
import molf.core.SessionRow

/// Home (D149): the sessions of the current computer, straight away —
/// there is no screen of computers to pass through. The bar names the
/// computer and, under it, one line: its link, else another computer's
/// agent waiting, else its address. With more than one paired the name
/// drops the list of computers; with none, the first-launch screen.
@Composable
fun HomeScreen(
    hosts: List<HostInfo>,
    current: HostInfo?,
    sessions: List<SessionRow>,
    onChoose: (String) -> Unit,
    onPair: () -> Unit,
    onLink: (String) -> Unit,
    onForget: (String) -> Unit,
    onNew: () -> Unit,
    onOpen: (SessionRow) -> Unit,
    menu: SessionMenu,
    onReorder: (SessionRow, Int, Boolean) -> Unit,
    /// The list of computers is up from the start: for the screenshots.
    computers: Boolean = false,
) {
    if (current == null) {
        ConnectScreen(onScan = onPair, onLink = onLink)
        return
    }
    var sheet by remember { mutableStateOf(computers) }
    val several = hosts.size > 1
    val connected = current.state == HostState.CONNECTED
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
            Spacer(Modifier.width(4.dp))
            HostTitle(
                current,
                hosts,
                several,
                onClick = { sheet = true },
                modifier = Modifier.weight(1f),
            )
            // A shell in the computer's home, right away (MB-4).
            IconButton(onClick = onNew, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
            HomeMenu(current, onPair = onPair, onForget = { onForget(current.id) })
        }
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
            SessionList(sessions, onOpen = onOpen, menu = menu, onReorder = onReorder, modifier = Modifier.fillMaxSize())
        }
    }
    if (sheet && several) {
        ComputersSheet(
            hosts,
            current.id,
            onPick = {
                sheet = false
                onChoose(it)
            },
            onPair = {
                sheet = false
                onPair()
            },
            onDismiss = { sheet = false },
        )
    }
}

/// The computer's name and the line under it. With several paired it is
/// a button with ▾ that drops the list of computers.
@Composable
private fun HostTitle(current: HostInfo, hosts: List<HostInfo>, several: Boolean, onClick: () -> Unit, modifier: Modifier) {
    val others = hosts.filter { it.id != current.id && it.waiting > 0u }
    val (line, color) = when {
        current.state == HostState.CONNECTING -> stringResource(R.string.host_connecting) to Ayu.accent
        current.state == HostState.OFFLINE -> stringResource(R.string.host_unreachable) to Ayu.muted
        others.size == 1 -> stringResource(R.string.waiting_elsewhere, others[0].name) to Ayu.orange
        others.size > 1 -> pluralStringResource(R.plurals.waiting_elsewhere_count, others.size, others.size) to Ayu.orange
        else -> address(current) to Ayu.cwd
    }
    Column(
        modifier
            .heightIn(min = 48.dp)
            .then(
                if (several) {
                    Modifier.clickable(onClickLabel = stringResource(R.string.switch_computer), onClick = onClick).testTag("switch-computer")
                } else {
                    Modifier
                },
            )
            .padding(horizontal = 8.dp),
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
            if (several) Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = Ayu.muted, modifier = Modifier.size(18.dp))
        }
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("host-line"))
    }
}

/// The bar's ⋮: pairing another computer and forgetting this one.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun HomeMenu(current: HostInfo, onPair: () -> Unit, onForget: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, modifier = Modifier.testTag("more")) {
            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more), tint = Ayu.text)
        }
        DropdownMenu(
            expanded = open,
            onDismissRequest = { open = false },
            shape = RoundedCornerShape(6.dp),
            containerColor = Ayu.row,
            border = BorderStroke(1.dp, Ayu.keyBorder),
            modifier = Modifier.width(230.dp).semantics { testTagsAsResourceId = true },
        ) {
            MenuItem(stringResource(R.string.pair_a_computer), "pair") {
                open = false
                onPair()
            }
            MenuItem(stringResource(R.string.forget_host, current.name), "forget") {
                open = false
                onForget()
            }
        }
    }
}

@Composable
private fun MenuItem(label: String, tag: String, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().height(48.dp).clickable(onClick = onClick).padding(horizontal = 16.dp).testTag(tag),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/// The list of computers, a sheet from the bottom as Gmail's accounts
/// are: each with the line of its state, a check at the current one,
/// and Pair a computer under them. Statuses are words, not dots.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
private fun ComputersSheet(hosts: List<HostInfo>, current: String, onPick: (String) -> Unit, onPair: () -> Unit, onDismiss: () -> Unit) {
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
        Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp).testTag("computers")) {
            Box(Modifier.height(32.dp).padding(horizontal = 12.dp), contentAlignment = Alignment.CenterStart) {
                Text(stringResource(R.string.computers), style = MaterialTheme.typography.labelMedium)
            }
            hosts.forEach { host -> ComputerRow(host, host.id == current, onClick = { onPick(host.id) }) }
            Box(Modifier.padding(horizontal = 12.dp, vertical = 6.dp).fillMaxWidth().height(1.dp).background(Ayu.border))
            Box(
                Modifier.fillMaxWidth().height(48.dp).clickable(onClick = onPair).padding(horizontal = 12.dp).testTag("sheet-pair"),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(stringResource(R.string.pair_a_computer), style = MaterialTheme.typography.bodyLarge, color = Ayu.accent)
            }
        }
    }
}

@Composable
private fun ComputerRow(host: HostInfo, current: Boolean, onClick: () -> Unit) {
    val count = host.sessions.toInt()
    val (line, color) = when {
        host.state == HostState.OFFLINE -> stringResource(R.string.host_unreachable) to Ayu.muted
        host.state == HostState.CONNECTING -> stringResource(R.string.host_connecting) to Ayu.accent
        host.waiting > 0u -> pluralStringResource(R.plurals.waiting_sessions_count, count, count) to Ayu.orange
        else -> pluralStringResource(R.plurals.sessions_count, count, count) to Ayu.cwd
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .background(if (current) Ayu.row else Color.Transparent, RoundedCornerShape(6.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .testTag("host"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                host.name,
                style = MaterialTheme.typography.bodyLarge,
                color = if (host.state == HostState.OFFLINE) Ayu.muted else Ayu.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (current) Icon(Icons.Filled.Check, contentDescription = stringResource(R.string.current_computer), tint = Ayu.accent, modifier = Modifier.size(20.dp))
    }
}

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
private fun address(host: HostInfo): String = host.addrs.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: ""
