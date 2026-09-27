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
import molf.core.HostInfo
import molf.core.HostState
import molf.core.SessionRow

/// Home (D149): the sessions of the current computer, straight away —
/// there is no screen of computers to pass through. The bar names the
/// computer and, under it, one line: its link, else another computer's
/// agent waiting, else its address. The name is always the switch: it
/// raises the list of computers, which also holds Pair and Forget, so the
/// bar keeps nothing but "+" (D150). With none paired, the first-launch
/// screen.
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
    var forgetting by remember { mutableStateOf(false) }
    val connected = current.state == HostState.CONNECTED
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
            Spacer(Modifier.width(4.dp))
            HostTitle(current, hosts, onClick = { sheet = true }, modifier = Modifier.weight(1f))
            // A shell in the computer's home, right away (MB-4).
            IconButton(onClick = onNew, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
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
    if (sheet) {
        ComputersSheet(
            hosts,
            current,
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

/// The computer's name with ▾ and the line under it: the button that
/// raises the list of computers, one computer or many.
@Composable
private fun HostTitle(current: HostInfo, hosts: List<HostInfo>, onClick: () -> Unit, modifier: Modifier) {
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
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("host-line"))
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
    hosts: List<HostInfo>,
    current: HostInfo,
    onPick: (String) -> Unit,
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
            CurrentComputer(current, onForget)
            hosts.filter { it.id != current.id }.forEach { host ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .clickable(onClick = { onPick(host.id) })
                        .padding(horizontal = 12.dp, vertical = 6.dp)
                        .testTag("host"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    ComputerBadge(Ayu.row, Ayu.muted)
                    ComputerLines(host, big = false)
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
private fun CurrentComputer(host: HostInfo, onForget: () -> Unit) {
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
        ComputerLines(host, big = true)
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

/// A computer's picture in a circle: the same shape for every one, so
/// the names are what tells them apart.
@Composable
private fun ComputerBadge(fill: Color, tint: Color) {
    Box(Modifier.size(40.dp).background(fill, CircleShape), contentAlignment = Alignment.Center) {
        Icon(ComputerIcon, contentDescription = null, tint = tint, modifier = Modifier.size(22.dp))
    }
}

@Composable
private fun RowScope.ComputerLines(host: HostInfo, big: Boolean) {
    val count = host.sessions.toInt()
    val (line, color) = when {
        host.state == HostState.OFFLINE -> stringResource(R.string.host_unreachable) to Ayu.muted
        host.state == HostState.CONNECTING -> stringResource(R.string.host_connecting) to Ayu.accent
        host.waiting > 0u -> pluralStringResource(R.plurals.waiting_sessions_count, count, count) to Ayu.orange
        else -> pluralStringResource(R.plurals.address_sessions_count, count, address(host), count) to Ayu.cwd
    }
    Column(Modifier.weight(1f)) {
        Text(
            host.name,
            style = if (big) MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp) else MaterialTheme.typography.bodyLarge,
            color = if (host.state == HostState.OFFLINE) Ayu.muted else Ayu.text,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/// Forgetting asks: the computer comes back only by pairing it again.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun ForgetDialog(host: HostInfo, onDismiss: () -> Unit, onForget: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.forget_confirm_title, host.name), style = MaterialTheme.typography.titleMedium) },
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
private fun address(host: HostInfo): String = host.addrs.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: ""
