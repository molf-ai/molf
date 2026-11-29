package molf.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.unit.dp
import molf.app.R
import molf.core.HostInfo
import molf.core.RunsOn

/// The phone's settings (D214): what the phone itself decides, kept out of
/// the hosts' menus, where a choice of the phone's has no place. Which
/// host turns its dictation into text — the row is there only while there
/// is something to choose (D255): `runsOn` is the core's answer, null
/// without a choice — and whether its terminals show pictures (MB15).
@Composable
fun SettingsScreen(
    hosts: List<HostInfo>,
    runsOn: RunsOn?,
    onBack: () -> Unit,
    onVoiceHost: (String?) -> Unit,
    showImages: Boolean,
    onShowImages: (Boolean) -> Unit,
) {
    var choosing by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().testTag("settings")) {
        TopBar {
            IconButton(onClick = onBack, modifier = Modifier.testTag("settings-back")) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
            }
            Spacer(Modifier.width(4.dp))
            Text(stringResource(R.string.settings), style = MaterialTheme.typography.titleMedium)
        }
        Text(
            stringResource(R.string.settings_dictation),
            style = MaterialTheme.typography.labelMedium,
            color = Ayu.accent,
            modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 6.dp),
        )
        if (runsOn == null) {
            // Nothing to choose: say when there will be, rather than an
            // empty page.
            Text(
                stringResource(R.string.runs_on_none),
                style = MaterialTheme.typography.bodySmall,
                color = Ayu.muted,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp).testTag("runs-on-none"),
            )
        } else {
            Column(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 64.dp)
                    .clickable { choosing = true }
                    .padding(horizontal = 20.dp, vertical = 10.dp)
                    .testTag("runs-on"),
                verticalArrangement = Arrangement.Center,
            ) {
                Text(stringResource(R.string.runs_on), style = MaterialTheme.typography.bodyLarge)
                Text(runsOnNow(runsOn), style = MaterialTheme.typography.bodySmall, color = Ayu.muted)
            }
        }
        Text(
            stringResource(R.string.settings_terminal),
            style = MaterialTheme.typography.labelMedium,
            color = Ayu.accent,
            modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 6.dp),
        )
        // The whole row is the switch, as in Android's own settings: the
        // words are the larger target.
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 64.dp)
                .toggleable(value = showImages, role = Role.Switch, onValueChange = onShowImages)
                .padding(horizontal = 20.dp, vertical = 10.dp)
                .testTag("show-images"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.show_images), style = MaterialTheme.typography.bodyLarge)
                Text(stringResource(R.string.show_images_about), style = MaterialTheme.typography.bodySmall, color = Ayu.muted)
            }
            Spacer(Modifier.width(12.dp))
            Switch(
                checked = showImages,
                onCheckedChange = null,
                colors = SwitchDefaults.colors(checkedTrackColor = Ayu.accent, checkedThumbColor = Ayu.bg),
            )
        }
    }
    if (choosing && runsOn != null) {
        RunsOnDialog(hosts, onPick = { choosing = false; onVoiceHost(it) }, onDismiss = { choosing = false })
    }
}

/// What the choice means now, in words: which one is the core's (D255).
@Composable
private fun runsOnNow(runsOn: RunsOn): String = when (runsOn) {
    is RunsOn.Automatic -> stringResource(R.string.runs_on_automatic_now)
    is RunsOn.There -> stringResource(R.string.runs_on_there, runsOn.name)
    is RunsOn.Away -> stringResource(R.string.runs_on_away, runsOn.name)
    is RunsOn.Off -> stringResource(R.string.runs_on_off, runsOn.name)
}

/// Automatic or a host, as Android's own single-choice dialogs are.
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun RunsOnDialog(hosts: List<HostInfo>, onPick: (String?) -> Unit, onDismiss: () -> Unit) {
    val chosen = hosts.firstOrNull { it.voiceHost }?.id
    AlertDialog(
        onDismissRequest = onDismiss,
        modifier = Modifier.semantics { testTagsAsResourceId = true },
        containerColor = Ayu.bar,
        title = { Text(stringResource(R.string.runs_on), style = MaterialTheme.typography.titleMedium) },
        text = {
            Column {
                Choice(stringResource(R.string.runs_on_automatic), chosen == null, "runs-on-automatic") { onPick(null) }
                hosts.forEach { host ->
                    val label = if (host.hears) host.name else stringResource(R.string.runs_on_choice_away, host.name)
                    Choice(label, chosen == host.id, "runs-on-host") { onPick(host.id) }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = Ayu.muted) }
        },
    )
}

@Composable
private fun Choice(label: String, selected: Boolean, tag: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = onClick).testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(selected = selected, onClick = onClick, colors = RadioButtonDefaults.colors(selectedColor = Ayu.accent))
        Spacer(Modifier.width(8.dp))
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}
