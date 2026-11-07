package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import molf.app.Outgoing
import molf.app.R
import molf.app.SendFailed
import molf.app.Sending
import molf.core.SessionRow

/// How long a file goes before its strip appears: a screenshot over a
/// good link is there sooner, and a strip that flashes is only noise.
private const val STRIP_AFTER_MS = 500L

/// Bytes as megabytes with one decimal: what the strip counts in.
internal fun megabytes(bytes: Long): String = String.format(java.util.Locale.ROOT, "%.1f", bytes / 1_000_000.0)

/// The Send to sheet (D315, story 7): what was shared, and the sessions of
/// the current host — the one opened last first, the rest in home's order.
@OptIn(ExperimentalMaterial3Api::class, ExperimentalComposeUiApi::class)
@Composable
fun SendToSheet(
    files: List<Outgoing>,
    hostName: String,
    sessions: List<SessionRow>,
    onPick: (SessionRow) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp),
        containerColor = Ayu.bar,
        scrimColor = Color(0x8C000000),
        modifier = Modifier.semantics { testTagsAsResourceId = true },
    ) {
        Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp).testTag("send-to")) {
            Text(
                stringResource(R.string.send_to, hostName),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
            val first = files.first()
            // The picture itself, when one was shared: what is being sent
            // is seen before a session is picked.
            val preview by androidx.compose.runtime.produceState<android.graphics.Bitmap?>(null, first) {
                value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { first.preview?.invoke() }
            }
            preview?.let { bitmap ->
                androidx.compose.foundation.Image(
                    bitmap.asImageBitmap(),
                    contentDescription = first.name,
                    contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                    modifier = Modifier.padding(horizontal = 12.dp).size(96.dp).clip(RoundedCornerShape(6.dp)).testTag("send-preview"),
                )
            }
            val what = if (files.size == 1) {
                if (first.size >= 0) stringResource(R.string.send_one_sized, first.name, megabytes(first.size)) else first.name
            } else {
                pluralStringResource(R.plurals.send_files, files.size, files.size)
            }
            Text(
                what,
                style = MaterialTheme.typography.bodySmall,
                color = Ayu.muted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 12.dp, end = 12.dp, bottom = 8.dp).testTag("send-what"),
            )
            if (sessions.isEmpty()) {
                Text(
                    stringResource(R.string.no_sessions),
                    style = MaterialTheme.typography.bodyMedium,
                    color = Ayu.dim,
                    modifier = Modifier.padding(12.dp),
                )
            }
            LazyColumn(Modifier.heightIn(max = 420.dp)) {
                items(sessions, key = { it.id.toLong() }) { session ->
                    Box(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 52.dp)
                            .clickable { onPick(session) }
                            .padding(horizontal = 12.dp, vertical = 6.dp)
                            .testTag("send-to-session"),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        Text(session.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}

/// The file going now, above the keys (mockup «Files · phone»): what it is,
/// a bar, "Sending… 1.2 of 3.4 MB", and a cross that stops it — once it
/// has gone on for half a second.
@Composable
fun SendingStrip(sending: Sending, onStop: () -> Unit) {
    var shown by remember(sending.name) { mutableStateOf(false) }
    LaunchedEffect(sending.name) {
        delay(STRIP_AFTER_MS)
        shown = true
    }
    if (!shown) return
    Row(
        Modifier.fillMaxWidth().height(56.dp).background(Ayu.bar).padding(start = 12.dp, end = 4.dp).testTag("sending"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        PictureMark()
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(sending.name, style = MaterialTheme.typography.bodySmall, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            LinearProgressIndicator(
                progress = { if (sending.size > 0) sending.taken.toFloat() / sending.size else 0f },
                modifier = Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)),
                color = Ayu.accent,
                trackColor = Ayu.border,
                drawStopIndicator = {},
                gapSize = 0.dp,
            )
            Text(
                stringResource(R.string.sending, megabytes(sending.taken), megabytes(sending.size)),
                style = MaterialTheme.typography.labelSmall,
                fontSize = 12.sp,
                color = Ayu.muted,
            )
        }
        IconButton(onClick = onStop, modifier = Modifier.size(48.dp).testTag("sending-stop")) {
            Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.sending_stop), tint = Ayu.text)
        }
    }
}

/// A picture's mark in a square: a frame, the sun, a hill.
@Composable
private fun PictureMark() {
    Box(Modifier.size(40.dp).background(Color(0xFF2A3140), RoundedCornerShape(4.dp)), contentAlignment = Alignment.Center) {
        androidx.compose.foundation.Canvas(Modifier.size(20.dp)) {
            val stroke = androidx.compose.ui.graphics.drawscope.Stroke(width = 2.dp.toPx())
            val tint = Color(0xFF8A909A)
            val u = size.width / 24f
            drawRoundRect(tint, topLeft = androidx.compose.ui.geometry.Offset(3 * u, 3 * u), size = androidx.compose.ui.geometry.Size(18 * u, 18 * u), cornerRadius = androidx.compose.ui.geometry.CornerRadius(2 * u), style = stroke)
            drawCircle(tint, radius = 2 * u, center = androidx.compose.ui.geometry.Offset(9 * u, 9 * u), style = stroke)
            drawLine(tint, androidx.compose.ui.geometry.Offset(21 * u, 15 * u), androidx.compose.ui.geometry.Offset(16 * u, 10.5f * u), strokeWidth = 2.dp.toPx())
            drawLine(tint, androidx.compose.ui.geometry.Offset(16 * u, 10.5f * u), androidx.compose.ui.geometry.Offset(6 * u, 21 * u), strokeWidth = 2.dp.toPx())
        }
    }
}

/// A batch that did not arrive (story 11): a Snackbar over the keys, with
/// Retry; it stays until Retry, or until the terminal is left.
@Composable
fun SendFailedBar(failed: SendFailed, onRetry: () -> Unit) {
    Box(Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 8.dp)) {
        Row(
            Modifier
                .fillMaxWidth()
                .background(Ayu.text, RoundedCornerShape(4.dp))
                .padding(start = 16.dp, end = 8.dp, top = 6.dp, bottom = 6.dp)
                .testTag("send-failed"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                if (failed.hostName.isEmpty()) stringResource(R.string.send_failed_here, failed.name) else stringResource(R.string.send_failed, failed.name, failed.hostName),
                style = MaterialTheme.typography.bodyMedium,
                color = Color(0xFF1F2430),
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onRetry, modifier = Modifier.testTag("send-retry")) {
                Text(stringResource(R.string.retry), color = Color(0xFF1A6FB0), fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold)
            }
        }
    }
}
