package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.BorderStroke
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.rememberTextFieldState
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
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.SessionRow

/// What a session's ⋮ does. The same menu drops from a row of
/// the list and from the terminal's bar; order is not in it — a row is
/// moved by holding it.
class SessionMenu(
    val onRename: (SessionRow) -> Unit,
    val onResetName: (SessionRow) -> Unit,
    val onStop: (SessionRow) -> Unit,
    /// Send a file: only in the terminal's bar, where the
    /// session is the one in front — rare enough for ⋮, not a button.
    val onSendFile: ((SessionRow) -> Unit)? = null,
)

/// The ⋮ and the menu it drops, anchored under it — the row's own
/// overflow menu, as Drive, Files and YouTube Music put one on each row.
/// The menu is a window of its own: its tags are exposed again for the
/// live layer, as the dialogs' are.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun SessionMenuButton(session: SessionRow, menu: SessionMenu, modifier: Modifier = Modifier, tint: Color = Ayu.dim, tag: String = "session-more") {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        IconButton(onClick = { open = true }, modifier = Modifier.testTag(tag)) {
            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.session_actions), tint = tint)
        }
        DropdownMenu(
            expanded = open,
            onDismissRequest = { open = false },
            shape = RoundedCornerShape(6.dp),
            containerColor = Ayu.row,
            border = BorderStroke(1.dp, Ayu.keyBorder),
            modifier = Modifier.width(200.dp).semantics { testTagsAsResourceId = true }.testTag("actions"),
        ) {
            fun pick(action: () -> Unit) {
                open = false
                action()
            }
            menu.onSendFile?.let { send ->
                Action(stringResource(R.string.send_a_file), "action-send-file") { pick { send(session) } }
            }
            Action(stringResource(R.string.rename), "action-rename") { pick { menu.onRename(session) } }
            Action(stringResource(R.string.reset_name), "action-reset-name") { pick { menu.onResetName(session) } }
            Box(Modifier.padding(vertical = 4.dp).fillMaxWidth().height(1.dp).background(Ayu.keyBorder))
            Action(stringResource(R.string.stop), "action-stop", color = Ayu.red) { pick { menu.onStop(session) } }
        }
    }
}

@Composable
private fun Action(label: String, tag: String, color: Color = Ayu.text, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().height(48.dp).clickable(onClick = onClick).padding(horizontal = 16.dp).testTag(tag),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge, color = color)
    }
}

/// The name of the person's for a session; empty puts the automatic one
/// back. A dialog is a window of its own: its tags are exposed
/// here again for the live layer.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun RenameDialog(session: SessionRow, onDismiss: () -> Unit, onRename: (String?) -> Unit) {
    val name = rememberTextFieldState(session.name)
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.rename_title), style = MaterialTheme.typography.titleMedium) },
        text = {
            Box(Modifier.fillMaxWidth().background(Ayu.key, RoundedCornerShape(6.dp)).border(1.dp, Ayu.keyBorder, RoundedCornerShape(6.dp)).padding(10.dp)) {
                BasicTextField(
                    state = name,
                    lineLimits = TextFieldLineLimits.SingleLine,
                    textStyle = MaterialTheme.typography.bodyLarge,
                    cursorBrush = SolidColor(Ayu.accent),
                    modifier = Modifier.fillMaxWidth().testTag("rename-field"),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onRename(name.text.trim().toString().ifEmpty { null }) }, modifier = Modifier.testTag("rename-ok")) {
                Text(stringResource(R.string.ok), color = Ayu.accent)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
}

/// The question before ending a session with `program` running in it, as
/// the window asks it (the daemon decides whether to ask).
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun StopDialog(session: SessionRow, program: String, onDismiss: () -> Unit, onStop: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.stop_confirm_title), style = MaterialTheme.typography.titleMedium) },
        text = { Text(if (program.isEmpty()) stringResource(R.string.stop_confirm_body_unnamed, session.name) else stringResource(R.string.stop_confirm_body, program, session.name), style = MaterialTheme.typography.bodyMedium) },
        confirmButton = {
            TextButton(onClick = onStop, modifier = Modifier.testTag("stop-ok")) { Text(stringResource(R.string.stop), color = Ayu.red) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.testTag("stop-cancel")) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
}
