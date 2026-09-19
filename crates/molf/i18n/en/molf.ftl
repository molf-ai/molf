# Every string a person reads. English is the fallback and is complete by
# construction: a key that is not here is a build error. Command labels
# (cmd-*) are named by the registry in molf-keymap; tests/catalogue.rs checks
# that each of them is here.

agent-done = turn finished
agent-idle = idle
agent-present = agent: { $name }
agent-unknown = state unknown
agent-waiting = waiting for you
agent-working = working
check-exists = Already a project: { $name }
check-folder = Folder
check-git-nobranch = Git repository
check-git-root = Git repository at { $root } · { $branch }
check-inside = Inside project { $name }
check-no-folder = No such folder
cli-lifecycle-exited = exited { $code }
cli-lifecycle-failed = failed
cli-lifecycle-interrupted = interrupted
cli-lifecycle-missing-cwd = folder missing
cli-lifecycle-running = running
cli-lifecycle-stopped = stopped
cli-lifecycle-unknown = unknown
cli-list-empty = No sessions.
cli-no-answer = The daemon did not answer.
cli-no-daemon = Could not reach or start the daemon: { $reason }
cli-no-such-folder = No such folder: { $path }
cli-spawn-no-folder = The folder for the new session does not exist.
cli-spawned = Started session { $ordinal }: { $name }
cli-status-absent = No daemon is running on { $socket }.
cli-status-running = molf daemon { $version } · protocol { $protocol } · run { $run } · up { $uptime } s
cli-status-sessions = { $total ->
    [one] { $total } session
   *[other] { $total } sessions
}, { $running } running
cli-stop-absent = No daemon is running; nothing to stop.
cli-stop-done = The daemon is stopping.
cmd-appearance-select-mode-dark = Appearance: dark
cmd-appearance-select-mode-light = Appearance: light
cmd-appearance-select-mode-system = Appearance: follow the system
cmd-appearance-select-theme = Theme: { $name }
cmd-files-collapse = Collapse folder
cmd-files-expand = Expand folder
cmd-files-open = Open file
cmd-files-open-folder = Open folder…
cmd-files-open-in-split = Open file in a split
cmd-files-refresh = Refresh Files
cmd-files-reveal-active-file = Reveal the active file
cmd-files-select-next = Next file
cmd-files-select-previous = Previous file
cmd-git-commit = Commit
cmd-git-open-diff = Open diff
cmd-git-open-file = Open file
cmd-git-pin-repository = Pin repository…
cmd-git-refresh = Refresh Source Control
cmd-git-stage = Stage
cmd-git-unstage = Unstage
cmd-keymap-cancel-recording = Cancel
cmd-keymap-open = Keyboard shortcuts
cmd-keymap-open-file = Open keymap.json
cmd-projects-activate = Show session
cmd-projects-bring-here = Bring session here
cmd-projects-bring-selected = Bring session here
cmd-projects-close = Close session or remove project
cmd-projects-close-all-sessions = Close all sessions of the project
cmd-projects-close-session = Close session
cmd-projects-collapse = Collapse
cmd-projects-confirm-dialog = Confirm
cmd-projects-expand = Expand
cmd-projects-leave-list = Back to the terminal
cmd-projects-move-session = Move session to…
cmd-projects-new-project-from-session = Move session to a new project…
cmd-projects-new-terminal-at-cursor = New terminal here
cmd-projects-open-folder = Open the project folder
cmd-projects-open-in-new-window = Open session in a new window
cmd-projects-remove-project = Remove project
cmd-projects-rename = Rename
cmd-projects-rename-project = Rename project
cmd-projects-rename-session = Rename session
cmd-projects-select-next = Next row
cmd-projects-select-previous = Previous row
cmd-settings-open = Settings
cmd-settings-open-file = Open settings.json
cmd-terminal-clear-scrollback = Clear scrollback
cmd-terminal-close-search = Close search
cmd-terminal-copy = Copy
cmd-terminal-find = Find
cmd-terminal-find-next = Find next
cmd-terminal-find-previous = Find previous
cmd-terminal-paste = Paste
cmd-terminal-restart-session = Restart session
cmd-terminal-scroll-page-down = Scroll page down
cmd-terminal-scroll-page-up = Scroll page up
cmd-terminal-scroll-to-bottom = Scroll to bottom
cmd-terminal-scroll-to-top = Scroll to top
cmd-terminal-send-keystroke = Send key to the terminal
cmd-viewer-find = Find in document
cmd-viewer-find-next = Find next in document
cmd-viewer-find-previous = Find previous in document
cmd-viewer-next-change = Next change
cmd-viewer-previous-change = Previous change
cmd-viewer-select-language = Select language…
cmd-viewer-show-preview = Show preview
cmd-viewer-show-source = Show source
cmd-workspace-activate-tab = Go to tab { $n }
cmd-workspace-close-tab = Close tab
cmd-workspace-close-window = Close window
cmd-workspace-command-palette = Command palette
cmd-workspace-detach-tab = Open tab in new window
cmd-workspace-focus-files = Go to Files
cmd-workspace-focus-pane-down = Focus pane below
cmd-workspace-focus-pane-left = Focus pane to the left
cmd-workspace-focus-pane-right = Focus pane to the right
cmd-workspace-focus-pane-up = Focus pane above
cmd-workspace-focus-projects = Go to Projects
cmd-workspace-move-tab-left = Move tab left
cmd-workspace-move-tab-right = Move tab right
cmd-workspace-move-tab-to-pane-down = Move tab to pane below
cmd-workspace-move-tab-to-pane-left = Move tab to pane on the left
cmd-workspace-move-tab-to-pane-right = Move tab to pane on the right
cmd-workspace-move-tab-to-pane-up = Move tab to pane above
cmd-workspace-move-tab-to-window = Move tab to window
cmd-workspace-new-project = New project…
cmd-workspace-new-terminal = New terminal
cmd-workspace-next-tab = Next tab
cmd-workspace-open-window = New window
cmd-workspace-previous-tab = Previous tab
cmd-workspace-quit = Close all windows
cmd-workspace-quit-and-stop-sessions = Quit and stop all sessions
cmd-workspace-split-down = Split down
cmd-workspace-split-right = Split right
cmd-workspace-switch-session = Find a session
cmd-workspace-toggle-bottom-dock = Show or hide the bottom dock
cmd-workspace-toggle-files = Show or hide Files
cmd-workspace-toggle-git = Show or hide Source Control
cmd-workspace-toggle-left-dock = Show or hide the left dock
cmd-workspace-toggle-projects = Show or hide Projects
cmd-workspace-toggle-right-dock = Show or hide the right dock
confirm-close-project = An agent is running in { $project }. Close all of its sessions?
confirm-close-session = An agent is running in “{ $name }”. Close it anyway?
confirm-close-title = Close?
confirm-remove-project = Remove { $project } from the list? Its sessions stay open.
confirm-remove-title = Remove?
daemon-connecting = Connecting to the daemon…
daemon-lost = Connection to the daemon lost. Reconnecting…
daemon-not-found = No daemon answered on { $path }. See { $log }.
daemon-start = Start the daemon
daemon-stopped = The daemon was stopped. Sessions are not running.
error-conflict = The settings file changed in the meantime. Nothing was written.
error-failed = That did not work.
error-missing = Not found.
error-no-such-session = That session no longer exists.
error-refused = That is not possible right now.
error-refused-busy = Another operation is still running here.
error-refused-conflicted = A merge or rebase is in progress. Finish it in a terminal first.
error-refused-not-a-directory = That is not a folder.
error-refused-nothing-to-commit = Nothing is staged, or the message is empty.
error-refused-observer = This client can only watch that session.
error-refused-outside-root = That path is outside the open folder.
error-refused-project-exists = That folder is already a project, or inside one.
error-refused-queue-full = The program is not reading its input. Nothing was sent.
error-refused-session-running = The session still has a running process.
error-refused-shutting-down = The daemon is shutting down.
error-stale = It changed in the meantime. Nothing was done; look again and retry.
error-stale-incarnation = That process has already been replaced. Nothing was sent.
error-too-large = Too large.
error-unknown = It is not known whether that took effect. Check before trying again.
error-unsupported = This daemon does not support that.
files-empty = Empty folder
files-error = This folder could not be read
files-load-more = Load more
files-loading = Reading…
files-missing = Folder not found
files-no-folder = No folder is open.
files-not-a-folder = Not a folder
files-outside-root = That file is outside the open folder. Use Open folder to go there.
files-permission-denied = Permission denied
group-no-project = No project
keymap-title = Keyboard shortcuts
new-project-browse = Browse…
new-project-cancel = Cancel
new-project-create = Create
new-project-path = Path
new-project-title = New project
notify-done-title = { $name } finished its turn
notify-waiting-title = { $name } is waiting
panel-files = Files
panel-git = Source Control
panel-projects = Projects
paste-confirm-lines = { $count ->
    [one] The clipboard holds { $count } line. Paste it?
   *[other] The clipboard holds { $count } lines. Paste them?
}
paste-confirm-title = Paste?
picker-placeholder = Move to…
project-missing = Folder not found
projects-close-all = Close all sessions
projects-empty = No projects yet · New project…
projects-name-placeholder = Project name
projects-new-project = New project…
projects-new-terminal = New terminal
projects-open-folder = Open folder
projects-remove = Remove project
projects-rename = Rename project
quit-stop-agents = An agent is still running in { $name }.
quit-stop-body = { $count ->
    [one] { $count } session will end, and the daemon will stop.
   *[other] { $count } sessions will end, and the daemon will stop.
}
quit-stop-title = Stop all sessions?
reattach = Put back into the window it came from
search-close = Close
search-no-match = No matches
search-placeholder = Find in terminal
session-bring-here = Bring here
session-close = Close session
session-elsewhere = { $project }
session-elsewhere-branch = { $project } · { $branch }
session-exited = The process exited with code { $code }.
session-failed = The process could not be started.
session-folder-branch = { $folder } · { $branch }
session-folder-unavailable = Folder unavailable: { $path }
session-history-lost = Earlier output was lost when the daemon restarted.
session-in-window = window { $n }
session-interrupted = The daemon was restarted; this session has no process.
session-move-to = Move to { $project }
session-move-to-menu = Move to
session-move-to-new-project = Move to new project…
session-move-to-window = Move to window { $n }
session-name-placeholder = Session name
session-not-connected = not connected
session-not-open = not open
session-open-in-window = Open in new window
session-rename = Rename
session-restart = Restart
session-stopped = This session was stopped.
settings-broken = The file has a syntax error at line { $line }, column { $column }. Nothing was written.
settings-conflict = The file was changed by something else. Nothing was written.
settings-invalid = That value is not valid. Nothing was written.
settings-title = Settings
settings-write-failed = The file could not be written.
state-unusable = The saved window layout could not be read ({ $reason }). It was kept as { $path }.
status-problems = { $count ->
    [one] { $count } problem in settings or keymap
   *[other] { $count } problems in settings or keymap
}
status-summary = { $projects ->
    [one] { $projects } project
   *[other] { $projects } projects
} · { $sessions ->
    [one] { $sessions } session
   *[other] { $sessions } sessions
}
status-windows = { $count ->
    [one] { $count } window
   *[other] { $count } windows
}
tab-close = Close tab
tab-untitled = Terminal
terminal-screen = Terminal
theme-menu = Theme
theme-mode-dark = Dark
theme-mode-light = Light
theme-mode-system = Follow the system
window-title = molf
window-title-numbered = molf — { $n }
