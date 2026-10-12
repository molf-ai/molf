package molf.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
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
import molf.core.HostAction
import molf.core.HostInfo
import molf.core.HostKind
import molf.core.HostReason
import molf.core.Current
import molf.core.SessionRow

/// Home (D149): the sessions of the current host, straight away —
/// there is no screen of hosts to pass through. The bar names the
/// host and, under it, one line: its link, else another host's
/// agent waiting, else its address. The name is always the switch: it
/// raises the list of hosts, which also holds Pair and Forget, so the
/// bar keeps "+" and ⋮, which leads to the phone's settings (D150, D214).
/// With none paired, the first-launch screen; with all hosts shown,
/// their sessions together.
@Composable
fun HomeScreen(
    hosts: List<HostInfo>,
    current: HostInfo?,
    sessions: List<SessionRow>,
    onChoose: (Current) -> Unit,
    onPair: () -> Unit,
    onLink: (String) -> Unit,
    onForget: (String) -> Unit,
    onNew: (String?) -> Unit,
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    onReorder: (String, SessionRow, Int, Boolean) -> Unit,
    /// Every host's sessions, a section each (spec/remote.md RM16).
    all: Boolean = false,
    sessionsOf: (String) -> List<SessionRow> = { emptyList() },
    onSettings: () -> Unit = {},
    /// The list of hosts is up from the start: for the screenshots.
    sheetUp: Boolean = false,
    /// Try again on a host out of reach (D250).
    onRetry: (String) -> Unit = {},
    /// The hosts a new session can open on, as the core says (S5).
    targets: List<String> = emptyList(),
    /// "All hosts" is offered, as the core says (D149).
    allHosts: Boolean = false,
) {
    if (current == null && !all) {
        ConnectScreen(onScan = onPair, onLink = onLink)
        return
    }
    if (all || current == null) {
        AllHostsScreen(hosts, sessionsOf, onChoose, onPair, onNew, onOpen, menuFor, onSettings, sheetUp, targets, allHosts)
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
            // A shell in the host's home, right away (MB-4).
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
        HostsSheet(
            hosts,
            current,
            allHosts,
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

/// The link to the current host when it does not serve, as Android's
/// own "no connection" rows are: why, in one sentence, and the one thing to
/// do the core names — Try again for a host out of reach (D250), Pair
/// again for one that no longer lets this phone in (D254, D260).
@Composable
private fun LineBanner(host: HostInfo, onRetry: () -> Unit, onPair: () -> Unit) {
    val text = when (host.status.reason) {
        HostReason.CONNECTED -> return
        HostReason.CONNECTING -> stringResource(R.string.host_connecting_to, host.name)
        HostReason.AWAY -> stringResource(R.string.host_cant_reach_title, host.name)
        HostReason.NOT_PAIRED -> stringResource(R.string.host_not_paired_body, host.name)
    }
    val action = when (host.status.action) {
        HostAction.TRY_AGAIN -> stringResource(R.string.host_try_again) to onRetry
        HostAction.PAIR_AGAIN -> stringResource(R.string.host_pair_again) to onPair
        null -> null
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 20.dp, vertical = 4.dp).testTag("line-banner"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text, style = MaterialTheme.typography.bodyMedium, color = Ayu.muted, modifier = Modifier.weight(1f))
        action?.let { (label, onClick) ->
            TextButton(onClick = onClick, modifier = Modifier.testTag("line-action")) {
                Text(label, color = Ayu.accent)
            }
        }
    }
}

/// The host's name with ▾ and the line under it: the button that
/// raises the list of hosts, one host or many.
@Composable
private fun HostTitle(current: HostInfo, hosts: List<HostInfo>, onClick: () -> Unit, modifier: Modifier) {
    val others = hosts.filter { it.id != current.id && it.waiting > 0u }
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
