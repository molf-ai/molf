package molf.app.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.HostInfo
import molf.core.HostState

/// The Computers screen (mockup 1): every paired daemon with a dot of its
/// connection, its first address and its session count; agents waiting
/// for an answer as an orange ring with a number. A long press offers
/// Forget (MB4).
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun HostsScreen(
    hosts: List<HostInfo>,
    onOpen: (String) -> Unit,
    onPair: () -> Unit,
    onForget: (String) -> Unit,
) {
    Column(Modifier.fillMaxSize().testTag("hosts")) {
        TopBar {
            Spacer(Modifier.width(16.dp))
            Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            IconButton(onClick = onPair, modifier = Modifier.testTag("pair")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.pair_a_computer), tint = Ayu.text)
            }
        }
        Spacer(Modifier.height(10.dp))
        Section(stringResource(R.string.computers), hosts.size)
        if (hosts.isEmpty()) {
            Text(
                stringResource(R.string.no_computers),
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
            )
        }
        LazyColumn {
            items(hosts, key = { it.id }) { host ->
                HostRow(host, onOpen = { onOpen(host.id) }, onForget = { onForget(host.id) })
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun HostRow(host: HostInfo, onOpen: () -> Unit, onForget: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val connected = host.state == HostState.CONNECTED
    val addr = host.addrs.firstOrNull()?.substringBeforeLast(':')?.trim('[', ']') ?: ""
    val under = when (host.state) {
        HostState.CONNECTED -> stringResource(
            R.string.host_connected,
            addr,
            pluralStringResource(R.plurals.sessions_count, host.sessions.toInt(), host.sessions.toInt()),
        )
        HostState.CONNECTING -> stringResource(R.string.host_connecting, addr)
        HostState.OFFLINE -> stringResource(R.string.host_unreachable, addr)
    }
    Box(Modifier.padding(horizontal = 8.dp)) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .background(if (connected) Ayu.row else Ayu.bg, RoundedCornerShape(6.dp))
                .combinedClickable(onClick = onOpen, onLongClick = { menu = true })
                .padding(horizontal = 12.dp, vertical = 6.dp)
                .testTag("host"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            when (host.state) {
                HostState.CONNECTED -> Dot(Ayu.green, hollow = false, thick = false)
                HostState.CONNECTING -> Dot(Ayu.accent, hollow = true, thick = false)
                HostState.OFFLINE -> Dot(Ayu.dim, hollow = true, thick = false)
            }
            Spacer(Modifier.width(12.dp))
            TwoLines(host.name, under, dim = !connected)
            if (host.waiting > 0u) {
                Spacer(Modifier.width(12.dp))
                Dot(Ayu.orange, hollow = true, thick = true)
                Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.waiting_count, host.waiting.toInt()), style = MaterialTheme.typography.bodySmall, color = Ayu.orange)
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.forget)) },
                onClick = {
                    menu = false
                    onForget()
                },
                modifier = Modifier.testTag("forget"),
            )
        }
    }
}
