package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import molf.app.R

/// The first launch, nothing paired: what the phone is for, the two
/// steps, and the camera only when asked for — no permission prompt
/// before the person chose to scan.
@Composable
internal fun ConnectScreen(onScan: () -> Unit, onLink: (String) -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Column(Modifier.fillMaxSize().testTag("connect")) {
        TopBar {
            Spacer(Modifier.width(12.dp))
            Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium)
        }
        Column(
            Modifier.weight(1f).padding(horizontal = 28.dp),
            verticalArrangement = Arrangement.spacedBy(28.dp, Alignment.CenterVertically),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(R.string.connect_title), style = MaterialTheme.typography.titleMedium.copy(fontSize = 24.sp, lineHeight = 30.sp))
                Text(stringResource(R.string.connect_body), style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 22.sp), color = Ayu.muted)
            }
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                val command = stringResource(R.string.connect_step_open_command)
                val cli = stringResource(R.string.connect_step_open_cli)
                Step(1, marked(stringResource(R.string.connect_step_open, command, cli), command, cli))
                Step(2, AnnotatedString(stringResource(R.string.connect_step_scan)))
            }
        }
        Column(Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 28.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(
                onClick = onScan,
                colors = ButtonDefaults.buttonColors(containerColor = Ayu.accent, contentColor = Ayu.bg),
                modifier = Modifier.fillMaxWidth().height(48.dp).testTag("scan"),
            ) {
                Text(stringResource(R.string.scan_the_code), style = MaterialTheme.typography.titleMedium, color = Ayu.bg)
            }
            TextButton(onClick = { scope.launch { clipboard.text()?.let(onLink) } }, modifier = Modifier.fillMaxWidth().height(48.dp).testTag("paste")) {
                Text(stringResource(R.string.paste_link), style = MaterialTheme.typography.bodyLarge)
            }
        }
    }
}

@Composable
private fun Step(number: Int, text: AnnotatedString) {
    Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Box(Modifier.size(24.dp).background(Ayu.row, RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            Text(number.toString(), style = MaterialTheme.typography.labelMedium.copy(fontSize = 13.sp), color = Ayu.accent)
        }
        Text(text, style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 22.sp))
    }
}

/// The sentence with the command's name in the accent and the command
/// line in the terminal's face: found where the translation put them.
private fun marked(sentence: String, command: String, cli: String): AnnotatedString = buildAnnotatedString {
    append(sentence)
    sentence.indexOf(command).takeIf { it >= 0 }?.let { addStyle(SpanStyle(color = Ayu.accent), it, it + command.length) }
    sentence.indexOf(cli).takeIf { it >= 0 }?.let { addStyle(SpanStyle(fontFamily = Lilex, fontSize = 13.sp, background = Ayu.row), it, it + cli.length) }
}
