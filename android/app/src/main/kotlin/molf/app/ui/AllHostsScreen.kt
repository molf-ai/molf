package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyItemScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Add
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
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
import molf.core.Current
import molf.core.SessionRow

/// Home while all hosts are shown (spec/remote.md RM16): every
/// host's sessions, a section each; "+" asks first which host the
/// session goes to.
@Composable
internal fun AllHostsScreen(
    hosts: List<HostInfo>,
    sessionsOf: (String) -> List<SessionRow>,
    onChoose: (Current) -> Unit,
    onPair: () -> Unit,
    onNew: (String?) -> Unit,
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    onSettings: () -> Unit,
    sheetUp: Boolean,
    targets: List<String>,
    allHosts: Boolean,
) {
    var sheet by remember { mutableStateOf(sheetUp) }
    var asking by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
            Spacer(Modifier.width(4.dp))
            AllTitle(hosts, onClick = { sheet = true }, modifier = Modifier.weight(1f))
            // Which host the new session goes to is asked first.
            IconButton(onClick = { asking = true }, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
            Overflow(onSettings)
        }
        Spacer(Modifier.height(10.dp))
        AllSessions(hosts, sessionsOf, onOpen = onOpen, menuFor = menuFor, modifier = Modifier.weight(1f))
    }
    if (sheet) {
        HostsSheet(hosts, null, allHosts, onPick = { sheet = false; onChoose(it) }, onPair = { sheet = false; onPair() }, onForget = {}, onDismiss = { sheet = false })
    }
    if (asking) {
        NewSessionOn(hosts.filter { it.id in targets }, onPick = { asking = false; onNew(it) }, onDismiss = { asking = false })
    }
}

/// The bar while all hosts are shown: the words, ▾, and under them
/// how many are reachable — or who is waiting.
@Composable
private fun AllTitle(hosts: List<HostInfo>, onClick: () -> Unit, modifier: Modifier) {
    val waiting = hosts.filter { it.waiting > 0u }
    val (line, color) = when {
        waiting.size == 1 -> stringResource(R.string.waiting_elsewhere, waiting[0].name) to Ayu.orange
        waiting.size > 1 -> pluralStringResource(R.plurals.waiting_elsewhere_count, waiting.size, waiting.size) to Ayu.orange
        else -> pluralStringResource(R.plurals.hosts_count, hosts.size, hosts.size) to Ayu.cwd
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
            Text(stringResource(R.string.all_hosts), style = MaterialTheme.typography.titleMedium, maxLines = 1)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null, tint = Ayu.muted, modifier = Modifier.size(18.dp))
        }
        Text(line, style = MaterialTheme.typography.bodySmall, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("host-line"))
    }
}

/// Every host's sessions, a section each, as the desktop's list has
/// them: the host's name and, beside it, its state in words; the
/// pinned rows first, a thin line, the others. A tap opens a session, its
/// ⋮ is its menu on its own host. Moving rows is done in a host's
/// own list: a row held here does nothing.
@Composable
private fun AllSessions(
    hosts: List<HostInfo>,
    sessionsOf: (String) -> List<SessionRow>,
    onOpen: (String, SessionRow) -> Unit,
    menuFor: (String) -> SessionMenu,
    modifier: Modifier,
) {
    LazyColumn(modifier.fillMaxWidth().testTag("all-sessions")) {
        hosts.forEach { host ->
            val rows = sessionsOf(host.id)
            val pinned = rows.filter { it.pinned }
            val rest = rows.filter { !it.pinned }
            val menu = menuFor(host.id)
            val away = host.status.kind != HostKind.CONNECTED
            item(key = "host-${host.id}") { HostSection(host) }
            items(pinned, key = { "${host.id}-${it.id}" }) { row -> AllRow(row, away, onOpen = { onOpen(host.id, row) }, menu = menu) }
            if (pinned.isNotEmpty() && rest.isNotEmpty()) {
                item(key = "line-${host.id}") {
                    Box(Modifier.padding(horizontal = 20.dp, vertical = 4.dp).fillMaxWidth().height(1.dp).background(Ayu.border))
                }
            }
            items(rest, key = { "${host.id}-${it.id}" }) { row -> AllRow(row, away, onOpen = { onOpen(host.id, row) }, menu = menu) }
            item(key = "gap-${host.id}") { Spacer(Modifier.height(10.dp)) }
        }
    }
}

/// A host's head in the list of all: its name, and how it stands when
/// it is not simply there.
@Composable
private fun HostSection(host: HostInfo) {
    val state = kindWord(host.status)
    Row(
        Modifier.fillMaxWidth().height(32.dp).padding(horizontal = 20.dp).testTag("host-section"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(host.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        state?.let { (words, color) -> Text(words, style = MaterialTheme.typography.labelMedium, color = color, maxLines = 1) }
    }
}

@Composable
private fun LazyItemScope.AllRow(session: SessionRow, away: Boolean, onOpen: () -> Unit, menu: SessionMenu) {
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

/// `+` while all hosts are shown: which one the session goes to,
/// as a sheet of the reachable ones.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
private fun NewSessionOn(hosts: List<HostInfo>, onPick: (String) -> Unit, onDismiss: () -> Unit) {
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
            hosts.forEach { host ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 56.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .clickable(onClick = { onPick(host.id) })
                        .padding(horizontal = 12.dp, vertical = 6.dp)
                        .testTag("new-on-host"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    HostBadge(Ayu.row, Ayu.muted)
                    HostLines(host, big = false)
                }
            }
        }
    }
}
