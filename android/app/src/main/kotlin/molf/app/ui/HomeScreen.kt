package molf.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.HostInfo
import molf.core.HostKind
import molf.core.HostReason
import molf.core.SessionRow

/// Home (D149): the sessions of the current host, straight away —
/// there is no screen of hosts to pass through. The bar names the
/// host and, under it, one line: its link, else another host's
/// agent waiting, else its address. The name is always the switch: it
/// raises the list of hosts, which also holds Pair and Forget, so the
/// bar keeps "+" and ⋮, which leads to the phone's settings (D150, D214).
/// A host that stays out of reach, or no longer lets this phone in, is
/// the screen itself, an empty state in place of its rows (D342): its
/// sessions are of no use then. With none paired, the first-launch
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
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    onReorder: (String, SessionRow, Int) -> Unit,
    onSettings: () -> Unit = {},
    /// The list of hosts is up from the start: for the screenshots.
    sheetUp: Boolean = false,
    /// Try again on a host out of reach (D250).
    onRetry: (String) -> Unit = {},
    /// The Activity icon, in the bar before "+" (D342).
    activity: @Composable () -> Unit = {},
) {
    if (current == null) {
        ConnectScreen(onScan = onPair, onLink = onLink)
        return
    }
    var sheet by remember { mutableStateOf(sheetUp) }
    var forgetting by remember { mutableStateOf(false) }
    val connected = current.status.kind == HostKind.CONNECTED
    val menu = menuFor(current.id)
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
            Spacer(Modifier.width(4.dp))
            HostTitle(current, hosts, onClick = { sheet = true }, modifier = Modifier.weight(1f))
            activity()
            // A shell in the host's home, right away (MB-4).
            IconButton(onClick = onNew, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
            Overflow(onSettings)
        }
        if (current.status.reason == HostReason.AWAY || current.status.reason == HostReason.NOT_PAIRED) {
            Box(Modifier.weight(1f)) {
                HostEmptyState(current, onRetry = { onRetry(current.id) }, onPair = onPair, onChoose = { sheet = true })
            }
        } else {
            Spacer(Modifier.height(10.dp))
            HostSessions(current, connected, sessions, onOpen, menu, onReorder, Modifier.weight(1f))
        }
    }
    if (sheet) {
        HostsSheet(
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

/// The host's rows. While its link is down — its first seconds, before
/// the screen says it is out of reach — the list stays as last seen, but
/// dimmed. It takes the rest of the screen, not its rows' height: a held
/// row carried below the last one is drawn outside the rows and would be
/// cut off, and the bottom edge that scrolls the list is the screen's.
@Composable
private fun HostSessions(
    current: HostInfo,
    connected: Boolean,
    sessions: List<SessionRow>,
    onOpen: (String, SessionRow) -> Unit,
    menu: SessionMenu,
    onReorder: (String, SessionRow, Int) -> Unit,
    modifier: Modifier,
) {
    Column(modifier.alpha(if (connected) 1f else 0.45f)) {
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
            onReorder = { row, index -> onReorder(current.id, row, index) },
            modifier = Modifier.fillMaxSize(),
        )
    }
}

/// The host's name with ▾ and the line under it: the button that
/// raises the list of hosts, one host or many.
@Composable
private fun HostTitle(current: HostInfo, hosts: List<HostInfo>, onClick: () -> Unit, modifier: Modifier) {
    val others = hosts.filter { it.id != current.id && it.waiting > 0u }
    val kind = kindWord(current.status)
    val (line, color) = when {
        // The first seconds of a lost link, as a messenger says it under
        // the chat's name: a short drop is not worth more (D342).
        current.status.reason == HostReason.CONNECTING -> stringResource(R.string.host_connecting) to Ayu.muted
        kind != null -> kind
        others.size == 1 -> stringResource(R.string.waiting_elsewhere, others[0].name) to Ayu.orange
        others.size > 1 -> pluralStringResource(R.plurals.waiting_elsewhere_count, others.size, others.size) to Ayu.orange
        else -> address(current) to Ayu.cwd
    }
    Column(
        modifier
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClickLabel = stringResource(R.string.switch_host), onClick = onClick)
            .padding(horizontal = 8.dp)
            .testTag("switch-host"),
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

/// Forgetting asks: the host comes back only by pairing it again.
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
