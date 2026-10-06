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
cmd-workspace-toggle-chat = Show Agent as Chat or Terminal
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
cmd-appearance-zoom-in = Zoom in
cmd-appearance-zoom-out = Zoom out
cmd-appearance-reset-zoom = Reset zoom

cmd-settings-open = Settings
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
device-paired-ago = { $unit ->
    [now] Paired just now
    [minute] { $count ->
        [one] Paired a minute ago
       *[other] Paired { $count } minutes ago
    }
    [hour] { $count ->
        [one] Paired an hour ago
       *[other] Paired { $count } hours ago
    }
    [day] { $count ->
        [one] Paired yesterday
       *[other] Paired { $count } days ago
    }
    [month] { $count ->
        [one] Paired a month ago
       *[other] Paired { $count } months ago
    }
   *[year] { $count ->
        [one] Paired a year ago
       *[other] Paired { $count } years ago
    }
}
device-seen-ago = { $unit ->
    [now] Last seen just now
    [minute] { $count ->
        [one] Last seen a minute ago
       *[other] Last seen { $count } minutes ago
    }
    [hour] { $count ->
        [one] Last seen an hour ago
       *[other] Last seen { $count } hours ago
    }
    [day] { $count ->
        [one] Last seen yesterday
       *[other] Last seen { $count } days ago
    }
    [month] { $count ->
        [one] Last seen a month ago
       *[other] Last seen { $count } months ago
    }
   *[year] { $count ->
        [one] Last seen a year ago
       *[other] Last seen { $count } years ago
    }
}
device-connected = Connected now
device-never-seen = Not seen since pairing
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

## The settings window (C13)

settings-title = Settings
settings-close = Close settings
settings-group-app = This app
settings-group-daemon = Daemon
settings-daemon-shared = Shared by every window on this computer and every device connected to it.
settings-open-file = Open { $file } in your editor
settings-daemon-away = The daemon is not connected; its settings show once it is.
settings-daemon-asking = Asking the daemon…
settings-not-saved = Not saved: { $reason }
settings-keymap-broken = keymap.json has an error of its own ({ $detail }). Fix that first.
settings-keymap-not-a-keymap = keymap.json is not in the shape molf reads, so it was not changed.
settings-remove = Remove
settings-more = More
settings-change = Change
settings-again = Again
settings-set-up = Set up
settings-new-sessions = new sessions
settings-lines = lines
settings-seconds = s

settings-appearance = Appearance
settings-appearance-about = Every window on this computer, at once.
settings-mode = Mode
settings-mode-about = System follows the desktop’s light and dark.
settings-mode-system = System
settings-mode-light = Light
settings-mode-dark = Dark
settings-dark-theme = Dark theme
settings-dark-theme-about = Used when the mode is dark. It also colours the terminal.
settings-light-theme = Light theme
settings-light-theme-about = Used when the mode is light.
settings-zoom = Zoom
settings-zoom-about = The interface and the terminals together. The terminal’s font size is its size at 100%.
settings-zoom-value = { $percent }%
settings-language = Language
settings-language-about = Menus, dialogs and messages.
settings-language-follow = Follow the system
settings-language-system = Follow the system · { $language }

settings-terminal = Terminal
settings-terminal-about = How terminals look and behave in this app.
settings-text = Text
settings-font = Font
settings-font-about = Lilex comes with molf; a font that is not installed falls back to it.
settings-font-size = Size
settings-cursor = Cursor shape
settings-cursor-about = Where you type in the terminal. vim and some shells change it themselves while they run.
settings-cursor-block = Block
settings-cursor-bar = Bar
settings-cursor-underline = Underline
settings-behavior = Behavior
settings-bell = Bell
settings-bell-about = When a program rings it, the pane’s border blinks and its tab gets a mark.
settings-bell-flash = Flash
settings-bell-off = Off
settings-copy-on-select = Copy on select
settings-copy-on-select-about = Selected text goes to the clipboard at once, without a copy key.
settings-confirm-paste = Ask before pasting several lines
settings-confirm-paste-about = In a shell each line runs as a command.
settings-confirm-close = Ask before closing a running terminal
settings-confirm-close-about = When a program still runs in it. Off: the tab closes and the program stops.
settings-option-as-alt = Option as Alt
settings-option-as-alt-about = Off: Option types special characters, such as å. Otherwise the Option keys you pick reach programs as Alt, in new sessions.
settings-option-off = Off
settings-option-both = Both
settings-option-left = Left
settings-option-right = Right

settings-notifications = Notifications
settings-notifications-about = When an agent may interrupt you.
settings-notify-me = Notify me
settings-notify-done = When an agent is done or waits for you
settings-notify-done-about = Finishing a turn counts, and so does a question.
settings-notify-waiting = Only when an agent waits for you
settings-notify-waiting-about = A question or a permission prompt.
settings-notify-never = Never
settings-notify-never-about = Watch the session list instead.
settings-how = How
settings-sound = Sound
settings-sound-about = Played with each notification. System default is the desktop’s own.
settings-sound-system = System default
settings-sound-none = No sound
settings-try-it = Try it
settings-send-test = Send test notification
settings-test-about = Shows one now, with the sound above.
settings-test-sent = Sent. If nothing showed up, the desktop blocks molf’s notifications.
settings-notify-note = Only agents molf tracks can notify: see Daemon · Agents. A session you are looking at never notifies.
notify-test-title = molf
notify-test-body = This is how an agent’s notification looks.

settings-keyboard = Keyboard
settings-keyboard-about = Shortcuts of this app.
settings-keys-search = Search by command or by keys
settings-keys-command = Command
settings-keys-keys = Keys
settings-keys-works = Works
settings-keys-everywhere = Everywhere
settings-keys-in-terminal = In a terminal
settings-keys-change = Change the keys
settings-keys-reset = Reset to the default keys
settings-keys-press = Press keys…
settings-keys-recording = Press the new keys. Escape cancels.
settings-keys-needs-modifier = Hold Ctrl, Alt or a platform key with it: a plain key belongs to typing.
settings-keys-not-a-key = molf cannot bind that key.
settings-keys-taken = { $keys } already does “{ $owner }”. Saving moves it to “{ $command }” and leaves “{ $owner }” without it.
settings-keys-save-anyway = Save anyway
settings-keys-note = “In a terminal” works only while a terminal has the focus; there the key never reaches the program. Keys not listed here always go to the program.

settings-microphone = Microphone
settings-microphone-about = The microphone this app records from.
settings-microphone-about-device = The system default follows the desktop when it changes. Pick a device to keep molf on it.
settings-microphone-none-about = Nothing to record from.
settings-microphone-follow = System default
settings-microphone-default = System default · { $name }
settings-microphone-default-none = System default
settings-no-microphone = No microphone
settings-input-level = Input level
settings-input-level-about = Say something: the bar should reach the middle.
settings-check = Check
settings-check-about = Record five seconds and play them back. Nothing leaves this computer.
settings-record-test = Record a test
settings-recording = Recording
settings-check-stopping = Finishing the recording…
settings-play = Play the recording
settings-only-silence = Only silence came in.
settings-only-silence-about = A working microphone always hears a little noise. This one is probably muted in the system’s sound settings.
settings-no-microphone-found = No microphone found.
settings-no-microphone-plug = Plug one in and open this page again.
settings-used-for = Used for
settings-dictation-on = On in the daemon: what you say becomes text.
settings-dictation-off = Off in the daemon: the key does nothing yet.

settings-sessions = Sessions
settings-sessions-about = How the daemon starts and keeps terminals.
settings-shell = Shell
settings-shell-about = What a new terminal starts. By default, your login shell.
settings-shell-login = Login shell
settings-shell-other = Other…
settings-scrollback = Scrollback
settings-scrollback-about = Lines you can scroll back per session. Kept in the daemon’s memory, never on disk: ten thousand lines of a busy session take a few megabytes.
settings-shell-integration-note = Shell integration stays on and out of sight: it is how the session list learns a terminal’s folder. Turning it off is left to daemon.json.
settings-running-now = Running now · { $sessions ->
    [one] one session
   *[other] { $sessions } sessions
}, { $agents ->
    [0] no agent working
    [one] one agent working
   *[other] { $agents } agents working
}
settings-restart = Restart the daemon
settings-restart-about = For when it misbehaves. Every session ends with it; windows and phones reconnect on their own.
settings-restart-button = Restart…
settings-restart-title = Restart the daemon?
settings-restart-body = { $sessions ->
    [0] No session is running.
    [one] One session ends with it
   *[other] { $sessions } sessions end with it
}{ $sessions ->
    [0] {""}
   *[other] { $agents ->
        [0] .
        [one] , one agent among them still working.
       *[other] , { $agents } agents among them still working.
    }
} The daemon starts again at once.
settings-restart-confirm = Restart
settings-stop-all = Stop every session
settings-stop-all-about = Programs and agents in them stop; the daemon keeps running.
settings-stop-all-button = Stop all…
settings-stop-all-title = { $sessions ->
    [one] Stop the one session?
   *[other] Stop all { $sessions } sessions?
}
settings-stop-all-body = { $agents ->
    [0] Every program in them stops.
    [one] Every program in them stops, and so does the one agent still working.
   *[other] Every program in them stops, and so do the { $agents } agents still working.
}
settings-stop-all-confirm = Stop all
settings-both-ask = Both ask first and say what is running.

settings-agents = Agents
settings-agents-about = The coding agents molf follows: their state and their names.
settings-every-agent = Every agent
settings-track = Track state
settings-track-about = molf starts each agent with its hooks for that run and learns working, waiting and done. No file of yours is changed. New sessions only.
settings-names-from-prompt = Name sessions from the first prompt
settings-names-from-prompt-about = A session you have not named takes the first thing you ask.
settings-found = Found on this computer · { $count }
settings-refresh = Refresh
settings-refresh-about = Look through the daemon’s PATH again
settings-agent-checking = Checking its version…
settings-agent-untracked = Not tracked: tracking is off for every agent.
settings-agent-not-found = Not on the daemon’s PATH; tracked wherever a terminal finds it.
settings-agent-tracked = { $sessions ->
    [0] Tracked
    [one] Tracked · one session now
   *[other] Tracked · { $sessions } sessions now
}
settings-agent-too-old = Older than { $minimum }: runs as an ordinary program.
settings-agent-unreadable = Its version could not be read: runs as an ordinary program.
settings-agent-failed = Not set up: { $detail }
settings-agents-note = molf knows Claude Code and Codex. Any other agent runs as an ordinary program: no state, no names, no notifications. A name you gave by hand always wins.
settings-agent-about = Tracked by molf through its hooks.
settings-program = Program
settings-agent-command = Command
settings-agent-command-about = What runs when you type { $command } in a session. molf adds its hooks for that run and changes no file of yours.
settings-agent-not-on-path = Not on the daemon’s PATH
settings-agent-state = State
settings-names = Names
settings-follow-title = Follow Claude’s own title
settings-follow-title-about = When Claude names the conversation, the session takes that name and keeps up with it.
settings-codex-names = From your first prompt only
settings-codex-names-about = Codex gives its conversations no title, so there is nothing more to follow.
settings-agent-note = What holds for every agent — tracking, names from the first prompt — is set once, on the Agents page.

settings-dictation = Dictation
settings-dictation-about = Speech to text, done by the daemon for every window and device.
settings-dictation-switch-about = Off: the dictation key does nothing and connected devices show no microphone.
settings-speech-model = Speech model
settings-model = Model
settings-model-google = Google · cloud
settings-model-google-about = Recordings go to Google and come back as text.
settings-provider-google = Google
settings-model-options = options of this model
settings-google-key = Google API key
settings-google-key-about = Empty: read from GEMINI_API_KEY in the daemon’s environment.
settings-key-placeholder = From GEMINI_API_KEY
settings-key-show = Show
settings-key-hide = Hide
settings-clean-up = Clean up
settings-clean-up-about = Smart drops fillers and self-corrections and writes numbers as numbers. Verbatim keeps every word.
settings-mode-smart = Smart
settings-mode-verbatim = Verbatim
settings-languages = Languages you speak
settings-languages-about = A hint, several allowed, as tags such as ru-RU. None: Gemini detects the language itself.
settings-language-add = Add a language, Enter
settings-vocabulary = Vocabulary
settings-vocabulary-gemini = Gemini reads your whole list with every recording.
settings-uses-words = { $count ->
    [0] No words yet
    [one] Uses one word
   *[other] Uses { $count } words
}
settings-your-vocabulary = Your vocabulary
settings-words = { $count ->
    [one] one word
   *[other] { $count } words
}
settings-vocabulary-about = Names and jargon, written the way they should come out. One list for every model: switching models keeps it.
settings-word-add = Add a word, Enter
settings-try-title = Say a sentence and see what comes out.
settings-try-listening = Listening… press Stop when done.
settings-try-waiting = Turning it into text…
settings-try-start = Start
settings-try-stop = Stop
settings-try-again = Again
settings-try-microphone = Through this computer’s microphone: { $microphone }.
settings-try-took = { $model } · { $seconds } s

settings-remote = Remote access
settings-remote-about = Reaching this computer’s sessions from another device.
settings-listen = Listen on the network
settings-listen-about = Opens a TCP port on the interfaces below. Only paired devices get past the encrypted handshake. While on, the daemon keeps running with no window open.
settings-remote-off = No port is open. Paired devices cannot reach this computer.
settings-remote-listening = Listening on { $entries }. { $devices ->
    [0] No device connected.
    [one] One device connected.
   *[other] { $devices } devices connected.
}
settings-remote-nothing-bound = On, but nothing is listened on yet: none of the interfaces below has an address, or the port is taken. { $devices ->
    [0] No device connected.
    [one] One device connected.
   *[other] { $devices } devices connected.
}
settings-interfaces = Interfaces
settings-listen-bound = Listening
settings-listen-not-bound = Not listening
settings-listen-off = Off
settings-listen-remove = Stop listening here
settings-listen-pick = Interfaces of this computer
settings-listen-add = Add
settings-listen-add-about = Pick one this computer has, or type an interface or an address with a port. Never every interface at once.
settings-paired-devices = Paired devices
settings-pair-phone = Pair a phone
settings-copy-fingerprint = Copy fingerprint
settings-revoke = Revoke…
settings-revoke-title = Revoke { $name }?
settings-revoke-body = It loses this computer and its connection ends now. To come back it scans a new code.
settings-revoke-note = Revoke forgets the device and drops its connection; to come back it scans a new code.

settings-background = Background
settings-background-about = What the daemon does when no window is open.
settings-tray = Tray icon
settings-tray-about = Open a window, stop the daemon, see which agents wait. On Linux it needs a tray host: KDE, waybar, quickshell; GNOME with AppIndicator.
settings-idle = Stop when idle
settings-idle-about = Seconds after the last window closes with no terminal left.
settings-idle-remote = Not used while Remote access listens: the daemon stays up for your devices.

## The chat view of a Claude Code session (D200)

view-terminal = Terminal
view-chat = Chat
chat-placeholder = Message Claude Code. Enter sends, Shift+Enter is a new line
chat-send = Send
chat-interrupt = Interrupt
chat-working = Working
chat-allow = Allow
chat-deny = Deny
chat-tool-failed = failed
chat-effort = Effort
chat-effort-low = Low effort
chat-effort-medium = Medium effort
chat-effort-high = High effort
chat-effort-xhigh = Extra high effort
chat-effort-max = Maximum effort
chat-mode-default = Asks before acting
chat-mode-accept-edits = Accepts edits
chat-mode-plan = Plans only
chat-mode-auto = Auto mode
chat-mode-bypass = Asks nothing
chat-mode-dont-ask = Denies what it would ask
settings-chat-section = Chat
settings-chat = Chat view for Claude Code
settings-chat-about = Claude Code gets molf's plugin, and its tab can switch to a chat: answers as they are written, permission requests as buttons. The terminal stays as it was.
