package molf.app.ui

import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.ActivityAct
import molf.core.ActivityEntry
import molf.core.ActivityKind
import molf.core.ActivityWhat
import molf.core.HostInfo
import molf.core.HostReason
import molf.core.RefusedCall
import molf.core.VoiceTrouble

// Everything the phone tells the person beside a terminal: the
// core's Activity entries, drawn in the places Android has for them — an
// icon in the bar for tasks and failures, a bottom sheet listing every
// entry with one action on the right, and Snackbars for what pops up once.
// The words are here, one whole string per message.

/// The colour of a kind: one meaning everywhere — grey a wait, blue work
/// under way, orange only you can settle it, red a try that failed.
internal fun kindColor(kind: ActivityKind): Color = when (kind) {
    ActivityKind.NOTE -> Ayu.muted
    ActivityKind.PROGRESS -> Ayu.accent
    ActivityKind.ACTION -> Ayu.orange
    ActivityKind.FAILURE -> Ayu.red
}

/// Entries the icon speaks for. A host's own standing is said on the host
/// — under its name, or as the screen itself — so it does not light the
/// icon too; it is still in the sheet.
private fun lit(entries: List<ActivityEntry>) = entries.filter { it.what !is ActivityWhat.Host }

/// The icon in the bar, as Google Photos rings an avatar while it backs
/// up: an arrow with a ring of the task's progress around it; red when a
/// try failed, orange when only the person can settle something. Nothing
/// while there is no task and no failure.
@Composable
fun ActivityButton(entries: List<ActivityEntry>, onClick: () -> Unit) {
    val shown = lit(entries)
    if (shown.isEmpty()) return
    val worst = shown.maxOf { it.kind }
    val color = kindColor(worst)
    val task = shown.firstOrNull { it.kind == ActivityKind.PROGRESS }
    val label = stringResource(R.string.activity)
    IconButton(onClick = onClick, modifier = Modifier.semantics { contentDescription = label }.testTag("activity")) {
        Box(Modifier.size(28.dp), contentAlignment = Alignment.Center) {
            val total = task?.total
            when {
                task != null && total != null && total > 0u -> CircularProgressIndicator(
                    progress = { (task.done.toDouble() / total.toDouble()).toFloat().coerceIn(0f, 1f) },
                    modifier = Modifier.size(26.dp),
                    color = color,
                    trackColor = Ayu.border,
                    strokeWidth = 2.5.dp,
                    strokeCap = StrokeCap.Round,
                )
                task != null -> CircularProgressIndicator(Modifier.size(26.dp), color = color, trackColor = Ayu.border, strokeWidth = 2.5.dp)
                else -> CircularProgressIndicator(progress = { 1f }, modifier = Modifier.size(26.dp), color = color, strokeWidth = 2.dp)
            }
            UpArrow(color, Modifier.size(12.dp))
        }
    }
}

/// An arrow up, drawn: the core icon set has none.
@Composable
private fun UpArrow(color: Color, modifier: Modifier) {
    Canvas(modifier) {
        val w = 2.dp.toPx()
        val mid = size.width / 2
        drawLine(color, Offset(mid, size.height), Offset(mid, 0f), strokeWidth = w, cap = StrokeCap.Round)
        drawLine(color, Offset(mid, 0f), Offset(mid - size.width * 0.38f, size.height * 0.38f), strokeWidth = w, cap = StrokeCap.Round)
        drawLine(color, Offset(mid, 0f), Offset(mid + size.width * 0.38f, size.height * 0.38f), strokeWidth = w, cap = StrokeCap.Round)
    }
}

/// The list, as a bottom sheet of ordinary Material rows: what, where, a
/// bar for a task, and one action on the right — two for a failure, its
/// Retry and a cross.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
fun ActivitySheet(
    entries: List<ActivityEntry>,
    several: Boolean,
    onAct: (ActivityEntry, ActivityAct) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
        shape = RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp),
        containerColor = Ayu.bar,
        scrimColor = Color(0x8C000000),
        modifier = Modifier.semantics { testTagsAsResourceId = true },
    ) {
        Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp).testTag("activity-sheet")) {
            Text(
                stringResource(R.string.activity),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
            if (entries.isEmpty()) {
                Text(
                    stringResource(R.string.activity_empty),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Ayu.dim,
                    modifier = Modifier.padding(12.dp),
                )
            }
            LazyColumn(Modifier.heightIn(max = 480.dp)) {
                items(entries, key = { it.seq.toLong() }) { entry -> ActivityRow(entry, several, onAct) }
            }
        }
    }
}

@Composable
private fun ActivityRow(entry: ActivityEntry, several: Boolean, onAct: (ActivityEntry, ActivityAct) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 12.dp, end = 4.dp, top = 6.dp, bottom = 6.dp).testTag("activity-row"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        KindIcon(entry)
        Column(Modifier.weight(1f)) {
            Text(
                activityTitle(entry, several),
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            where(entry)?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            val total = entry.total
            if (entry.kind == ActivityKind.PROGRESS && total != null && total > 0u) {
                Spacer(Modifier.height(6.dp))
                LinearProgressIndicator(
                    progress = { (entry.done.toDouble() / total.toDouble()).toFloat().coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth().height(3.dp),
                    color = Ayu.accent,
                    trackColor = Ayu.border,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    stringResource(R.string.activity_bytes, megabytes(entry.done.toLong()), megabytes(total.toLong())),
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("activity-bytes"),
                )
            }
        }
        for (act in entry.acts) {
            if (act == ActivityAct.DISMISS) {
                IconButton(onClick = { onAct(entry, act) }, modifier = Modifier.testTag("activity-dismiss")) {
                    Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.dismiss), tint = Ayu.muted)
                }
            } else {
                TextButton(onClick = { onAct(entry, act) }, modifier = Modifier.testTag("activity-act")) {
                    Text(actLabel(act), color = if (act == ActivityAct.STOP) Ayu.red else Ayu.accent)
                }
            }
        }
    }
}

/// The kind's mark at the start of a row: a ring for a task, ⓘ a note,
/// △ only you, ⊗ a failure.
@Composable
private fun KindIcon(entry: ActivityEntry) {
    val color = kindColor(entry.kind)
    Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
        when (entry.kind) {
            ActivityKind.PROGRESS -> {
                CircularProgressIndicator(Modifier.size(20.dp), color = color, trackColor = Ayu.border, strokeWidth = 2.dp)
                UpArrow(color, Modifier.size(9.dp))
            }
            ActivityKind.NOTE -> Icon(Icons.Filled.Info, contentDescription = null, tint = color, modifier = Modifier.size(20.dp))
            ActivityKind.ACTION -> Icon(Icons.Filled.Warning, contentDescription = null, tint = color, modifier = Modifier.size(20.dp))
            ActivityKind.FAILURE -> Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(progress = { 1f }, modifier = Modifier.size(20.dp), color = color, strokeWidth = 2.dp)
                Icon(Icons.Filled.Close, contentDescription = null, tint = color, modifier = Modifier.size(13.dp))
            }
        }
    }
}

/// Where it is: the host, and the session when it is about one.
@Composable
private fun where(entry: ActivityEntry): String? {
    val host = entry.hostName
    val session = entry.sessionName
    return when {
        host != null && session != null -> stringResource(R.string.activity_where, host, session)
        session != null -> session
        entry.what is ActivityWhat.Host -> null
        else -> host
    }
}

@Composable
internal fun actLabel(act: ActivityAct): String = stringResource(
    when (act) {
        ActivityAct.TRY_AGAIN -> R.string.host_try_now
        ActivityAct.PAIR_AGAIN -> R.string.host_pair_again
        ActivityAct.RETRY -> R.string.retry
        ActivityAct.STOP -> R.string.stop
        ActivityAct.DISMISS -> R.string.dismiss
    },
)

/// What an entry says, as one sentence. One about a host's daemon names
/// the host while there are several; each variant is a whole
/// string.
@Composable
internal fun activityTitle(entry: ActivityEntry, several: Boolean): String {
    val host = entry.hostName ?: ""
    return when (val what = entry.what) {
        is ActivityWhat.Host -> when (what.reason) {
            HostReason.CONNECTED, HostReason.CONNECTING -> stringResource(R.string.host_connecting_to, host)
            HostReason.AWAY -> stringResource(R.string.host_cant_reach, host)
            HostReason.NOT_PAIRED -> stringResource(R.string.host_not_let_in, host)
        }
        is ActivityWhat.Sending -> stringResource(R.string.activity_sending, what.name)
        is ActivityWhat.NotSent -> when {
            what.unreadable -> stringResource(R.string.send_unreadable, what.name)
            host.isEmpty() -> stringResource(R.string.send_failed_here, what.name)
            else -> stringResource(R.string.send_failed, what.name, host)
        }
        is ActivityWhat.Voice -> voiceWords(what.trouble, host.takeIf { several && it.isNotEmpty() })
        is ActivityWhat.Refused -> stringResource(
            when (what.call) {
                RefusedCall.INPUT -> R.string.notice_input_rejected
                RefusedCall.NO_SUCH_SESSION -> R.string.notice_no_such_session
                RefusedCall.SELECTION_MOVED -> R.string.notice_stale
                RefusedCall.COPY -> R.string.notice_copy_failed
                RefusedCall.RENAME -> R.string.notice_rename_refused
                RefusedCall.STOP -> R.string.notice_stop_refused
                RefusedCall.SPAWN -> R.string.notice_spawn_failed
                RefusedCall.SHOW -> R.string.notice_not_shown
            },
        )
    }
}

/// How a dictation ended. One about the hearer's daemon names it when
/// `daemonOn` is given — while there are several hosts.
@Composable
internal fun voiceWords(trouble: VoiceTrouble, daemonOn: String?): String {
    if (daemonOn != null) {
        when (trouble) {
            VoiceTrouble.NO_API_KEY -> return stringResource(R.string.voice_no_api_key_on, daemonOn)
            VoiceTrouble.DISABLED -> return stringResource(R.string.voice_disabled_on, daemonOn)
            else -> {}
        }
    }
    return stringResource(
        when (trouble) {
            VoiceTrouble.NOTHING_HEARD -> R.string.voice_nothing_heard
            VoiceTrouble.TERMINAL_GONE -> R.string.voice_terminal_gone
            VoiceTrouble.NO_API_KEY -> R.string.voice_no_api_key
            VoiceTrouble.DISABLED -> R.string.voice_disabled
            VoiceTrouble.TOO_LONG -> R.string.voice_too_long
            VoiceTrouble.REFUSED -> R.string.voice_refused
            VoiceTrouble.FAILED -> R.string.voice_failed
        },
    )
}

/// The screen of a host home cannot use: one that stays out of
/// reach, or no longer lets this phone in. Sessions there are of no use,
/// so the screen is the matter, as an empty state is — an icon, what
/// happened, one sentence of why, the one thing to do, and a way to
/// another computer.
@Composable
fun HostEmptyState(host: HostInfo, onRetry: () -> Unit, onPair: () -> Unit, onChoose: () -> Unit) {
    val notPaired = host.status.reason == HostReason.NOT_PAIRED
    Column(
        Modifier.fillMaxSize().padding(horizontal = 32.dp).testTag("host-empty"),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        HostBadge(Ayu.row, if (notPaired) Ayu.orange else Ayu.muted)
        Spacer(Modifier.height(16.dp))
        Text(
            stringResource(if (notPaired) R.string.host_not_let_in else R.string.host_cant_reach, host.name),
            style = MaterialTheme.typography.titleMedium,
            textAlign = TextAlign.Center,
            modifier = Modifier.testTag("host-empty-title"),
        )
        Spacer(Modifier.height(8.dp))
        Text(
            stringResource(if (notPaired) R.string.host_not_let_in_body else R.string.host_cant_reach_body, host.name),
            style = MaterialTheme.typography.bodyMedium,
            textAlign = TextAlign.Center,
            modifier = Modifier.widthIn(max = 320.dp),
        )
        Spacer(Modifier.height(20.dp))
        Button(
            onClick = if (notPaired) onPair else onRetry,
            colors = ButtonDefaults.buttonColors(containerColor = Ayu.accent, contentColor = Ayu.bg),
            modifier = Modifier.testTag("host-empty-action"),
        ) {
            // The typography carries its own colour, which would win over
            // the button's content colour.
            Text(stringResource(if (notPaired) R.string.host_pair_again else R.string.host_try_now), color = Ayu.bg)
        }
        TextButton(onClick = onChoose, modifier = Modifier.testTag("host-empty-choose")) {
            Text(stringResource(R.string.choose_another_host), color = Ayu.accent)
        }
    }
}
