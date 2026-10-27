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
# `--import-orca` (spec/sessions.md S12): what it found in Orca and did.
import-orca-not-found = No Orca data was found in { $path }.
import-orca-unreadable = Orca’s data could not be read: { $detail }
import-orca-added = Added { $name }: { $path } on { $host }.
import-orca-added-here = Added { $name }: { $path } on this machine.
import-orca-kept = Already there: { $name }.
# A project brought in line with Orca where the person did not change it here (D394).
import-orca-renamed = Renamed { $old } to { $name }, as in Orca.
import-orca-icon = { $name }: the mark { $icon }, as in Orca.
import-orca-color = { $name }: the colour { $color }, as in Orca.
# Each host of settings.json is read over ssh for its own Orca (D394).
import-orca-reading-host = Reading Orca on { $host }…
import-orca-none-on-host = { $host } has no Orca.
import-orca-host-unreadable = Orca on { $host } could not be read: { $detail }
import-orca-skipped-home = Left out { $path } on { $host }: a home folder would take every session there.
import-orca-skipped-home-here = Left out { $path } on this machine: a home folder would take every session here.
import-orca-skipped-host = Left out { $path }: Orca’s host { $host } has no name flof knows.
import-orca-not-a-host = { $host } is not one of the hosts of settings.json yet: connect it with “Connect a host…” to see its sessions under these projects.
import-orca-written = Projects written to { $path }.
import-orca-nothing-new = Nothing new: every project from Orca is already in { $path }.
import-orca-not-saved = settings.json was not written: { $reason }
cli-revoke-alone = --revoke goes with --devices.
cli-no-server = molf-server could not be run from beside molf: { $error }
cli-server-missing = molf-server is missing: it should be at { $path }.

## The tray icon (TR4)

tray-title = flof
tray-sessions = { $count ->
    [one] { $count } session
   *[other] { $count } sessions
}
tray-agents-waiting = { $count ->
    [one] { $count } agent waiting
   *[other] { $count } agents waiting
}
tray-open-window = Open window
tray-stop-daemon = Stop daemon

## The tray's widget (TR9–TR11)

tray-needs-you = Needs you
tray-working = Working
tray-finished = Finished
tray-other = Other
tray-project-on = { $project } · { $host }
tray-other-on = Other · { $host }
tray-more = { $count ->
    [one] { $count } more in flof…
   *[other] { $count } more in flof…
}
tray-quiet = No agent is working or waiting
tray-count-working = { $count ->
    [one] { $count } agent working
   *[other] { $count } agents working
}
tray-count-needs-you = { $count ->
    [one] { $count } needs you
   *[other] { $count } need you
}
tray-count-finished = { $count ->
    [one] { $count } finished while you were away
   *[other] { $count } finished while you were away
}
tray-limits = Claude · 5h { $five }% · Week { $week }%
tray-limits-five-hour = Claude · 5h { $five }%
tray-limits-week = Claude · Week { $week }%
tray-limits-on = { $host } · Claude · 5h { $five }% · Week { $week }%
tray-limits-five-hour-on = { $host } · Claude · 5h { $five }%
tray-limits-week-on = { $host } · Claude · Week { $week }%
tray-open = Open flof
tray-settings = Settings…
tray-hide-menu-bar = Hide from menu bar
tray-hide-tray = Hide from tray
tray-quit = Quit flof

daemon-connecting = Connecting to the daemon…
daemon-connecting-on = Connecting to the daemon on { $host }…
daemon-reconnecting = The connection to the daemon was lost. Reconnecting…
daemon-reconnecting-on = The connection to the daemon on { $host } was lost. Reconnecting…
daemon-failed = The daemon could not be started. See { $log }
daemon-failed-on = The daemon on { $host } could not be started. See { $log }
daemon-seat-taken = Another flof window is connected to the daemon now. This one no longer follows it; close it and use the other.
daemon-seat-taken-on = Another flof window is connected to the daemon on { $host } now. This one no longer follows it; close it and use the other.
daemon-net-listen = This entry of net.listen in daemon.json is not listened on. { $detail }
daemon-net-identity = The daemon cannot read its own key for phones and does not listen for them; it does not make a new key, which would unpair every phone. { $detail }
device-paired = { $name } paired.
daemon-no-session-list = The daemon did not send the list of sessions: { $reason } Restart flof to try again.
daemon-no-session-list-on = The daemon on { $host } did not send the list of sessions: { $reason } Restart flof to try again.
# A problem of another host's daemon: where, on which host.
problem-place-on = { $host }: { $place }

error-failed = That did not work.
error-failed-on = That did not work on { $host }.
error-refused-ended = The program in that session has ended.
input-ended = “{ $name }” has ended
input-ended-on = “{ $name }” on { $host } has ended
input-ended-body = What you typed did not reach it.
error-missing = Not found.
error-no-such-session = That session no longer exists.
error-refused = That is not possible right now.
error-refused-busy = Another operation is still running here.
error-refused-observer = This client can only watch that session.
error-refused-local-only = Only a window of that host may do that.
error-refused-net-disabled = The network is off in daemon.json.
error-refused-pairing-closed = The pairing window is closed.
error-refused-no-such-device = No such device.
error-refused-no-address = No interface named in net.listen has an address.
error-refused-queue-full = The program is not reading its input. Nothing was sent.
error-refused-session-running = The session still has a running process.
error-refused-program-running = A program is running in the session.
error-refused-shutting-down = The daemon is shutting down.
error-refused-shutting-down-on = The daemon on { $host } is shutting down.
error-refused-agent-asking = The agent is waiting for your answer. Answer it first; the message was not sent.
error-stale = The history moved in the meantime. Nothing was copied; select again.
error-stale-incarnation = That process has already been replaced. Nothing was sent.
error-too-large = Too large to send at once.
error-unknown = It is not known whether that took effect. Check before trying again.
error-unsupported = This daemon does not support that.
error-unsupported-on = The daemon on { $host } does not support that.

search-close = Close search
search-no-match = No matches
search-placeholder = Find in terminal

session-failed = The process could not be started.
session-not-connected = Not connected

state-unusable = The saved layout could not be read ({ $reason }); it was kept as { $path }.
state-not-saved = The layout could not be saved ({ $reason }). It is tried again with the next change.
state-untouchable = The saved layout could not be read ({ $reason }). It was left in { $path }, and the layout is not saved until flof starts again.

tab-close = Close tab
tab-hide = Hide tab
terminal-screen = Terminal

window-title = flof
window-title-numbered = flof — { $n }
window-title-project = { $project } — flof
window-title-project-numbered = { $project } — flof { $n }
window-badge = Window { $n }

cmd-workspace-new-terminal = New terminal
cmd-workspace-new-agent = New agent
cmd-workspace-new-codex = New Codex
cmd-workspace-new-worktree = New worktree…
cmd-workspace-new-session-on = New session on…
cmd-workspace-connect-host = Connect a host…
cmd-workspace-disconnect-host = Disconnect a host…
cmd-workspace-close-tab = Close tab
cmd-workspace-cancel-drag = Cancel drag
cmd-workspace-split-right = Split right
cmd-workspace-split-down = Split down
cmd-workspace-detach-tab = Move tab into a window of its own, or back
cmd-workspace-move-tab-to-window = Move tab to window { $window }
cmd-workspace-next-tab = Next tab
cmd-workspace-previous-tab = Previous tab
cmd-workspace-move-tab-left = Move tab left
cmd-workspace-move-tab-right = Move tab right
cmd-workspace-activate-tab = Go to tab { $n }
cmd-workspace-focus-pane-up = Focus pane above
cmd-workspace-focus-pane-down = Focus pane below
cmd-workspace-focus-pane-left = Focus pane to the left
cmd-workspace-focus-pane-right = Focus pane to the right
cmd-workspace-move-tab-to-pane-up = Move tab to the pane above
cmd-workspace-move-tab-to-pane-down = Move tab to the pane below
cmd-workspace-move-tab-to-pane-left = Move tab to the pane on the left
cmd-workspace-move-tab-to-pane-right = Move tab to the pane on the right
cmd-workspace-toggle-sidebar = Show or hide the session list
cmd-workspace-toggle-changes = Show or hide changes
cmd-workspace-focus-sidebar = Go to the session list
cmd-workspace-command-palette = Command palette
cmd-workspace-switch-session = Switch session
cmd-workspace-switch-project = Switch project…
cmd-workspace-next-project = Next project
cmd-workspace-previous-project = Previous project
cmd-workspace-new-window = New window
cmd-workspace-quit = Quit
cmd-workspace-quit-and-stop-sessions = Quit and stop all sessions

cmd-sessions-select-next = Next session
cmd-sessions-select-previous = Previous session
cmd-sessions-show = Show session
cmd-sessions-show-nth = Go to session { $n }
cmd-sessions-rename = Rename session
cmd-sessions-reset-name = Reset name
cmd-sessions-open-in-new-window = Open in new window
cmd-sessions-stop = Stop session
cmd-sessions-toggle-pin = Pin or unpin session
cmd-sessions-leave-list = Back to the terminal

cmd-projects-add = Add project…
cmd-projects-add-folder = Add folder to project…
cmd-projects-remove = Remove project…

cmd-switcher-show-here = Show the session in this window

cmd-terminal-send-keystroke = Send key to the terminal
cmd-terminal-copy = Copy
cmd-terminal-paste = Paste
cmd-terminal-find = Find
cmd-terminal-find-next = Find next
cmd-terminal-find-previous = Find previous
cmd-terminal-close-search = Close search
cmd-terminal-scroll-page-up = Scroll page up
cmd-terminal-scroll-page-down = Scroll page down
cmd-terminal-scroll-to-top = Scroll to top
cmd-terminal-scroll-to-bottom = Scroll to bottom
cmd-terminal-toggle-compose = Write a message under the terminal
cmd-terminal-toggle-chat = Show the agent as a chat

cmd-voice-dictate = Start or stop dictation
cmd-voice-cancel = Cancel dictation

cmd-appearance-select-theme = Theme: { $name }
cmd-appearance-browse-themes = Select Theme…
theme-picker-placeholder = Find a theme
theme-picker-empty = No theme matches.
theme-picker-current = Current
cmd-appearance-select-mode-system = Appearance: follow the system
cmd-appearance-select-mode-light = Appearance: light
cmd-appearance-select-mode-dark = Appearance: dark
cmd-appearance-zoom-in = Zoom in
cmd-appearance-zoom-out = Zoom out
cmd-appearance-reset-zoom = Reset zoom

cmd-settings-open = Settings
cmd-settings-open-file = Open settings.json
cmd-keymap-open-file = Open keymap.json
cmd-daemon-open-file = Open daemon.json
cmd-daemon-pair-phone = Pair a phone
cmd-daemon-paired-devices = Paired devices
cmd-integrations-publish-clipboard = Publish clipboard to paste.dev.su

## Pairing a phone (MB4)

pair-title = Pair a phone
pair-paired-title = Paired
pair-opening = Asking the daemon for a code…
pair-step-open = Open flof on your phone.
pair-step-tap = Tap Pair a host. With a host already paired, it is in the host list.
pair-step-scan = Point the camera at this code.
pair-fresh = A fresh code every 5 minutes
pair-cannot-connect = The phone cannot connect?
pair-reach = The phone has to reach one of these addresses: the same Wi-Fi, or Tailscale on both.
pair-reach-firewall = Windows Defender Firewall has to allow molf-server on this network. Windows asks once for private networks and once for public ones; if the answer was Cancel, allow molf-server in Windows Security → Firewall & network protection → Allow an app through firewall.
pair-copy-link = Copy link
pair-copy-why = to open it on the phone by hand.
pair-link-copied = Link copied.
pair-done = Done
pair-paired = The phone is paired
pair-paired-name = { $name } is paired
pair-paired-about = It sees this host’s sessions now and reconnects on its own.
pair-failed = That phone brought a code that did not match. Here is a new one: scan it again.
pair-net-disabled = The network is off. Turn on Listen on the network on this page first.
pair-no-address = None of the interfaces on this page has an address right now.
devices-none = No phone is paired with this host.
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

sessions-title = Sessions
sidebar-search = Search or run…
island-empty-new-agent = New agent on { $host }
island-empty-new-codex = New Codex on { $host }
# Claude Code on the first of openrouter.models (D460): on a host whose
# OpenRouter key is connected, unless DeepSeek is ticked off the "+".
island-empty-new-deepseek = New DeepSeek on { $host }
island-empty-new-worktree = New worktree…
island-empty-new-terminal = New terminal on { $host }
island-empty-resume = Resume a Claude conversation
island-empty-open-project = Open a project
status-rtt = { $ms } ms
agent-state-working = Working
agent-state-needs-you = Needs you
agent-state-done = Done
agent-state-idle = Idle
agent-state-failed = Didn’t start
time-now = now
time-minutes = { $n }m
time-hours = { $n }h
time-days = { $n }d
sessions-new-terminal = New terminal
# The "+" of the tab bar and of a project's head, and its menu (D445).
# Claude Code and Codex are product names; "Agent" stands in for Claude
# Code when agent.command starts another agent.
plus-new = New session…
plus-new-here = New session here…
plus-claude = Claude Code
plus-codex = Codex
plus-agent = Agent
plus-terminal = Terminal
# The submenu of Claude Code on OpenRouter's models (D459): a vendor's name,
# its items the model ids as data. Shown only on a host whose OpenRouter key
# is connected.
plus-openrouter = DeepSeek
# A word of agent.command that Claude Code on OpenRouter is not started with
# (D459), quoted as typed: nothing starts until the line is changed.
plus-openrouter-word = Claude Code on OpenRouter starts with the words of the Claude Code line, and “{ $word }” is not a plain one: no spaces, quotes or ~. Change the line in Settings, Agents.
# The header of the menu a right click on a "+" opens (D460): each entry the
# "+" could offer, ticked while it does; "+" is the button's name.
plus-show-in = Show in +
session-in-window = window { $n }
session-not-open = not open
session-bring-here = Bring here
move-to-window = Move to window { $n }
window-reattach = Put back into the window it came from
session-name-placeholder = Session name
session-rename = Rename
session-reset-name = Reset name
session-open-in-new-window = Open in new window
session-stop = Stop
# A port a session listens on (D330, D331): the number is the port, as the host has it.
port-open = Open localhost:{ $port } in the browser
port-forward-open = Forward { $port } here and open it in the browser
port-forwarding = Forwarding { $port }…
port-forwarded = Forwarded to localhost:{ $local }. Click to open it.
# Its own number was taken on this machine (D447).
port-forwarded-elsewhere = Port { $port } is taken on this machine: forwarded to localhost:{ $local } instead. Click to open it.
port-stop-forwarding = Stop forwarding { $port }
port-no-free = No port near { $port } is free on this machine to forward it to.
port-forward-failed = Port { $port } could not be forwarded: { $reason }
# The × on a port's chip (D432): stops what listens there on the session's host.
# The "-on" forms name the host, when the window has several (D258, D435).
port-stop = Stop the server on port { $port }
port-stop-not-listening = Nothing of this session listens on port { $port } any more.
port-stop-not-listening-on = Nothing of this session listens on port { $port } on { $host } any more.
port-stop-own = Port { $port } is held by a session's program, an agent or the daemon, and is not stopped from here.
port-stop-own-on = Port { $port } on { $host } is held by a session's program, an agent or the daemon, and is not stopped from here.
port-stop-refused = The server on port { $port } could not be stopped: { $detail }
port-stop-refused-on = The server on port { $port } on { $host } could not be stopped: { $detail }
port-stop-survived = The server on port { $port } still listens after it was killed.
port-stop-survived-on = The server on port { $port } on { $host } still listens after it was killed.

## Projects in the list (spec/sessions.md S12)

sessions-section-other = Other
# This machine's "Other" folder while another host's stands beside it (D311).
sessions-section-this-mac = This Mac
sessions-section-this-computer = This computer
project-new-terminal = New terminal here
project-new-agent = New agent here
project-new-codex = New Codex here
project-new-worktree = New worktree…
project-add-folder = Add folder…
project-remove = Remove project
project-keep = Keep as project
project-rename = Rename
project-name-placeholder = Project name
project-change-icon = Change icon…
# Worktrees of tools — Claude Code's, ~/worktrees, locked ones — shown too (D332).
project-show-all-worktrees = Show all worktrees
# What a folder's agents are doing, as a screen reader says the glyphs beside
# its name (D390).
project-activity = Agents: { $waiting } waiting for you, { $working } working, { $done } finished
# A project's past conversations, from its head's menu (D392).
project-resume = Resume conversation
# A conversation deleted for good from its line's menu or its project's
# (D444): moved to the host's trash, an Undo for a few seconds.
project-delete-conversation = Delete conversation
conversation-delete = Delete
conversation-deleted = Deleted “{ $title }”.
conversation-stopped-deleted = Stopped “{ $name }” and deleted its conversation.
conversation-undo = Undo
conversation-delete-running = “{ $title }” may be open in a running agent: stop it, or try again in a minute.
conversation-delete-gone = “{ $title }” is gone already.
conversation-delete-outside = “{ $title }” is not a conversation flof deletes.
conversation-delete-failed = “{ $title }” could not be moved to the trash: { $detail }
conversation-restore-occupied = The conversation was not put back: another file is where it was.
conversation-restore-gone = The conversation is no longer in the trash.
conversation-restore-failed = The conversation could not be put back: { $detail }
# "Stop and delete" stopped the session; what became of its conversation.
stop-delete-none = Stopped “{ $name }”. Its agent was in no conversation flof knows of: nothing was deleted.
stop-delete-did-not-stop = Stopped “{ $name }”, but Claude Code had not exited in time: its conversation is kept.
stop-delete-running = Stopped “{ $name }”. Its conversation may be open in another session and is kept.
stop-delete-kept = Stopped “{ $name }”. Its conversation is not where flof deletes from and is kept.
stop-delete-failed = Stopped “{ $name }”. Its conversation could not be moved to the trash: { $detail }
# The worktrees of a project nobody works in, folded into one line (D391).
worktrees-idle = { $count ->
    [one] { $count } worktree
   *[other] { $count } worktrees
}
worktrees-idle-about = Nobody works in { $names }.
worktrees-idle-about-more = Nobody works in { $names } and { $more ->
    [one] one more
   *[other] { $more } more
}.
# What the host said of them (D351, D352), after the sentence above.
worktrees-idle-merged = { $count ->
    [one] One of them is merged.
   *[other] { $count } of them are merged.
}
worktrees-idle-old = { $count ->
    [one] One of them is old enough to clean up.
   *[other] { $count } of them are old enough to clean up.
}
look-picker-title = Icon of { $project }
look-picker-search = Search icons
look-picker-about = Pick a colour, then an icon — or a website for its favicon, or an image by its address. A project without one shows a folder in a colour of its own.
look-picker-favicon = Website favicon
look-picker-favicon-placeholder = goloveai.com
look-picker-favicon-bad = That is not a website’s domain, such as goloveai.com.
look-picker-url = Image URL
look-picker-url-placeholder = https://example.com/logo.png
look-picker-url-bad = An image’s address starts with https://.
look-picker-done = Done
project-pick-placeholder = Which project?
project-pick-none = There is no project yet.
project-pick-detail-on = { $path } on { $host }
add-project-title = New project on { $host }
add-folder-title = Another folder of { $project }
add-project-folder = Folder
add-project-folder-placeholder = ~/src/app
add-project-folder-about = A folder on that host. Every session working inside it is listed under the project.
add-folder-folder-about = A folder beside the project, such as one of its git worktrees. Ending it in * takes every folder whose path starts with the rest.
add-project-name = Name
add-project-name-placeholder = The folder’s name
add-project-add = Add
add-project-not-absolute = The folder starts with / or ~.
add-project-known = That folder is already the project { $name }.

## Worktrees made and removed by the host (D315, D317)

worktree-sheet-title = New worktree
worktree-sheet-project = Project
worktree-sheet-project-on = { $project } on { $host }
worktree-sheet-no-project = There is no project to make a worktree of. Add one with “Add project…” first.
worktree-sheet-name = Task
worktree-sheet-name-placeholder = What it is for: the branch and the folder are named after it
worktree-sheet-name-empty = The name needs a letter or a digit.
# The branch and the folder are the host's names, shown as they are.
worktree-sheet-preview = Branch { $branch } in { $folder }
worktree-sheet-asking = Asking { $host } about the repository…
worktree-sheet-base = Start from
worktree-sheet-copy-env = Copy .env files
# A list of file names, as the host has them.
worktree-sheet-copy-env-files = From the main checkout: { $files }
worktree-sheet-copy-env-none = The main checkout has none.
worktree-sheet-setup = Run setup
worktree-sheet-setup-from = What { $file } says, before the agent starts.
worktree-sheet-agent = Start agent
worktree-sheet-agent-command = Runs { $command }.
worktree-sheet-agent-none = agent.command is empty in the settings: a plain terminal opens.
worktree-sheet-prompt-placeholder = First prompt, sent once the agent is ready (optional)
worktree-sheet-creating = Making { $folder } on { $host }…
worktree-sheet-create = Create
worktree-not-a-repository = { $path } is not in a git repository.
worktree-exists = { $path } already exists.
worktree-bad-branch = “{ $branch }” is not a name git takes for a branch.
worktree-main = That is the repository’s main checkout, which is not removed.
worktree-dirty = { $count ->
    [one] The worktree has a change that is not committed.
   *[other] The worktree has { $count } changes that are not committed.
}
# What git said, in its own words.
worktree-git = git: { $said }
worktree-remove-menu = Remove worktree…
worktree-remove-title = Remove worktree
worktree-remove-main = This is the main checkout: it is not removed.
worktree-remove-clean = Nothing uncommitted.
worktree-remove-changes = { $count ->
    [one] One uncommitted change, lost with it.
   *[other] { $count } uncommitted changes, lost with it.
}
worktree-remove-no-remote = The repository has no remote to push to.
worktree-remove-pushed = Every commit is on a remote.
worktree-remove-unpushed = { $count ->
    [one] One commit is on no remote.
   *[other] { $count } commits are on no remote.
}
worktree-remove-sessions = { $count ->
    [one] The session working here stops.
   *[other] The { $count } sessions working here stop.
}
worktree-remove-branch-merged = Branch { $branch } is merged and is deleted with it.
worktree-remove-branch-kept = Branch { $branch } is not merged and is kept.
worktree-remove-detached = It is on no branch.
worktree-remove-discard = Discard the uncommitted changes
worktree-remove-confirm = Remove
worktree-removed = Removed { $name }.
worktree-removed-branch-deleted = Removed { $name } and its merged branch { $branch }.
worktree-removed-branch-kept = Removed { $name }. Branch { $branch } is kept: it is not merged.
worktree-undo = Undo

## A worktree's card under the pointer (D353, D427)

worktree-card-asking = Asking { $host }…
# How long ago a worktree's last commit was, before its subject.
worktree-ago-now = just now
worktree-ago-minutes = { $count ->
    [one] a minute ago
   *[other] { $count } minutes ago
}
worktree-ago-hours = { $count ->
    [one] an hour ago
   *[other] { $count } hours ago
}
worktree-ago-days = { $count ->
    [one] a day ago
   *[other] { $count } days ago
}
worktree-card-used-now = Used just now
worktree-card-used-minutes = { $count ->
    [one] Last used a minute ago
   *[other] Last used { $count } minutes ago
}
worktree-card-used-hours = { $count ->
    [one] Last used an hour ago
   *[other] Last used { $count } hours ago
}
worktree-card-used-days = { $count ->
    [one] Last used a day ago
   *[other] Last used { $count } days ago
}
# The chips of a worktree's card: a few words each.
worktree-chip-main = Main checkout
worktree-chip-detached = No branch
worktree-chip-merged = Merged
worktree-chip-not-merged = Not merged
worktree-chip-gone = Upstream gone
worktree-chip-no-remote = No remote
worktree-chip-pushed = Pushed
worktree-chip-unpushed = { $count ->
    [one] 1 unpushed
   *[other] { $count } unpushed
}
worktree-chip-clean = No changes
worktree-chip-changed = { $count ->
    [one] 1 changed
   *[other] { $count } changed
}
worktree-chip-sessions = { $count ->
    [one] 1 session
   *[other] { $count } sessions
}
worktree-card-stale-merged = Can be cleaned up: merged
worktree-card-stale-idle = { $count ->
    [one] Can be cleaned up: idle for a day
   *[other] Can be cleaned up: idle for { $count } days
}
worktree-card-head-none = No worktrees besides the main checkout
worktree-card-head-worktrees = { $count ->
    [one] One worktree
   *[other] { $count } worktrees
}
# Chips on a project's card: how many of its worktrees are so.
worktree-card-head-working = { $count ->
    [one] 1 in use
   *[other] { $count } in use
}
worktree-card-head-dirty = { $count ->
    [one] 1 with changes
   *[other] { $count } with changes
}
worktree-card-head-unpushed = { $count ->
    [one] 1 with unpushed commits
   *[other] { $count } with unpushed commits
}
worktree-card-head-gone = { $count ->
    [one] 1 upstream gone
   *[other] { $count } upstreams gone
}
worktree-card-head-stale = { $count ->
    [one] One can be cleaned up
   *[other] { $count } can be cleaned up
}

## Cleaning up old worktrees (D354, D427)

project-clean-up = Clean up worktrees…
# The broom and number on a project's head, spoken: it has no tooltip of
# its own, the head's card says it.
project-stale = { $count ->
    [one] One old worktree
   *[other] { $count } old worktrees
}
worktree-cleanup-title = Clean up worktrees
worktree-cleanup-asking = Asking { $host } about the worktrees…
worktree-cleanup-none = Nothing to clean up: every worktree was used lately or is the main checkout.
worktree-cleanup-about = Ticked worktrees are removed. A merged branch goes with its worktree; any other branch is kept, so no commit is lost.
# Why a worktree is offered or not: a chip beside its name.
worktree-cleanup-merged = Merged into { $base }
worktree-cleanup-idle = { $count ->
    [one] Idle for a day, all pushed
   *[other] Idle for { $count } days, all pushed
}
worktree-cleanup-dirty = { $count ->
    [one] 1 uncommitted change — remove it by itself
   *[other] { $count } uncommitted changes — remove it by itself
}
worktree-cleanup-sessions = Session running — stop it first
worktree-cleanup-unpushed = { $count ->
    [one] 1 unpushed commit — branch kept
   *[other] { $count } unpushed commits — branch kept
}
worktree-cleanup-gone = Upstream gone — branch kept
worktree-cleanup-no-remote = No remote — branch kept
# Git did not say everything in time; the branch is deleted only if it
# turns out merged, as the line above the rows says.
worktree-cleanup-unknown = { $host } didn’t answer in time
worktree-cleanup-remove = { $count ->
    [0] Remove
    [one] Remove one worktree
   *[other] Remove { $count } worktrees
}
worktree-cleanup-removing = Removing { $done } of { $count }…
worktree-cleanup-started = A session started in it meanwhile.
# { $name } is a worktree's folder; { $said } why it stayed.
worktree-cleanup-refused = { $name }: { $said }
worktree-cleanup-done = { $count ->
    [0] No worktree was removed.
    [one] Removed one worktree.
   *[other] Removed { $count } worktrees.
}
worktree-cleanup-close = Close

## Claude Code accounts at the foot of the list (D295)

accounts-button = Claude Code account: { $account }
accounts-title = Claude Code on { $host }
accounts-active = In use
accounts-five-hour = 5 hours
accounts-week = Week
# A model's own weekly limit; the model's name is the service's.
accounts-scoped-week = { $model } week
accounts-five-hour-short = 5h { $percent }%
accounts-week-short = Week { $percent }%
accounts-used = { $percent }% used
accounts-resets-minutes = resets in { $minutes } min
accounts-resets-hours = resets in { $hours } h { $minutes } min
accounts-resets-days = resets in { $days } d { $hours } h
accounts-checking = Asking for the usage…
accounts-stale = As of { $minutes } min ago
accounts-no-credentials = Usage unknown: no login token on this host
accounts-expired = Usage unknown until Claude Code runs on this account again
accounts-refused = The usage service said no ({ $status })
accounts-unreachable = The usage service did not answer
# Offered when the account in use is all but used up; never done alone.
# The whole sentence, for a screen reader: the button shows the short one
# and the percentage beside it.
accounts-switch-to = Switch to { $account } ({ $percent }% used)
# The account's address up to its @, or its folder.
accounts-switch-short = Switch to { $account }
accounts-percent = { $percent }%
# Said for a moment once the host has taken the choice (D376).
accounts-switched = The default Claude Code account on { $host } is now { $account }.
accounts-switch-hint = Choosing an account moves Claude Code sessions without a project account: idle ones at once, busy ones when their turn ends.
project-claude-account = Claude account
project-codex-account = Codex account
project-account-inherit = Same as the others
project-account-used = { $account } — { $percent }% used
project-claude-account-about = Claude: { $account }
project-codex-account-about = Codex: { $account }
accounts-project-override = { $project } uses { $account }
project-account-limit = { $project } on { $host }: { $account }'s account is at { $percent }% — switch it?
accounts-moves-after-turn = { $count ->
    [one] One session moves when its turn ends
   *[other] { $count } sessions move when their turn ends
}
accounts-moves-moving = { $count ->
    [one] Moving one session…
   *[other] Moving { $count } sessions…
}
accounts-failed-no-shell = { $session } stays: Claude Code was not started from a shell
accounts-failed-print = { $session } stays: it runs with -p
accounts-failed-no-transcript = { $session } stays: its conversation file is missing
accounts-failed-did-not-stop = { $session } stays: Claude Code did not stop
accounts-failed-copy = { $session } stays: its conversation could not be copied
accounts-api-key = Signed in with an API key: no plan limits to show

## Codex accounts beside Claude Code's: a page each (D370, D371, D373)

# The names of the two pages; the one shown is a click or a swipe away.
accounts-page-claude = Claude Code
accounts-page-codex = Codex
codex-accounts-button = Codex account: { $account }
codex-accounts-title = Codex on { $host }
codex-accounts-switch-hint = Choosing an account applies to new Codex runs without a project account. Running Codex sessions keep their account until they are started again.
codex-accounts-expired = Usage unknown until Codex runs on this account again
codex-accounts-refused-login = The usage service no longer takes this login: sign in again
codex-accounts-switched = The default Codex account on { $host } is now { $account }.
# The plans Codex's login names (chatgpt_plan_type); another one is shown
# as the service writes it.
accounts-plan-free = Free
accounts-plan-go = Go
accounts-plan-plus = Plus
accounts-plan-pro = Pro
accounts-plan-team = Team
accounts-plan-business = Business
accounts-plan-enterprise = Enterprise
accounts-plan-edu = Edu

## A new account, logged in from a terminal (D372, D375)

accounts-add = Add account…
accounts-add-claude-title = Add a Claude Code account
accounts-add-codex-title = Add a Codex account
accounts-add-name = Name
# Examples for the name field: the first that is not an account already.
accounts-add-placeholder = work
accounts-add-placeholder-second = personal
accounts-add-placeholder-third = team
accounts-add-confirm = Open login
accounts-add-invalid = Letters, digits, dashes and underscores only, at most { $max }, and not a backup's name
accounts-add-taken = { $folder } is already an account here
# Followed by the command line the terminal runs, once a name is typed.
accounts-add-opens = A terminal opens on { $host } and runs:
# Before a name is typed: no folder to name yet.
accounts-add-opens-unnamed = A terminal opens on { $host } with the login, in a folder of this name.
accounts-add-claude-after = Type /login there. The account appears here once it is signed in.
accounts-add-codex-after = The account appears here once it is signed in.
# Codex's browser sign-in returns to localhost:1455 of the computer the
# browser is on; the host is another one.
accounts-add-codex-after-remote = The browser's sign-in comes back to port 1455 of this computer: forward port 1455 from the terminal's row once it shows there, or run codex login --device-auth in that terminal instead. The account appears here once it is signed in.
accounts-add-offline = Not connected to { $host } right now.
# The terminal a login runs in, in the list.
accounts-login-claude = Claude Code login: { $name }
accounts-login-codex = Codex login: { $name }

## Other hosts in the list (spec/remote.md RM11)

host-line = { $host }: { $state }
host-connecting-to = Connecting to { $host }…
host-cant-reach-title = flof can't reach { $host }
host-settings = Settings…
host-stopped-title = flof was stopped on { $host }
host-start = Start
host-needs-molf-title = { $host } needs flof for { $os }
host-needs-molf-body = flof can't install itself there. Put molf-server for { $os } of this version at this path by hand, then try again.
host-copy = Copy
host-retry = Try again
# Why a host could not be reached, in flof's own words; what ssh
# itself said is shown as it came, never through these.
link-failed-no-ssh = ssh could not be run: { $detail }
link-failed-no-answer = The host did not answer within a minute.
link-failed-closed = The connection closed before flof there answered.
link-failed-server = flof is there but could not start.
link-failed-server-log = flof is there but could not start. Its log there: { $log }
link-failed-unexpected = flof there answered in a way this version does not understand.
link-failed-old-stayed = The other build of flof did not stop: { $detail }
link-failed-daemon = flof there did not answer as expected: { $detail }
link-failed-here = flof on this host did not answer as expected: { $detail }
link-failed-here-not-started = flof on this host could not start ({ $detail }). Its log: { $log }
link-failed-here-left = flof on this host started and stopped before it answered. Its log: { $log }
link-failed-copy = flof could not be copied there: { $detail }
runs-on = Runs on
runs-on-elsewhere = Which host recognises this app's dictation is chosen in Microphone.
runs-on-automatic-choice = Automatic
runs-on-choice-away = { $host } (cannot hear now)
runs-on-automatic = The host of the session you dictate into, or the first one that can hear.
runs-on-there = Speech is recognised on { $host }.
runs-on-away = Dictation runs on { $host }, and flof can't reach it now.
runs-on-off = Dictation runs on { $host }, and it is off there.
host-installing-title = Installing flof on { $host }
host-install-failed-title = flof could not be put on { $host }
host-sign-in-title = { $host } did not let flof in
host-restart-title = Restart flof on { $host }?
host-restart-body = { $count ->
    [0] It runs another build, with no session in it.
    [one] It runs another build. Its one session will close.
   *[other] It runs another build. Its { $count } sessions will close.
}
host-restart-body-unknown = It runs another build. Its sessions will close.
host-restart = Restart
host-not-now = Not now
session-offline = offline
host-pick-placeholder = Which host?
host-pick-none = No host is connected.
host-this-machine = this host
host-disconnect-placeholder = Which host to disconnect?
host-disconnect-none = No other host is in this window.
host-sessions-count = { $count ->
    [one] { $count } session
   *[other] { $count } sessions
}
new-terminal-on = New terminal on
new-terminal-choose = Choose a host
ask-passphrase = Passphrase for { $key }
ask-password = Password for { $account }
ask-new-host = First time connecting to { $host }
ask-other = ssh asks
ask-not-kept = Asked by ssh. flof does not keep it.
ask-connect = Connect
ask-trust = Trust
close-confirm-title = Close “{ $name }”?
close-confirm-body = “{ $program }” is running in this session. Closing the tab ends it.
close-confirm-stop = Stop
stop-confirm-title = Stop the session?
stop-confirm-body = An agent is running in “{ $name }”. Stopping the session ends it too.
stop-confirm-ok = Stop
# The second way out of the stop questions (D444): the session stops and
# Claude Code's conversation in it goes to the host's trash.
stop-confirm-delete = Stop and delete
# The box under a question that turns it off with the answer that goes
# ahead: the stop questions (D444), the paste of several lines (D450).
dialog-dont-ask = Don’t ask again
dialog-cancel = Cancel
paste-confirm-title = Paste several lines?
paste-confirm-body = { $lines ->
    [one] The text has { $lines } line; each line runs as a command.
   *[other] The text has { $lines } lines; each line runs as a command.
}
paste-confirm-ok = Paste
# A system notification's body, under the session's name.
notify-waiting = Waiting for you
notify-done = Finished its turn
# The click on a notification, where the desktop shows it as a button.
notify-show = Show
settings-not-saved-conflict = settings.json changed on disk at the same moment, so it was not changed. Try again.
settings-not-saved-broken = settings.json was not changed: it has an error of its own. Fix that first; it is listed under the problems.
settings-not-saved-not-an-object = settings.json was not changed: “{ $key }” holds something other than a section.
settings-not-saved-io = settings.json was not changed: { $detail }
voice-transcribing = Transcribing…
voice-stop = Stop recording and put the text into the terminal
voice-stop-here = Stop and paste here
voice-discard = Discard the recording
# How long the microphone has been open, as a clock: 0:07, 1:42.
voice-elapsed = { $minutes }:{ $seconds }
voice-no-api-key = Dictation needs an API key: set “voice.gemini.api_key” in daemon.json, or GEMINI_API_KEY in the daemon’s environment.
voice-no-api-key-on = Dictation needs an API key on { $host }: set “voice.gemini.api_key” in its daemon.json, or GEMINI_API_KEY in its daemon’s environment.
voice-no-microphone = There is no microphone to record from.
voice-microphone-failed = The microphone could not be opened: { $detail }
voice-microphone-lost = The microphone went away: { $detail }
voice-no-thread = The microphone could not be used: { $detail }
voice-open-broke = The microphone did not open: the window’s thread opening it stopped.
voice-stop-broke = The recording was lost: the window’s thread finishing it stopped.
voice-silence = The microphone gave only silence. It may be muted in the system’s sound settings.
voice-silence-macos = The microphone gave only silence. It may be muted, or flof may not be allowed to use it: System Settings → Privacy & Security → Microphone.
voice-disabled = Voice input is off: set “voice.enabled” in daemon.json.
voice-disabled-on = Voice input is off on { $host }: set “voice.enabled” in its daemon.json.
voice-too-long = The recording is too long to send. Seven minutes is the most.
voice-failed = The speech could not be sent for recognition: { $detail }
voice-refused = The speech service refused ({ $status }): { $detail }
voice-no-python = Dictation could not start Python ({ $command }): { $detail }. Install Python 3 with faster-whisper, or name its Python under Dictation in Settings.
voice-no-python-on = Dictation could not start Python on { $host } ({ $command }): { $detail }. Install Python 3 with faster-whisper there, or name its Python under Dictation in Settings.
voice-no-whisper = { $command } has no faster-whisper ({ $detail }). Install it with “{ $command } -m pip install faster-whisper”, or name another Python under Dictation in Settings.
voice-no-whisper-on = { $command } on { $host } has no faster-whisper ({ $detail }). Install it there with “{ $command } -m pip install faster-whisper”, or name another Python under Dictation in Settings.
voice-no-model = The speech model { $model } could not be loaded: { $detail }
voice-recogniser-failed = The whisper recogniser failed: { $detail }
voice-nothing-heard = Nothing was recognised.
voice-terminal-gone = The terminal the dictation was for is gone. The text is in the clipboard.
palette-placeholder = Type a command
palette-empty = No command matches.
palette-no-terminal = There is no terminal here.
palette-no-tab = There is no tab here.
palette-disconnected = The daemon is not connected.
palette-disconnected-on = The daemon on { $host } is not connected.
palette-unavailable = Not available from here.
palette-no-voice = Voice input is off: set “voice.enabled” in daemon.json.
palette-no-voice-anywhere = Voice input is off on every host: set “voice.enabled” in the daemon.json of one of them.
switcher-placeholder = Find a session by name, folder or title
switcher-empty = No session matches.
switcher-hidden = not open
switcher-help = Enter shows the session where it is; { $key } opens it in this window.
switcher-help-unbound = Enter shows the session where it is.
switcher-detail = { $folder } — { $title }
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
config-renamed = “{ $key }” is now called “{ $now }”: rename it in the file. Until then nothing reads it.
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
settings-sections = All settings
settings-group-app = This app
settings-group-hosts = Hosts
settings-add-host = Add a host…
settings-host-here-about = This host
settings-host-about = Another host, reached over SSH
# The three kinds a host is in, said beside it (D254, D260): whether
# to wait or to act. The reason is said where the person looks closer.
host-connected = Connected
host-not-connected = Not connected
host-action-needed = Action needed
host-not-connected-since = Not connected since { $time }
host-sessions = { $waiting ->
    [0] { $count ->
        [0] No sessions
        [one] One session
       *[other] { $count } sessions
    }
   *[other] { $count ->
        [one] One session
       *[other] { $count } sessions
    } · { $waiting } waiting for you
}
host-name = Name
host-name-about-here = What phones and other hosts call this one.
host-name-about = In the session list, on tabs and on your phone. The SSH destination stays { $destination }.
host-here-note = This is the host the app runs on: it cannot be removed. Its sessions, agents, dictation and devices are the pages under its name.
host-ssh = SSH
host-molf-there = flof there
host-same-build = Same build as this app · { $os }
host-ssh-note = Your own ssh does the connecting: ~/.ssh/config, keys, agent, ProxyJump. Over Tailscale too — it is just another address.
host-remove = Remove from this app
host-remove-about = Its sessions keep running on { $host }. Add it again and they are back.
host-remove-button = Remove…
host-remove-title = Remove { $host }?
host-remove-body = { $count ->
    [0] Nothing of it is left in this app. Add { $host } again to see its sessions.
    [one] Its session keeps running there; this app stops showing it. Add { $host } again and it is back.
   *[other] Its { $count } sessions keep running there; this app stops showing them. Add { $host } again and they are back.
}
host-remove-confirm = Remove
host-change = Change…
add-host-title = Add a host
add-host-change-title = Reach this host another way
add-host-destination = SSH destination
add-host-destination-about = A Host from ~/.ssh/config or user@address — what you would type after ssh.
add-host-destination-placeholder = user@address
add-host-from-config = From ~/.ssh/config
add-host-name = Name · optional
add-host-name-placeholder = Its own name, until you name it
add-host-about = flof signs in with your ssh. If flof is not there yet, it installs itself — nothing to do on the other side.
add-host-signing-in = Signing in to { $destination }…
add-host-installing = Installing flof there… { $percent } %
add-host-failed = flof could not reach “{ $destination }”.
add-host-nothing-added = Nothing was added. Correct the destination and try again.
add-host-known = “{ $destination }” is already in this app.
add-host-connect = Connect
add-host-change = Change
settings-open-file = Open { $file } in your editor
settings-daemon-away = The daemon is not connected; its settings show once it is.
settings-daemon-away-on = The daemon on { $host } is not connected; its settings show once it is.
settings-daemon-asking = Asking the daemon…
settings-daemon-asking-on = Asking the daemon on { $host }…
settings-not-saved = Not saved: { $reason }
settings-keymap-broken = keymap.json has an error of its own ({ $detail }). Fix that first.
settings-keymap-not-a-keymap = keymap.json is not in the shape flof reads, so it was not changed.
settings-remove = Remove
settings-more = More
settings-change = Change
settings-again = Again
settings-set-up = Set up
settings-new-sessions = new sessions
settings-lines = lines
settings-seconds = s

settings-appearance = Appearance
settings-appearance-about = Every window on this host, at once.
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
settings-font-about = Lilex comes with flof; a font that is not installed falls back to it.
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
settings-clipboard-write = Let programs copy to the clipboard
settings-clipboard-write-about = How opencode, tmux and Neovim copy. Reading the clipboard is never allowed.
settings-confirm-paste = Ask before pasting several lines
settings-confirm-paste-about = Where each line would run as a command. A shell at its prompt and Claude Code take a paste whole and are not asked about.
settings-confirm-close = Ask before closing a running terminal
settings-confirm-close-about = When a program still runs in it. Off: the tab closes and the program stops.
settings-confirm-stop = Ask before stopping an agent
settings-confirm-stop-about = Stop in the session list, when an agent runs in the session. Off: it stops at once.
settings-ports-auto = Forward other hosts’ ports
settings-ports-auto-about = A server a session on another host starts opens at localhost here at once, on its own port when that is free. Off: its port is forwarded at the first click in the session list.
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
settings-sound-done = When a session finishes
settings-sound-done-about = An agent finished its turn.
settings-sound-waiting = When a session needs you
settings-sound-waiting-about = A question or a permission prompt.
settings-sound-off-done = Not played: you are notified only when an agent waits.
settings-sound-off = Not played while notifications are off.
settings-sound-system = Notification default
settings-sound-none = No sound
settings-sound-choose = Choose file…
settings-sound-choose-message = Choose a sound for flof’s notifications.
settings-sound-clear = Back to the default sound
settings-sound-play = Play this sound
settings-sound-not-audio = { $file } is not a sound flof can play: choose an .aiff, .aif, .aifc, .caf, .wav, .mp3, .m4a, .flac, .ogg or .oga file.
settings-volume = Volume
settings-volume-about = Of the sounds above. The notification default plays as loud as the system says.
settings-volume-value = { $percent }%
settings-try-it = Try it
settings-send-test = Send test notification
settings-test-about = Shows one now, with the sound of a finished turn.
settings-test-sent = Sent. If nothing showed up, the desktop blocks flof’s notifications.
settings-notify-note = Only agents flof tracks can notify: see Daemon · Agents. A session you are looking at never notifies.
notify-test-title = flof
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
settings-keys-not-a-key = flof cannot bind that key.
settings-keys-taken = { $keys } already does “{ $owner }”. Saving moves it to “{ $command }” and leaves “{ $owner }” without it.
settings-keys-save-anyway = Save anyway
settings-keys-note = “In a terminal” works only while a terminal has the focus; there the key never reaches the program. Keys not listed here always go to the program.

settings-microphone = Microphone
settings-microphone-about = The microphone this app records from.
settings-microphone-about-device = The system default follows the desktop when it changes. Pick a device to keep flof on it.
settings-microphone-none-about = Nothing to record from.
settings-microphone-follow = System default
settings-microphone-default = System default · { $name }
settings-microphone-default-none = System default
settings-no-microphone = No microphone
settings-input-level = Input level
settings-input-level-about = Say something: the bar should reach the middle.
settings-check = Check
settings-check-about = Record five seconds and play them back. Nothing leaves this host.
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
settings-restart-on = Restart the daemon on { $host }
settings-restart-about = For when it misbehaves. Every session ends with it; windows and phones reconnect on their own.
settings-restart-button = Restart…
settings-restart-title = Restart the daemon?
settings-restart-title-on = Restart the daemon on { $host }?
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
settings-agents-about = The coding agents flof follows: their state and their names.
settings-every-agent = Every agent
settings-track = Track state
settings-track-about = flof starts each agent with its hooks for that run and learns working, waiting and done. No file of yours is changed. New sessions only.
settings-names-from-prompt = Name sessions from the first prompt
settings-names-from-prompt-about = A session you have not named takes the first thing you ask.
settings-found = Found on this host · { $count }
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
settings-agents-note = flof knows Claude Code and Codex. Any other agent runs as an ordinary program: no state, no names, no notifications. A name you gave by hand always wins.
settings-agent-about = Tracked by flof through its hooks.
settings-program = Program
settings-agent-command = Command
settings-agent-command-about = What runs when you type { $command } in a session. flof adds its hooks for that run and changes no file of yours.
settings-agent-not-on-path = Not on the daemon’s PATH
settings-agent-line = Starts with
settings-claude-line-about = What flof types into a new terminal to start it: Claude Code in the + menu, the new agent key, a new worktree, a conversation resumed. One line for every host, kept in settings.json. Empty: a plain terminal.
settings-codex-line-about = What flof types into a new terminal to start it: Codex in the + menu and its key. One line for every host, kept in settings.json. Empty: no Codex in the menu.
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
settings-model-whisper = Whisper · on the host
settings-model-whisper-about = Stays on the host: no key, nothing sent anywhere. large-v3 is the most accurate beyond English; turbo is faster.
settings-provider-whisper = Whisper on the host
settings-whisper-python = Python
settings-whisper-python-about = The Python that has faster-whisper, with arguments if it needs them. Empty: python3 on the host’s PATH.
settings-whisper-python-placeholder = python3
settings-whisper-language = Language
settings-whisper-language-about = The language you speak, as whisper names it: ru, en. Empty: found in each recording, less reliably. English words stay English.
settings-whisper-language-placeholder = Detect
settings-whisper-device = Computes on
settings-whisper-device-about = Auto is the NVIDIA GPU when the host has one, otherwise the processor.
settings-whisper-device-auto = Auto
settings-whisper-device-gpu = GPU
settings-whisper-device-cpu = Processor
settings-whisper-compute = Precision
settings-whisper-compute-about = Auto is float16 on the GPU and int8 on the processor. int8_float16 takes less GPU memory.
settings-whisper-compute-auto = Auto
settings-whisper-prompt = Prompt
settings-whisper-prompt-about = How words should be spelled, and the punctuation to copy. Whisper reads it before a recording, and its terms, split at the commas, all through it.
settings-vocabulary-whisper = Whisper gets your whole list as hints with every recording.
settings-whisper-check-title = Model on the host
settings-whisper-check-about = Loads the model and says where it runs. The first time, it is downloaded first: large-v3-turbo is 1.6 GB.
settings-whisper-check = Load now
settings-whisper-loading = Loading { $model }… The first time takes as long as the download.
settings-whisper-ready-gpu = { $model } is loaded on the GPU ({ $compute }).
settings-whisper-ready-cpu = { $model } is loaded on the processor ({ $compute }).
settings-whisper-ready = { $model } is loaded ({ $device }, { $compute }).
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
settings-try-microphone = Through this host’s microphone: { $microphone }.
settings-try-took = { $model } · { $seconds } s

settings-devices = Devices
settings-devices-about = Who reaches this host directly, without SSH.
settings-listen-bound = Listening
settings-listen-not-bound = Not listening
settings-listen-off = Off
settings-paired-devices = Paired devices
devices-let-in = Let paired devices in
devices-let-in-about = Phones you paired reach this host over the network. Only a paired device gets past the encrypted handshake. While on, flof keeps running with no window open.
devices-reachable-on = Reachable on
devices-reachable-note = Tick the networks a phone may come in by: Tailscale works from anywhere, the local network only at home.
devices-network-local = Local network
devices-network-docker = Docker bridge
devices-port = Port
settings-pair-phone = Pair a phone
settings-copy-fingerprint = Copy fingerprint
settings-revoke = Revoke…
settings-revoke-title = Revoke { $name }?
settings-revoke-body = It loses this host and its connection ends now. To come back it scans a new code.
settings-revoke-note = Revoke forgets the device and drops its connection; to come back it scans a new code.

settings-background = Background
settings-background-about = What the daemon does when no window is open.
settings-tray = Tray icon
settings-tray-about = Open a window, stop the daemon, see which agents wait. On Linux it needs a tray host: KDE, waybar, quickshell; GNOME with AppIndicator.
settings-tray-menu-bar = Menu bar icon
settings-tray-menu-bar-about = Which agents are working and which wait for you; a click opens one. “Hide from menu bar” in its menu turns this off. Notifications come either way.
settings-tray-counts = Counts beside the icon
settings-tray-counts-about = How many agents are working, waiting for you, and finished while you were away. Off: the icon alone, with a dot while one needs you.
settings-idle = Stop when idle
settings-idle-about = Seconds after the last window closes with no terminal left.
settings-idle-net = Not used while devices are let in: the daemon stays up for them.

## The Changes panel (D300): the repository of the session in front

changes-title = Changes
changes-close = Close changes
changes-no-session = Bring a terminal to the front to see the changes in its folder.
changes-not-connected = Not connected to { $host }.
changes-looking = Looking at the repository…
changes-not-a-repository = { $folder } is not in a git repository.
changes-detached = Detached HEAD
changes-ahead = { $count } to push
changes-behind = { $count } to pull
changes-clean = No changes
changes-files = { $count ->
    [one] { $count } file
   *[other] { $count } files
}
changes-truncated = Only the first { $count } files are listed.
changes-lines-added = +{ $count }
changes-lines-removed = −{ $count }
# The same on a tab or a row, where the room is the name's: thousands and
# millions of lines, rounded down.
changes-lines-added-thousands = +{ $count }k
changes-lines-removed-thousands = −{ $count }k
changes-lines-added-millions = +{ $count }M
changes-lines-removed-millions = −{ $count }M
changes-binary = binary
# A changed file's kind: the letter git shows in a list, and what it means
# when the pointer rests on it.
changes-letter-added = A
changes-letter-untracked = U
changes-letter-deleted = D
changes-letter-modified = M
changes-letter-renamed = R
changes-letter-copied = C
changes-letter-type-changed = T
changes-letter-conflicted = !
changes-added = Added
changes-untracked = New, not tracked yet
changes-deleted = Deleted
changes-modified = Modified
changes-renamed = Renamed
changes-copied = Copied
changes-type-changed = Type changed
changes-conflicted = Conflict to resolve
changes-renamed-from = Renamed from { $path }
changes-copied-from = Copied from { $path }
changes-diff-moved = { $from } → { $path }
changes-diff-close = Back to the files
changes-diff-loading = Loading the diff…
changes-diff-binary = A binary file: no lines to show.
changes-diff-empty = This file no longer differs.
changes-diff-truncated = The diff is cut here: the rest is too large to show.
changes-message-placeholder = Commit message
changes-suggest = Suggest
changes-suggest-about = Asks claude -p on { $host } to draft a message from the change. It uses your Claude plan.
changes-suggesting = Asking claude -p on { $host }…
changes-staged-only = Only what is staged
changes-commit = Commit
changes-commit-push = Commit & push
changes-commit-push-key = Commit, then push. Cmd+Enter in the message does the same.
changes-commit-push-key-other = Commit, then push. Ctrl+Enter in the message does the same.
changes-push = Push
changes-committing = Committing…
changes-pushing = Pushing…
changes-committed = Committed { $commit }.
changes-pushed = Pushed to { $upstream }.
changes-open-pr = Open pull request
changes-pr-title-placeholder = Title
changes-pr-body-placeholder = What it changes and why
changes-pr-draft = Draft
changes-pr-cancel = Cancel
changes-pr-create = Create pull request
changes-drafting = Writing a title from the commits…
changes-pr-creating = Opening the pull request…
changes-pr-opened = Pull request opened.
changes-pr-existed = This branch already has an open pull request.
changes-pr-view = View
changes-error-no-git = git is not installed on { $host }.
changes-error-not-a-repository = This folder is not in a git repository.
changes-error-nothing-to-commit = Nothing to commit.
changes-error-empty-message = Write a message first.
changes-error-detached = HEAD is not on a branch: check one out to push or to open a pull request.
changes-error-no-remote = This repository has no remote to push to.
changes-error-not-pushed = Push the branch before opening a pull request.
changes-error-rejected = The remote refused the push: { $detail }
changes-error-no-gh = The GitHub CLI (gh) is not installed on { $host }. Install it there and run gh auth login.
changes-error-gh-auth = The GitHub CLI on { $host } is not logged in. Run gh auth login there.
changes-error-no-claude = Claude Code (claude) is not installed on { $host }.
changes-error-bad-path = That file is outside the repository.
changes-error-timed-out = { $seconds ->
    [one] It took longer than a second and was stopped.
   *[other] It took longer than { $seconds } seconds and was stopped.
}
changes-error-command-silent = { $program } failed and said nothing.
changes-error-command = { $program } failed: { $detail }

## The Markdown preview (D449): a file a terminal names, beside it

preview-reload = Reload
preview-close = Close preview
preview-not-found = No file at { $path }.
preview-not-a-file = { $path } is not a file.
preview-too-large = { $path } is too large to show here.
preview-not-text = { $path } is not text.
preview-unreadable = { $path } could not be read: { $detail }

## Writing to an agent outside its terminal (D291)

compose-placeholder = Write a message…
compose-send = Send
compose-hint = Enter sends · Shift+Enter starts a new line · Esc in an empty field stops the agent
compose-close = Close the message field

## The agent as a chat (D292, D293)

chat-switch-terminal = Terminal
chat-switch-chat = Chat
chat-placeholder = Message Claude…
chat-loading = Loading the conversation…
chat-empty = Nothing here yet. Write below to start.
chat-thinking = Thinking
chat-tool-failed = failed
chat-interrupted = Interrupted
chat-compacted = The conversation was compacted
chat-sending = Sending…
chat-delivered = Waiting for Claude to take it
# Under a message the agent, idle at its prompt, never took in (D448).
chat-not-taken = Claude didn't take this message.
chat-not-sent = Not sent.
chat-retry = Send again
chat-dismiss = Dismiss
chat-ask-title = Allow?
chat-allow = Allow
chat-deny = Deny
chat-ask-in-terminal = This question is answered in the terminal.
chat-open-terminal = Open the terminal
chat-working = Claude is working…
chat-waiting = Claude is waiting for your answer
chat-stop = Stop
chat-jump-to-latest = Jump to latest

## What Claude Code says in the person's name, as notices (D360)

chat-task-done = Background task finished
chat-task-failed = Background task failed
chat-task-stopped = Background task stopped
chat-task = Background task

## The chat's composer: model, effort, commands (D362, D363)

# The model pill when no answer has named a model yet.
chat-model = Model
chat-model-title = Model
chat-model-default = Default
# Claude's model families, as `/model` takes them: product names.
chat-model-opus = Opus
chat-model-sonnet = Sonnet
chat-model-haiku = Haiku
chat-model-fable = Fable
# The effort pill before a turn has said the effort.
chat-effort = Effort
chat-effort-title = Effort
chat-effort-auto = Auto
chat-effort-low = Low
chat-effort-medium = Medium
chat-effort-high = High
chat-effort-xhigh = Extra high
chat-effort-max = Max
chat-more = More
chat-compact = Compact the conversation
chat-clear = Clear the conversation
chat-interrupt = Stop the turn
chat-copy-path = Copy the conversation's path

## Pictures sent with a message (D361)

# The paperclip's tooltip, and the file panel's button.
chat-attach = Attach pictures
# A picture's tile above the text, and its token in the text.
chat-picture = Image #{ $number }
chat-picture-remove = Remove the picture
chat-picture-unreadable = That is not a picture the window can read.
chat-picture-too-large = A picture can be at most { $megabytes } MB.
chat-picture-too-many = { $most ->
    [one] One picture goes with a message.
   *[other] At most { $most } pictures go with one message.
}

## Files dropped on or pasted into a terminal of another host, sent there first (D451)

# Over the terminal while they are on their way.
terminal-upload-progress = Sending to { $host }: { $percent }%
# Why nothing was pasted. $reason is a whole sentence about the failure.
terminal-upload-failed = { $name } could not be sent to { $host }: { $reason } Nothing was pasted.
terminal-upload-picture-unreadable = The clipboard picture could not be read. Nothing was pasted.
terminal-upload-picture-save-failed = The clipboard picture could not be saved temporarily. Nothing was pasted.
terminal-upload-too-large = { $name } is larger than { $megabytes } MB. Nothing was pasted.
terminal-upload-folder = { $name } is a folder, and only files can be sent to { $host }. Nothing was pasted.
terminal-upload-not-file = { $name } is not a regular file. Nothing was pasted.
terminal-upload-empty = { $name } is empty. Nothing was pasted.
terminal-upload-unreadable = { $name } could not be read. Nothing was pasted.
terminal-upload-too-many = { $most ->
    [one] One file can be sent at a time. Nothing was pasted.
   *[other] At most { $most } files can be sent at once. Nothing was pasted.
}

## Integrations: Settings → Integrations, and publishing (D400, D405)

settings-integrations = Integrations
settings-integrations-about = Services this host is connected to, for you and for the agents in its terminals.
settings-integrations-services = Services
settings-integration-pastedev-about = Publish text, diffs and agent answers as a page with a link.
settings-integration-connect = Connect
settings-integration-disconnect = Disconnect
settings-integration-connected = Connected
settings-integration-connected-as = Connected as { $account }
settings-integration-connected-unverified = Connected; the service could not confirm the token yet
settings-integration-not-connected = Not connected
settings-integrations-agents = Give agents these services
settings-integrations-agents-about = Claude Code and Codex started on { $host } get a tool for paste.dev.su while it is connected, and ask you before they use it. Your own MCP servers stay as they are. New agent runs only.
settings-integrations-note = Tokens are kept by the daemon on { $host } and never come back to this window. Pages on paste.dev.su are public: publish nothing secret.
settings-integration-connect-title = Connect paste.dev.su on { $host }
settings-integration-token = Token
settings-integration-token-placeholder = pds_live_…
settings-integration-token-about = Make one on paste.dev.su under API keys. It is checked with the service and kept on { $host } only.
settings-integration-token-missing = Paste the token first.
settings-integration-base = Address
settings-integration-base-about = Where the service is: empty is paste.dev.su. Change it only for a server of your own.
settings-integration-checking = Checking the token with paste.dev.su…
settings-integration-disconnect-title = Disconnect paste.dev.su on { $host }?
settings-integration-disconnect-body = Its token is forgotten on { $host }. Pages already published stay where they are, and agents lose the tool from their next start.
# OpenRouter (D459): its key starts Claude Code on other vendors' models from the + menu.
settings-integration-openrouter-about = Claude Code on DeepSeek and other models, from the + menu, on this host's key.
settings-integration-key = Key
settings-integration-key-missing = Paste the key first.
settings-integration-openrouter-connect-title = Connect OpenRouter on { $host }
settings-integration-openrouter-key-placeholder = sk-or-v1-…
settings-integration-openrouter-key-about = Make one on openrouter.ai under Keys. It is checked with OpenRouter and kept on { $host } only; Claude Code started there from the + menu gets it in its environment.
settings-integration-openrouter-base-about = Where OpenRouter is: empty is openrouter.ai/api. Change it only for a gateway of your own.
settings-integration-openrouter-checking = Checking the key with OpenRouter…
settings-integration-openrouter-disconnect-title = Disconnect OpenRouter on { $host }?
settings-integration-openrouter-disconnect-body = Its key is forgotten on { $host }. Sessions already running keep it until they end; DeepSeek leaves the + menu for that host.
settings-openrouter = DeepSeek on OpenRouter
settings-openrouter-models = Models
settings-openrouter-models-about = What DeepSeek in the + menu offers, as OpenRouter names them; each is every model Claude Code picks in the session it starts. ~ in front follows the vendor's latest.
settings-openrouter-model-add = Add a model id
settings-openrouter-model-wrong = “{ $model }” is not a model id: letters, digits and . _ : / ~ - only.
settings-openrouter-small = Small model
settings-openrouter-small-about = What Claude Code asks for its small, quick requests: titles, summaries.
settings-openrouter-deepseek-page = DeepSeek models on OpenRouter
settings-openrouter-models-page = All models
settings-openrouter-note = These are this window's, for every host: DeepSeek is in the + menu on a host whose OpenRouter key is connected.

terminal-menu-copy = Copy
terminal-menu-paste = Paste
terminal-menu-publish = Publish to paste.dev.su
chat-menu = More
chat-menu-copy = Copy
chat-menu-publish = Publish to paste.dev.su
chat-code-copy = Copy code
changes-share = Share diff
changes-share-file = This file
changes-share-all = All changes
palette-no-paste = paste.dev.su is not connected on this host.
publish-done = Published. The link is on the clipboard.
publish-open = Open
publish-clipboard-empty = The clipboard has no text to publish.

integration-unknown = This host does not know that integration: its daemon is of another build.
integration-not-connected = paste.dev.su is not connected here. Connect it in Settings, Integrations.
integration-not-connected-on = paste.dev.su is not connected on { $host }. Connect it in Settings, Integrations.
integration-bad-token = That is not a token: it is empty, or has spaces or line breaks in it.
integration-bad-base-url = The address must start with https:// — plain http:// only to the host itself.
integration-empty = There is nothing to publish.
integration-too-large = That is more than paste.dev.su takes: { $limit } bytes at most. Nothing was sent.
integration-unauthorized = paste.dev.su did not accept the token. Connect again with a new one.
integration-forbidden = paste.dev.su refused: the account is not approved yet, or the token may not publish.
integration-rate-limited = paste.dev.su says too many requests. Try again in a minute.
integration-refused = paste.dev.su refused ({ $status }): { $detail }
integration-refused-bare = paste.dev.su refused with status { $status }.
integration-unreachable = paste.dev.su could not be reached: { $detail }
integration-unreadable = The answer could not be read: { $detail }
integration-openrouter-not-connected = OpenRouter is not connected here. Connect its key in Settings, Integrations.
integration-openrouter-not-connected-on = OpenRouter is not connected on { $host }. Connect its key in Settings, Integrations.
integration-openrouter-unauthorized = OpenRouter did not accept the key. Connect again with a new one.
integration-openrouter-forbidden = OpenRouter refused the key: it may be disabled, or out of credit.
integration-openrouter-rate-limited = OpenRouter says too many requests. Try again in a minute.
integration-openrouter-refused = OpenRouter refused ({ $status }): { $detail }
integration-openrouter-refused-bare = OpenRouter refused with status { $status }.
integration-openrouter-unreachable = OpenRouter could not be reached: { $detail }

# Chat dictation and the daemon's pending turns.
chat-dictate = Dictate
chat-dictation-stop = Stop dictation and insert text
chat-dictation-off = Dictation is off on this host
voice-composer-gone = The composer is gone. The dictated text was copied to the clipboard.
chat-queue-send = Queue
chat-queued = Queued for the next turn
chat-queue-failed = Delivery stopped. Check the agent's input before removing and sending again.
chat-queued-attachment = Attachment
chat-dequeue = Remove queued message
accounts-auto-switched = Switched to { $new }: { $old } reached { $percent }%
accounts-auto-switched-on = Switched to { $new } on { $host }: { $old } reached { $percent }%
settings-accounts = Accounts
settings-accounts-about = Choose when this host switches accounts as usage reaches a limit.
settings-account-auto = Switch automatically
settings-account-auto-about = Switch when either usage window reaches the threshold.
settings-account-threshold = Usage threshold
settings-account-percent = %
settings-account-threshold-invalid = Enter a whole number from 50 to 100.

# Per-project workspaces (W13).
project-switch-placeholder = Which project?
project-switch-none = No matching projects
project-switch-open-here = { $host } · open here
project-switch-unsorted = Unsorted
project-fold = Fold or unfold project
project-needs-you = An agent here is waiting for you

accounts-failed-startup = { $session }: Claude Code needs attention after moving
accounts-moved-continued = { $project }: moved to { $account } and continued
accounts-moved-idle = { $project }: moved to { $account }
accounts-moved-continued-on = { $project } on { $host }: moved to { $account } and continued
accounts-moved-idle-on = { $project } on { $host }: moved to { $account }

# A turn interrupted by a daemon restart has resumed (D454).
session-restarted-continued = { $project }: restarted and continued
session-restarted-continued-on = { $project } on { $host }: restarted and continued

# D455: a ready prompt with shells still running.
agent-state-background =
    { $count ->
        [one] Done · { $count } background shell running
       *[other] Done · { $count } background shells running
    }
stop-confirm-background = Background shells will be stopped too.

# Compact tool activity (D456). Each count is a complete clause in a list.
chat-activity-commands = { $count ->
    [one] Ran { $count } command
   *[other] Ran { $count } commands
    }
chat-activity-reads = { $count ->
    [one] Read { $count } file
   *[other] Read { $count } files
    }
chat-activity-edits = { $count ->
    [one] Edited { $count } file
   *[other] Edited { $count } files
    }
chat-activity-searches = { $count ->
    [one] Made { $count } search
   *[other] Made { $count } searches
    }
chat-activity-agents = { $count ->
    [one] Called { $count } agent
   *[other] Called { $count } agents
    }
chat-activity-web = { $count ->
    [one] Made { $count } web request
   *[other] Made { $count } web requests
    }
chat-activity-tools = { $count ->
    [one] Used { $count } tool
   *[other] Used { $count } tools
    }
chat-activity-failed = { $count } failed
chat-activity-running = Running { $step }
chat-activity-reading = Reading { $step }
chat-activity-editing = Editing { $step }
chat-activity-searching = Searching { $step }
chat-activity-delegating = Delegating { $step }
chat-activity-browsing = Browsing { $step }
chat-activity-using = Using { $name }: { $step }
