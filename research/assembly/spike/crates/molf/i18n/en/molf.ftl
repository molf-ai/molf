# Every string a person reads in the assembly spike. English is the fallback
# and is complete by construction: a key that is not here is a build error.

tab-untitled = Terminal
panel-projects = Projects
panel-git = Source Control
projects-pinned = Pinned
projects-transient = This session
projects-none = Open a terminal and its folder appears here
projects-pin = Pin project
projects-unpin = Unpin project
session-no-git = no git
session-in-window = window { $n }
status-summary = { $projects ->
    [one] { $projects } project
   *[other] { $projects } projects
} · { $sessions ->
    [one] { $sessions } session
   *[other] { $sessions } sessions
}
status-problems = { $count ->
    [one] { $count } problem in settings or keymap
   *[other] { $count } problems in settings or keymap
}
status-windows = { $count ->
    [one] { $count } window
   *[other] { $count } windows
}
git-none = Not a git repository
git-staged = Staged · { $count }
git-changes = Changes · { $count }
git-clean = Nothing to commit
git-loading = Reading status…
git-stage = Stage
git-unstage = Unstage
git-commit = Commit
git-message = Commit message
palette-unavailable = The command palette is not built yet
agent-present = agent: { $name }
agent-working = working
agent-waiting = waiting: { $what }
agent-done = turn finished
window-title = molf
new-terminal = New terminal
reattach = Put back into the window it came from
theme-menu = Theme
theme-mode-system = Follow the system
theme-mode-light = Light
theme-mode-dark = Dark
