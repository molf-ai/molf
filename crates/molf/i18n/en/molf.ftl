# Every string a person reads. English is the fallback and is complete by
# construction: a key that is not here is a build error. Command labels
# (cmd-*) are named by the registry in molf-keymap. tests/catalogue.rs checks
# the rest: nothing here that nothing shows, a message for every command, and
# translations that follow English.

cli-no-such-folder = No such folder: { $path }
cli-unknown-option = Unknown option: { $option }
cli-missing-value = { $option } needs a value.
cli-extra-argument = Only one folder can be given; “{ $argument }” is one too many.
cli-conflicting-options = { $first } and { $second } cannot be used together.
cli-no-folder-with = { $option } takes no folder.
cli-daemon-not-running = The daemon is not running.
cli-daemon-running = { $count ->
    [one] The daemon is running with { $count } session.
   *[other] The daemon is running with { $count } sessions.
}
cli-daemon-stopped = The daemon has stopped.
cli-daemon-no-answer = The daemon is running but did not answer.
cli-no-app = molf.app could not be opened. Is it in /Applications?
cli-daemon-not-stopped = The daemon did not stop in time.
cli-daemon-not-started = The daemon could not be started: { $error }
cli-daemon-gone = The connection to the daemon was lost.
cli-revoke-alone = --revoke goes with --devices.

## Pairing a phone from the terminal (MB4)

cli-pair-scan = Scan this code with molf on your phone, or open the link there.
cli-pair-this-computer = This computer: { $name }, fingerprint { $fingerprint }, at { $addrs }.
cli-pair-waiting = Waiting for the phone. The code works once and expires in { $minutes } minutes; Ctrl+C gives up.
cli-pair-paired = Paired.
cli-pair-failed = Pairing failed: the phone sent a wrong secret. Run molf --pair again for a new code.
cli-pair-expired = The code expired before a phone used it.
cli-pair-remote-disabled = The network is off. Set "remote": {"{"} "enabled": true {"}"} in { $path } and name the interfaces to listen on.
cli-pair-no-address = None of the interfaces named in remote.listen has an address right now, so there is nothing to put into the code.
cli-pair-error = Pairing could not be opened: { $error }
cli-devices-none = No paired phones.
cli-device-line = { $name } — { $fingerprint }
cli-device-revoked = Revoked { $name } ({ $fingerprint }).
cli-device-not-found = No paired phone matches { $fingerprint }.

## The tray icon (TR4)

tray-title = molf
tray-sessions = { $count ->
    [one] { $count } session
   *[other] { $count } sessions
}
tray-agents-waiting = { $count ->
    [one] { $count } agent waiting
   *[other] { $count } agents waiting
}
tray-open-window = Open Window
tray-stop-daemon = Stop Daemon

status-item-where = { $host } · { $folder }

## What a session is doing, the second line of a row

status-asks-to-edit = Asks to edit { $file }
status-asks-to-run = Asks to run { $command }
status-waiting = Waiting for you
status-working = Working…
status-finished = Finished
status-finished-now = Finished · just now
status-finished-minutes = { $minutes ->
    [one] Finished · { $minutes } min ago
   *[other] Finished · { $minutes } min ago
}
status-finished-hours = { $hours ->
    [one] Finished · { $hours } h ago
   *[other] Finished · { $hours } h ago
}

daemon-connecting = Connecting to the daemon…
daemon-reconnecting = The connection to the daemon was lost. Reconnecting…
daemon-failed = The daemon could not be started. See { $log }
daemon-seat-taken = Another molf window is connected to the daemon now. This one no longer follows it; close it and use the other.
daemon-state-set-aside = The daemon could not read its saved sessions and started without them. The file was set aside, not deleted. { $detail }
daemon-state-unreadable = The daemon could not read its saved sessions and left the file where it is; nothing is saved until the daemon starts again. { $detail }
daemon-state-not-written = The daemon could not save its sessions; the file still holds what was saved before. { $detail }
daemon-remote-listen = This entry of remote.listen in daemon.json is not listened on. { $detail }
daemon-remote-identity = The daemon cannot read its own key for phones and does not listen for them; it does not make a new key, which would unpair every phone. { $detail }
daemon-rolled-back = The new molf kept crashing, so the previous version is running. Your sessions are fine. { $detail }
device-paired = { $name } paired.
daemon-no-session-list = The daemon did not send the list of sessions: { $reason } Restart molf to try again.

error-failed = That did not work.
error-missing = Not found.
error-no-such-session = That session no longer exists.
error-refused = That is not possible right now.
error-refused-busy = Another operation is still running here.
error-refused-observer = This client can only watch that session.
error-refused-remote = A phone may not do that.
error-refused-remote-disabled = The network is off in daemon.json.
error-refused-pairing-closed = The pairing window is closed.
error-refused-no-such-device = No such device.
error-refused-no-address = No interface named in remote.listen has an address.
error-refused-queue-full = The program is not reading its input. Nothing was sent.
error-refused-session-running = The session still has a running process.
error-refused-program-running = A program is running in the session.
error-refused-shutting-down = The daemon is shutting down.
error-stale = The history moved in the meantime. Nothing was copied; select again.
error-stale-incarnation = That process has already been replaced. Nothing was sent.
error-too-large = Too large to send at once.
error-unknown = It is not known whether that took effect. Check before trying again.
error-unsupported = This daemon does not support that.

search-close = Close search
search-no-match = No matches
search-placeholder = Find in terminal

session-choose-folder = Choose Folder…
session-failed = The process could not be started.
session-folder-unavailable = Folder unavailable: { $path }
session-history-lost = Earlier output was lost when the daemon restarted.
session-not-connected = Not connected
session-retry = Retry

state-unusable = The saved layout could not be read ({ $reason }); it was kept as { $path }.
state-not-saved = The layout could not be saved ({ $reason }). It is tried again with the next change.
state-untouchable = The saved layout could not be read ({ $reason }). It was left in { $path }, and the layout is not saved until molf starts again.

tab-close = Close Tab
tab-hide = Hide Tab
terminal-screen = Terminal

window-title = molf
window-title-numbered = molf — { $n }

cmd-workspace-new-terminal = New Terminal
cmd-workspace-close-tab = Close Tab
cmd-workspace-cancel-drag = Cancel Drag
cmd-workspace-split-right = Split Right
cmd-workspace-split-down = Split Down
cmd-workspace-detach-tab = Move Tab to New Window
cmd-workspace-move-tab-to-window = Move Tab to Window { $window }
cmd-workspace-next-tab = Show Next Tab
cmd-workspace-previous-tab = Show Previous Tab
cmd-workspace-move-tab-left = Move Tab Left
cmd-workspace-move-tab-right = Move Tab Right
cmd-workspace-activate-tab = Go to Tab { $n }
cmd-workspace-focus-pane-up = Focus Pane Above
cmd-workspace-focus-pane-down = Focus Pane Below
cmd-workspace-focus-pane-left = Focus Pane on the Left
cmd-workspace-focus-pane-right = Focus Pane on the Right
cmd-workspace-move-tab-to-pane-up = Move Tab to Pane Above
cmd-workspace-move-tab-to-pane-down = Move Tab to Pane Below
cmd-workspace-move-tab-to-pane-left = Move Tab to Pane on the Left
cmd-workspace-move-tab-to-pane-right = Move Tab to Pane on the Right
cmd-workspace-toggle-sidebar = Show or Hide Sidebar
cmd-workspace-focus-sidebar = Go to Sidebar
cmd-workspace-command-palette = Command Palette
cmd-workspace-switch-session = Go to Session
cmd-workspace-new-window = New Window
cmd-workspace-close-window = Close Window
cmd-workspace-quit = Quit molf
cmd-workspace-quit-and-stop-sessions = Quit and Stop All Sessions
cmd-workspace-clear-notifications = Clear All Notifications

cmd-sessions-select-next = Next Session
cmd-sessions-select-previous = Previous Session
cmd-sessions-show = Show Session
cmd-sessions-show-nth = Go to Session { $n }
cmd-sessions-rename = Rename Session…
cmd-sessions-reset-name = Reset Name
cmd-sessions-open-in-new-window = Open in New Window
cmd-sessions-stop = Stop Session…
cmd-sessions-toggle-pin = Pin or Unpin Session
cmd-sessions-leave-list = Back to the Terminal

cmd-switcher-show-here = Show Session in This Window

cmd-terminal-send-keystroke = Send Key to the Terminal
cmd-terminal-copy = Copy
cmd-terminal-paste = Paste
cmd-terminal-find = Find…
cmd-terminal-find-next = Find Next
cmd-terminal-find-previous = Find Previous
cmd-terminal-close-search = Close Find
cmd-terminal-scroll-page-up = Scroll Page Up
cmd-terminal-scroll-page-down = Scroll Page Down
cmd-terminal-scroll-to-top = Scroll to Top
cmd-terminal-scroll-to-bottom = Scroll to Bottom

cmd-voice-dictate = Start or Stop Dictation
cmd-voice-cancel = Cancel Dictation

cmd-appearance-select-theme = Theme: { $name }
cmd-appearance-select-mode-system = Appearance: System
cmd-appearance-select-mode-light = Appearance: Light
cmd-appearance-select-mode-dark = Appearance: Dark

cmd-settings-open-file = Open settings.json
cmd-keymap-open-file = Open keymap.json
cmd-daemon-open-file = Open daemon.json
cmd-daemon-pair-phone = Pair a Phone…
cmd-daemon-paired-devices = Paired Devices…

cmd-app-settings = Settings…
cmd-app-about = About molf
cmd-app-hide = Hide molf
cmd-app-hide-others = Hide Others
cmd-app-show-all = Show All
cmd-window-minimize = Minimize
cmd-window-zoom = Zoom
cmd-window-toggle-full-screen = Enter or Exit Full Screen
cmd-window-bring-all-to-front = Bring All to Front

menu-app = molf
menu-file = File
menu-edit = Edit
menu-view = View
menu-session = Session
menu-window = Window
menu-help = Help
menu-services = Services
menu-appearance = Appearance
menu-appearance-system = System
menu-appearance-light = Light
menu-appearance-dark = Dark

## Pairing a phone (MB4)

pair-title = Pair a Phone
pair-opening = Asking the daemon for a code…
pair-step-open = Open molf on your phone.
pair-step-tap = Tap Pair a Computer. With a computer already paired, it is in the computer list.
pair-step-point = Point the camera at this code.
pair-reach = A fresh code every five minutes. The phone has to reach one of these addresses:
pair-copy-link = Copy Link
pair-link-copied = Link copied.
pair-done = Done
pair-new-code = New Code
pair-paired = Paired.
pair-failed = Pairing failed: the phone sent a wrong secret. Ask for a new code and scan it again.
pair-expired = The code expired before a phone used it.
pair-remote-disabled = The network is off. Turn on "remote" in daemon.json and name the interfaces to listen on.
pair-no-address = None of the interfaces named in remote.listen has an address right now.
devices-title = Paired devices
devices-none = No phone is paired with this computer.
device-dates-seen = paired { $paired }, last seen { $seen }
device-dates-never-seen = paired { $paired }, not seen since pairing
devices-revoke = Revoke
devices-pair = Pair a Phone

sessions-title = Sessions
session-in-window = Window { $n }
session-not-open = Not open
session-bring-here = Bring Here
move-to-window = Move to window { $n }
window-reattach = Put back into the window it came from
session-name-placeholder = Session name
session-rename = Rename
session-reset-name = Reset Name
session-open-in-new-window = Open in New Window
session-stop = Stop
session-pin = Pin
session-unpin = Unpin
sessions-section-pinned = Pinned
sessions-section-others = Sessions
sessions-pinned-empty = Drag a session here to pin it
close-confirm-title = Close “{ $name }”?
close-confirm-body = “{ $program }” is running in this session. Closing the tab ends it. Pin the session to hide the tab and keep it running.
close-confirm-stop = Stop
close-confirm-pin = Pin & Hide
stop-confirm-title = Stop “{ $name }”?
stop-confirm-body = An agent is running in this session. Stopping the session ends it too.
stop-confirm-ok = Stop
dialog-cancel = Cancel
paste-confirm-title = Paste several lines?
paste-confirm-body = { $lines ->
    [one] The text has { $lines } line; each line runs as a command.
   *[other] The text has { $lines } lines; each line runs as a command.
}
paste-confirm-ok = Paste
# A system notification's body, under the session's name.
notify-done = Finished its turn
# The click on a notification, where the desktop shows it as a button.
notify-show = Show
notify-yes = Yes
settings-not-saved-conflict = settings.json changed on disk at the same moment, so it was not changed. Try again.
settings-not-saved-broken = settings.json was not changed: it has an error of its own. Fix that first; it is listed under the problems.
settings-not-saved-not-an-object = settings.json was not changed: “{ $key }” holds something other than a section.
settings-not-saved-io = settings.json was not changed: { $detail }
voice-transcribing = Transcribing…
voice-stop = Stop recording and put the text into the terminal
voice-stop-here = Stop and paste here
voice-discard = Discard the recording
voice-to-insert = { $key } to insert
# How long the microphone has been open, as a clock: 0:07, 1:42.
voice-elapsed = { $minutes }:{ $seconds }
voice-no-api-key = Dictation needs an API key: set “voice.gemini.api_key” in daemon.json, or GEMINI_API_KEY in the daemon’s environment.
voice-no-microphone = There is no microphone to record from.
voice-microphone-failed = The microphone could not be opened: { $detail }
voice-microphone-lost = The microphone went away: { $detail }
voice-silence = The microphone gave only silence. It may be muted in the system’s sound settings.
voice-silence-macos = The microphone gave only silence. It may be muted, or molf may not be allowed to use it: System Settings → Privacy & Security → Microphone.
voice-disabled = Voice input is off: set “voice.enabled” in daemon.json.
voice-too-long = The recording is too long to send. Seven minutes is the most.
voice-failed = The speech could not be sent for recognition: { $detail }
voice-refused = The speech service refused ({ $status }): { $detail }
voice-nothing-heard = Nothing was recognised.
voice-terminal-gone = The terminal the dictation was for is gone. The text is in the clipboard.
palette-placeholder = Find a session or a command
palette-sessions = Sessions
palette-commands = Commands
palette-empty = Nothing matches.
palette-no-terminal = There is no terminal here.
palette-no-tab = There is no tab here.
palette-disconnected = The daemon is not connected.
palette-unavailable = Not available from here.
palette-no-voice = Voice input is off: set “voice.enabled” in daemon.json.
config-problems = { $count ->
    [one] { $count } problem
   *[other] { $count } problems
}
config-problems-title = Problems
config-problem-place = { $file }:{ $line }:{ $column }
config-problem-file = { $file }
config-read = The file cannot be read: { $detail }
config-syntax = This is not valid JSON: { $detail }
config-not-an-object = The whole file must be one JSON object.
config-unknown-key = Nothing reads “{ $key }”; it is kept and ignored.
config-unknown-key-near = Nothing reads “{ $key }”. Did you mean “{ $near }”?
config-bad-value = “{ $key }” keeps its last valid value: { $detail }
config-unrepairable = The file could not be applied key by key; the built-in defaults are in use.
keymap-unknown-field = A keymap has only “$schema” and “bindings”, not “{ $field }”.
keymap-sections-not-an-array = “bindings” must be a list of sections.
keymap-section-not-an-object = A section must be an object with “context” and “bindings”.
keymap-unknown-section-field = A section has only “context” and “bindings”, not “{ $field }”.
keymap-context-not-a-string = A context must be a string; this section is ignored.
keymap-rows-not-an-object = The “bindings” of a section must map keys to commands.
keymap-bad-binding = A binding is a command name, [name, argument], or null.
keymap-context-unexpected = The context cannot be read at “{ $character }”; this section is ignored.
keymap-context-truncated = The context ends where a name was expected; this section is ignored.
keymap-context-unclosed = The context has a “(” that is never closed; this section is ignored.
keymap-unknown-context = There is no context “{ $name }”. Did you mean “{ $near }”?
keymap-unknown-command = There is no command “{ $name }”.
keymap-unknown-command-near = There is no command “{ $name }”. Did you mean “{ $near }”?
keymap-argument-unexpected = “{ $command }” takes no argument.
keymap-argument-missing = “{ $command }” needs an argument: { $example }
keymap-argument-not-an-object = The argument of “{ $command }” is an object: { $example }
keymap-argument-missing-field = “{ $command }” needs “{ $field }”.
keymap-argument-unknown-field = “{ $command }” has no “{ $field }”.
keymap-argument-not-a-number = The argument of “{ $command }” must be a whole number, 0 or more.
keymap-field-not-a-number = “{ $field }” of “{ $command }” must be a whole number, 0 or more.
keymap-argument-not-a-string = The argument of “{ $command }” must be a string.
keymap-field-not-a-string = “{ $field }” of “{ $command }” must be a string.
keymap-argument-not-a-choice = The argument of “{ $command }” must be one of { $choices }.
keymap-field-not-a-choice = “{ $field }” of “{ $command }” must be one of { $choices }.
keymap-keystroke-empty = A binding needs a key.
keymap-keystroke-not-a-modifier = “{ $written }”: “{ $modifier }” is not a modifier.
keymap-keystroke-no-key = “{ $written }” has no key after its modifiers.
keymap-keystroke-not-a-key = “{ $written }”: “{ $key }” is not a key.
keymap-bound-twice = “{ $keystrokes }” is bound twice in the same context: “{ $winner }” wins over “{ $loser }”.
keymap-refused = This binding was not accepted: { $detail }

## The Settings window (C14)

settings-title = Settings
settings-search = Search
settings-this-mac = This Mac
settings-daemon = Daemon
settings-scope-mac = Only this Mac.
settings-scope-daemon = Shared by every window on this Mac and every device connected to it.
settings-appearance = Appearance
settings-terminal = Terminal
settings-notifications = Notifications
settings-keyboard = Keyboard
settings-microphone = Microphone
settings-sessions = Sessions
settings-agents = Agents
settings-dictation = Dictation
settings-remote = Remote Access
settings-background = Background
settings-dark-theme = Dark theme
settings-light-theme = Light theme
settings-appearance-note = System follows the Mac’s Light and Dark. The theme also colors the terminal.
settings-text = Text
settings-font = Font
settings-size = Size
settings-cursor = Cursor
settings-shape = Shape
settings-cursor-block = Block
settings-cursor-bar = Bar
settings-cursor-underline = Underline
settings-cursor-note = vim and some shells change it themselves while they run.
settings-bell = When a program rings the bell
settings-bell-flash = Flash
settings-bell-nothing = Nothing
settings-paste = Ask before pasting several lines
settings-paste-note = In a shell each line runs as a command.
settings-notify-me = Notify me
settings-notify-done = When an agent is done or waits for you
settings-notify-done-desc = Finishing a turn counts, and so does a question.
settings-notify-done-short = When done or waiting
settings-notify-waiting = Only when an agent waits for you
settings-notify-waiting-desc = A question or a permission prompt.
settings-notify-waiting-short = Only when waiting
settings-notify-never = Never
settings-notify-never-desc = Watch the session list instead.
settings-notify-note = Only agents molf tracks can notify. A session you’re looking at never does.
settings-per-agent = Per agent
settings-same-as-above = Same as above
settings-agent-claude = Claude Code
settings-agent-codex = Codex
settings-no-key = None
settings-keyboard-note = Keys not listed here always go to the program in the terminal. Every key is in keymap.json.
settings-input = Input
settings-input-default = System Default
settings-microphone-note = The system’s input is the one molf records from. Nothing leaves this Mac but a dictation you send.
settings-new-sessions = New sessions start
settings-login-shell = Login shell ({ $name })
settings-scrollback = Scrollback
settings-scrollback-lines = { $lines ->
    [one] { $lines } line
   *[other] { $lines } lines
}
settings-scrollback-note = Scrollback is kept in the daemon’s memory, never on disk: ten thousand lines of a busy session take a few megabytes.
settings-every-agent = Every agent
settings-names-from-prompt = Name sessions from the first prompt
settings-names-from-agent = Follow the agent’s own title
settings-agents-running = Running now
settings-agent-sessions = { $count ->
    [one] Tracked · { $count } session now
   *[other] Tracked · { $count } sessions now
}
settings-agents-note = Any other agent runs as an ordinary program: no state, no names, no notifications.
settings-dictation-note = Off: the dictation key does nothing and connected devices show no microphone.
settings-speech-model = Speech model
settings-model = Model
settings-api-key = Google API key
settings-api-key-none = Not set
settings-api-key-placeholder = Paste the key
settings-change = Change…
settings-save = Save
settings-clean-up = Clean up
settings-smart = Smart
settings-verbatim = Verbatim
settings-languages = Languages you speak
settings-languages-auto = Detected by itself
settings-vocabulary = Your vocabulary
settings-vocabulary-words = { $count ->
    [one] { $count } word
   *[other] { $count } words
}
settings-edit = Edit…
settings-dictation-footer = Recordings go to Google and come back as text.
settings-listen = Listen on the network
settings-listen-note = Only paired devices get past the encrypted handshake. While on, the daemon keeps running with no window open.
settings-interfaces = Interfaces
settings-no-address = No address now
settings-not-an-address = Not an interface or an address
settings-paired = Paired devices
settings-revoke = Revoke…
settings-revoke-title = Revoke “{ $name }”?
settings-revoke-body = The phone can no longer reach this Mac until it is paired again.
settings-revoke-ok = Revoke
settings-add-phone = Add a phone
settings-menu-bar = Show in menu bar
settings-menu-bar-desc = See which agents wait, open a window, stop the daemon.
settings-idle = Stop when idle
settings-idle-listening = Off while listening
settings-idle-seconds = { $seconds } s
settings-idle-note-listening = Not used while Remote Access listens: the daemon stays up for your devices.
settings-idle-note = Seconds after the last window closes with no terminal left.
