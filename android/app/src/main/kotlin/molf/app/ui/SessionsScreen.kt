package molf.app.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.HostInfo
import molf.core.SessionRow

/// The Sessions screen (mockup 2): the host in the bar, then Pinned and
/// Sessions as the desktop's list has them (D115), each row with the
/// agent's dot, the name and the folder.
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SessionsScreen(
    host: HostInfo?,
    sessions: List<SessionRow>,
    onBack: () -> Unit,
    onOpen: (SessionRow) -> Unit,
    onNew: () -> Unit,
    onActions: (SessionRow) -> Unit,
) {
    val pinned = sessions.filter { it.pinned }
    val rest = sessions.filter { !it.pinned }
    Column(Modifier.fillMaxSize().testTag("sessions")) {
        TopBar {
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
            // A shell in the host's home, right away (MB-4).
            IconButton(onClick = onNew, modifier = Modifier.testTag("new-session")) {
                Icon(Icons.Filled.Add, contentDescription = stringResource(R.string.new_session), tint = Ayu.text)
            }
        }
        Spacer(Modifier.height(10.dp))
        LazyColumn {
            if (pinned.isNotEmpty()) {
                item { Section(stringResource(R.string.pinned), pinned.size) }
                items(pinned, key = { it.id.toLong() }) { SessionRowView(it, onOpen = { onOpen(it) }, onActions = { onActions(it) }) }
                item { Spacer(Modifier.height(10.dp)) }
            }
            item { Section(stringResource(R.string.sessions), rest.size) }
            if (sessions.isEmpty()) {
                item {
                    Text(
                        stringResource(R.string.no_sessions),
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
            }
            items(rest, key = { it.id.toLong() }) { SessionRowView(it, onOpen = { onOpen(it) }, onActions = { onActions(it) }) }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRowView(session: SessionRow, onOpen: () -> Unit, onActions: () -> Unit) {
    Row(
        Modifier
            .padding(horizontal = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .background(Ayu.bg, RoundedCornerShape(6.dp))
            .combinedClickable(onClick = onOpen, onLongClick = onActions)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .testTag("session"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AgentDotView(session.agent)
        Spacer(Modifier.width(12.dp))
        TwoLines(session.name, session.cwd)
    }
}
