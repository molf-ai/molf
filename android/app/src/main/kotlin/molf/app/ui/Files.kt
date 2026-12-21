package molf.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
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
import molf.app.Outgoing
import molf.app.R
import molf.core.SessionRow

/// Bytes as megabytes with one decimal: what a file's size and a task's
/// progress count in.
internal fun megabytes(bytes: Long): String = String.format(java.util.Locale.ROOT, "%.1f", bytes / 1_000_000.0)

/// The Send to sheet: what was shared, and the sessions of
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
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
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
