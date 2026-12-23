package molf.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import molf.app.R
import molf.core.ExtraKeyInfo
import molf.core.KeyRole
import molf.core.ExtraKeyRow
import molf.core.ScreenSnapshot
import molf.core.ScrollPosition
import molf.core.SelectionSnapshot
import molf.core.SessionRow

/// What the terminal screen tells the model.
interface TerminalActions {
    /// The terminal fits this many cells, each this many pixels.
    fun resize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float)
    fun text(text: String)
    fun key(key: String, mods: Int, text: String?)
    /// A key of the rows that is not a modifier, or its popup, with the
    /// modifiers the rows hold: what it means is the core's.
    fun extraKey(name: String, mods: Int)
    fun paste(text: String)
    /// Rows — any fraction — negative for older, and where the finger
    /// is in cells from the top left corner; the answer is where the picture is now.
    fun scroll(rows: Float, col: Float, down: Float): ScrollPosition?
    /// The finger is off: the picture comes to rest on a whole row.
    fun settle(): ScrollPosition?
    /// A tap, in cells from the top left corner: `true` when it was
    /// the program's click — it has the mouse — and so not the keyboard.
    fun tap(col: Float, down: Float): Boolean
    /// The link at `col` cells — fractional — on the absolute row `row`,
    /// for the phone to open.
    fun linkAt(col: Float, row: ULong): String?
    /// The picture there, for the phone to open in its viewer: a
    /// picture is a link to itself.
    fun pictureAt(col: Float, row: ULong, down: Float): ULong?
    fun viewPicture(image: ULong)
    // The selection: the core holds it, answers where it is now.
    fun selectWord(col: Float, row: ULong): SelectionSnapshot?
    fun selectExtend(col: Float, row: ULong): SelectionSnapshot?
    fun selectHold(end: Boolean): SelectionSnapshot?
    fun selectClear()
    fun selection(): SelectionSnapshot?
    /// The selected text, read off the interface's thread, to `done`.
    fun copy(done: (String?) -> Unit)
}

/// The Terminal screen (mockups 3 and 4): the session in the bar with its
/// agent's state, the screen, the text line when asked for, and the two
/// rows of extra keys right above the keyboard.
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalScreen(
    session: SessionRow?,
    screen: ScreenSnapshot?,
    extraKeys: List<ExtraKeyRow>,
    actions: TerminalActions,
    onBack: () -> Unit,
    textLine: Boolean,
    onTextLine: (Boolean) -> Unit,
    /// The session's ⋮ in the bar: the same menu as its row's.
    menu: SessionMenu? = null,
    dictation: molf.app.Dictation? = null,
    /// The host has voice input on (`voice.enabled` in its daemon.json):
    /// without it there is no microphone key at all.
    voice: Boolean = true,
    onMic: () -> Unit = {},
    onDiscard: () -> Unit = {},
    /// Files the clipboard or the keyboard handed over.
    onFiles: (List<android.net.Uri>) -> Unit = {},
    /// The session's host does not serve now: "Reconnecting…" in place of
    /// the agent's line, and the terminal and its keys dimmed.
    linkLost: Boolean = false,
    /// The Activity icon, in the bar before ⋮.
    activity: @Composable () -> Unit = {},
    /// The phone's copy of a picture the screen names, by its
    /// number.
    pictures: (ULong) -> android.graphics.Bitmap? = { null },
) {
    // CTRL and ALT from the rows hold for one next key, typed or tapped.
    val sticky = remember { mutableIntStateOf(0) }
    val line = rememberTextFieldState()
    val ctrl = sticky.intValue and 2 != 0
    val alt = sticky.intValue and 4 != 0
    var terminal by remember { mutableStateOf<TerminalView?>(null) }
    val keyboardShown = WindowInsets.isImeVisible
    val lineFocus = remember { FocusRequester() }
    val softKeyboard = LocalSoftwareKeyboardController.current
    // The keyboard types into the text line while it is open and into the
    // terminal otherwise; whatever brings it up asks here.
    val showKeyboard by rememberUpdatedState<() -> Unit> {
        if (textLine) {
            lineFocus.requestFocus()
            softKeyboard?.show()
        } else {
            terminal?.showKeyboard()
        }
    }
    // Focus is taken once when that changes, never on a frame: a frame
    // comes with every screen, and a running agent sends them without
    // pause, so a terminal that took focus on each one took the keyboard
    // away from the text line as it was being typed in. The line, opened,
    // is typed in at once.
    LaunchedEffect(terminal, textLine) {
        val view = terminal ?: return@LaunchedEffect
        if (textLine) showKeyboard() else view.post { view.takeFocus() }
    }
    // An open keyboard stays open through the switch: the terminal takes it
    // while the line is still there, because a focused field that goes away
    // takes the keyboard with it.
    val switchTextLine = {
        if (textLine) {
            if (keyboardShown) terminal?.showKeyboard() else terminal?.takeFocus()
        }
        onTextLine(!textLine)
    }
    Column(Modifier.fillMaxSize().imePadding().testTag("terminal-screen")) {
        TopBar {
            IconButton(onClick = onBack, modifier = Modifier.testTag("back")) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = Ayu.text)
            }
            // Only the name: what the agent does or asks is on the screen
            // right below, larger and whole; its words are for a note. A
            // lost link says so under it, as a messenger says Connecting
            // under a chat's name.
            Column(Modifier.weight(1f)) {
                Text(session?.name ?: "", style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (linkLost) {
                    Text(
                        stringResource(R.string.terminal_reconnecting),
                        style = MaterialTheme.typography.bodySmall,
                        color = Ayu.muted,
                        maxLines = 1,
                        modifier = Modifier.testTag("reconnecting"),
                    )
                }
            }
            activity()
            if (session != null && menu != null) SessionMenuButton(session, menu, tint = Ayu.text, tag = "session-actions")
        }
        // What is typed while the link is down waits in no queue the person
        // can see: the terminal and its keys look it, dimmed.
        val dim = if (linkLost) 0.45f else 1f
        Box(Modifier.weight(1f).fillMaxWidth().alpha(dim).padding(horizontal = 6.dp, vertical = 4.dp)) {
            AndroidView(
                factory = { context ->
                    TerminalView(context).also { view ->
                        terminal = view
                        view.pictures = pictures
                        view.host = object : TerminalView.Host {
                            override fun onResize(cols: Int, rows: Int, cellWidth: Float, cellHeight: Float) =
                                actions.resize(cols, rows, cellWidth, cellHeight)
                            override fun onText(text: String) = actions.text(text)
                            override fun onKey(key: String, mods: Int, text: String?) = actions.key(key, mods, text)
                            override fun onScroll(rows: Float, col: Float, down: Float) = actions.scroll(rows, col, down)
                            override fun onSettle() = actions.settle()
                            override fun onTap(col: Float, down: Float) = actions.tap(col, down)
                            override fun onKeyboard() = showKeyboard()
                            override fun linkAt(col: Float, row: ULong) = actions.linkAt(col, row)
                            override fun pictureAt(col: Float, row: ULong, down: Float) = actions.pictureAt(col, row, down)
                            override fun onViewPicture(image: ULong) = actions.viewPicture(image)
                            override fun onSelectWord(col: Float, row: ULong) = actions.selectWord(col, row)
                            override fun onSelectExtend(col: Float, row: ULong) = actions.selectExtend(col, row)
                            override fun onSelectHold(end: Boolean) = actions.selectHold(end)
                            override fun onSelectClear() = actions.selectClear()
                            override fun selection() = actions.selection()
                            override fun onCopy(done: (String?) -> Unit) = actions.copy(done)
                            override fun onPaste(text: String) = actions.paste(text)
                            override fun onFiles(uris: List<android.net.Uri>) = onFiles(uris)
                            override fun takeStickyMods(): Int {
                                val taken = sticky.intValue
                                sticky.intValue = 0
                                return taken
                            }
                        }
                    }
                },
                update = { view ->
                    view.cursorRed = dictation != null
                    screen?.let(view::show)
                },
                modifier = Modifier.fillMaxSize().testTag("terminal"),
            )
        }
        if (dictation != null) {
            RecordingBar(dictation, onDiscard)
        }
        if (textLine) {
            TextLine(
                line = line,
                focus = lineFocus,
                onSend = {
                    if (line.text.isNotEmpty()) {
                        terminal?.endSelection()
                        actions.paste(line.text.toString())
                        actions.key("enter", 0, null)
                        line.clearText()
                    }
                },
            )
        }
        ExtraKeys(
            modifier = Modifier.alpha(dim),
            rows = extraKeys,
            ctrl = ctrl,
            alt = alt,
            textLine = textLine,
            recording = dictation != null,
            voice = voice,
            onMic = onMic,
            onKey = { key, popup ->
                // A popup is a key by the same names: `HOME` under ← is
                // the key, `|` under - is typed.
                when (if (popup != null) key.popupRole ?: KeyRole.TEXT else key.role) {
                    KeyRole.CTRL -> sticky.intValue = sticky.intValue xor 2
                    KeyRole.ALT -> sticky.intValue = sticky.intValue xor 4
                    KeyRole.SHIFT -> sticky.intValue = sticky.intValue xor 1
                    KeyRole.KEYBOARD -> if (keyboardShown) terminal?.hideKeyboard() else showKeyboard()
                    KeyRole.ENGINE, KeyRole.TEXT -> {
                        terminal?.endSelection()
                        val mods = sticky.intValue
                        sticky.intValue = 0
                        actions.extraKey(popup ?: key.key, mods)
                    }
                }
            },
            onTextLine = switchTextLine,
            onSwipeRows = switchTextLine,
        )
    }
}

/// The thin line with autocorrect and the keyboard's own voice; Enter
/// sends it as one paste.
@Composable
private fun TextLine(line: TextFieldState, focus: FocusRequester, onSend: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(44.dp).background(Ayu.bg).padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicTextField(
            state = line,
            lineLimits = TextFieldLineLimits.SingleLine,
            textStyle = MaterialTheme.typography.bodyLarge,
            cursorBrush = SolidColor(Ayu.accent),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
            onKeyboardAction = { onSend() },
            modifier = Modifier.weight(1f).focusRequester(focus).testTag("text-line"),
        )
        Text(stringResource(R.string.enter_sends), style = MaterialTheme.typography.labelSmall, color = Ayu.dim, fontSize = 11.sp)
    }
}

/// The strip above the keys while the microphone is open: a red
/// dot, the time, the level by RMS, and a cross that throws the
/// recording away; a spinner while the daemon listens.
@Composable
private fun RecordingBar(dictation: molf.app.Dictation, onDiscard: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(48.dp).background(Ayu.bar).padding(start = 14.dp, end = 6.dp).testTag("recording"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.height(1.dp))
        Box(Modifier.width(10.dp).height(10.dp).background(Ayu.red, androidx.compose.foundation.shape.CircleShape))
        Spacer(Modifier.width(12.dp))
        val whole = dictation.seconds.toInt()
        Text(stringResource(R.string.voice_elapsed, whole / 60, whole % 60), style = MaterialTheme.typography.labelSmall)
        Spacer(Modifier.width(12.dp))
        if (dictation.transcribing) {
            androidx.compose.material3.CircularProgressIndicator(Modifier.width(18.dp).height(18.dp), color = Ayu.accent, strokeWidth = 2.dp)
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.voice_transcribing), style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
        } else {
            Level(dictation.level, Modifier.weight(1f))
        }
        IconButton(onClick = onDiscard, modifier = Modifier.testTag("discard")) {
            Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.dictate_discard), tint = Ayu.text)
        }
    }
}

/// Eighteen bars of the level, newest last.
@Composable
private fun Level(level: Float, modifier: Modifier) {
    val history = remember { mutableStateOf(List(18) { 0f }) }
    androidx.compose.runtime.LaunchedEffect(level) { history.value = history.value.drop(1) + level }
    Row(modifier.height(24.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(3.dp)) {
        for (bar in history.value) {
            Box(Modifier.width(3.dp).height((4 + 20 * bar.coerceIn(0f, 1f)).dp).background(Ayu.red, androidx.compose.foundation.shape.RoundedCornerShape(2.dp)))
        }
    }
}

/// Two rows of eight: seven keys from the host and, eighth, the
/// microphone — or nothing, on a host with voice off — and
/// the text line.
@Composable
private fun ExtraKeys(
    modifier: Modifier,
    rows: List<ExtraKeyRow>,
    ctrl: Boolean,
    alt: Boolean,
    textLine: Boolean,
    recording: Boolean,
    voice: Boolean,
    onMic: () -> Unit,
    onKey: (ExtraKeyInfo, String?) -> Unit,
    onTextLine: () -> Unit,
    onSwipeRows: () -> Unit,
) {
    Column(
        modifier
            .fillMaxWidth()
            .background(Ayu.bar)
            .pointerInput(Unit) {
                var travelled = 0f
                detectVerticalDragGestures(
                    onDragStart = { travelled = 0f },
                    onDragEnd = { if (travelled < -80f) onSwipeRows() },
                ) { _, dragAmount -> travelled += dragAmount }
            }
            .testTag("extra-keys"),
    ) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(Ayu.border))
        for ((index, row) in rows.take(2).withIndex()) {
            Row(Modifier.fillMaxWidth().height(44.dp)) {
                for (key in row.keys.take(7)) {
                    val active = (key.role == KeyRole.CTRL && ctrl) || (key.role == KeyRole.ALT && alt)
                    ExtraKey(key, active, Modifier.weight(1f)) { popup -> onKey(key, popup) }
                }
                repeat(7 - row.keys.size.coerceAtMost(7)) { Spacer(Modifier.weight(1f)) }
                Box(Modifier.weight(1f).height(44.dp), contentAlignment = Alignment.Center) {
                    if (index == 0 && voice) {
                        Box(
                            Modifier
                                .width(36.dp)
                                .height(32.dp)
                                .background(if (recording) Ayu.red else Ayu.bar, androidx.compose.foundation.shape.RoundedCornerShape(16.dp))
                                .clickable(onClick = onMic)
                                .testTag("mic"),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                painterResource(R.drawable.ic_mic),
                                contentDescription = stringResource(if (recording) R.string.dictate_stop else R.string.dictate),
                                tint = if (recording) Ayu.bg else Ayu.text,
                            )
                        }
                    } else if (index == 1) {
                        Icon(
                            painterResource(R.drawable.ic_text_line),
                            contentDescription = stringResource(R.string.text_line),
                            tint = if (textLine) Ayu.accent else Ayu.text,
                            modifier = Modifier.fillMaxSize().clickable(onClick = onTextLine).padding(13.dp).testTag("text-line-key"),
                        )
                    }
                }
            }
        }
        Spacer(Modifier.height(4.dp))
    }
}

@Composable
private fun ExtraKey(key: ExtraKeyInfo, active: Boolean, modifier: Modifier, onPress: (String?) -> Unit) {
    Box(
        modifier
            .height(44.dp)
            .background(if (active) Ayu.accent else Ayu.bar)
            .pointerInput(key) {
                // A tap is the key; a swipe up is its popup.
                var travelled = 0f
                detectVerticalDragGestures(
                    onDragStart = { travelled = 0f },
                    onDragEnd = { if (travelled < -24f && key.popup != null) onPress(key.popup) },
                ) { _, dragAmount -> travelled += dragAmount }
            }
            .clickable { onPress(null) }
            .testTag("key-${key.key}"),
        contentAlignment = Alignment.Center,
    ) {
        if (key.role == KeyRole.KEYBOARD) {
            Icon(painterResource(R.drawable.ic_keyboard), contentDescription = stringResource(R.string.keyboard), tint = Ayu.text)
        } else {
            Text(
                keyLabel(key.key),
                style = MaterialTheme.typography.labelSmall,
                fontSize = 12.sp,
                color = if (active) Ayu.bg else Ayu.text,
                textAlign = TextAlign.Center,
            )
        }
        key.popup?.let {
            Text(it, style = MaterialTheme.typography.labelSmall, fontSize = 9.sp, color = Ayu.dim, modifier = Modifier.align(Alignment.TopEnd).padding(top = 2.dp, end = 5.dp))
        }
    }
}

@Composable
private fun painterResource(id: Int) = androidx.compose.ui.res.painterResource(id)

/// What the key shows: arrows as arrows, the rest as written in
/// daemon.json.
fun keyLabel(name: String): String = when (name.uppercase()) {
    "UP" -> "↑"
    "DOWN" -> "↓"
    "LEFT" -> "←"
    "RIGHT" -> "→"
    else -> name
}
