package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.SessionRow

/// The actions of a session (mockup 7): a card at the bottom over a scrim,
/// with Rename, Pin or Unpin, Reset name, Reorder — the list's reorder
/// mode — and, apart, Stop. Drawn inside
/// the screen rather than as a dialog window, so the screenshot layer
/// sees it too.
@Composable
fun SessionActionsSheet(
    session: SessionRow,
    onDismiss: () -> Unit,
    onRename: () -> Unit,
    onPin: (Boolean) -> Unit,
    onResetName: () -> Unit,
    onReorder: () -> Unit,
    onStop: () -> Unit,
) {
    Box(Modifier.fillMaxSize().background(Color(0xB305070A)).clickable(onClick = onDismiss).testTag("actions")) {
        Column(
            Modifier
                .align(Alignment.BottomCenter)
                .padding(start = 8.dp, end = 8.dp, bottom = 24.dp)
                .fillMaxWidth()
                .background(Ayu.bg, RoundedCornerShape(8.dp))
                .border(1.dp, Ayu.border, RoundedCornerShape(8.dp))
                .clickable(enabled = false) {}
                .padding(6.dp),
        ) {
            Column(Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 10.dp)) {
                Text(session.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(session.cwd, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Rule()
            Action(stringResource(R.string.rename), "action-rename", onRename)
            Action(stringResource(if (session.pinned) R.string.unpin else R.string.pin), "action-pin", onClick = { onPin(!session.pinned) })
            Action(stringResource(R.string.reset_name), "action-reset-name", onResetName)
            Action(stringResource(R.string.reorder), "action-reorder", onReorder)
            Rule()
            Action(stringResource(R.string.stop), "action-stop", onStop, color = Ayu.red)
        }
    }
}

@Composable
private fun Rule() {
    Box(Modifier.fillMaxWidth().height(1.dp).background(Ayu.border))
}

@Composable
private fun Action(label: String, tag: String, onClick: () -> Unit, color: Color = Ayu.text) {
    Box(
        Modifier.fillMaxWidth().height(48.dp).clickable(onClick = onClick).padding(horizontal = 16.dp).testTag(tag),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, color = color)
    }
}

/// The name of the person's for a session; empty puts the automatic one
/// back (P10). A dialog is a window of its own: its tags are exposed
/// here again for the live layer.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun RenameDialog(session: SessionRow, onDismiss: () -> Unit, onRename: (String?) -> Unit) {
    var name by remember { mutableStateOf(session.name) }
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.rename_title), style = MaterialTheme.typography.titleMedium) },
        text = {
            Box(Modifier.fillMaxWidth().background(Ayu.key, RoundedCornerShape(6.dp)).border(1.dp, Ayu.keyBorder, RoundedCornerShape(6.dp)).padding(10.dp)) {
                BasicTextField(
                    value = name,
                    onValueChange = { name = it },
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyLarge,
                    cursorBrush = SolidColor(Ayu.accent),
                    modifier = Modifier.fillMaxWidth().testTag("rename-field"),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onRename(name.trim().ifEmpty { null }) }, modifier = Modifier.testTag("rename-ok")) {
                Text(stringResource(R.string.ok), color = Ayu.accent)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
}

/// The question before ending a session with a living agent, as the
/// window asks it (S2, D117 — only the explicit stop of the daemon goes
/// without one).
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun StopDialog(session: SessionRow, onDismiss: () -> Unit, onStop: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.stop_confirm_title), style = MaterialTheme.typography.titleMedium) },
        text = { Text(stringResource(R.string.stop_confirm_body, session.name), style = MaterialTheme.typography.bodyMedium) },
        confirmButton = {
            TextButton(onClick = onStop, modifier = Modifier.testTag("stop-ok")) { Text(stringResource(R.string.stop), color = Ayu.red) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.testTag("stop-cancel")) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
}
