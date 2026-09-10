# Every string a person reads in the assembly spike. English is the fallback
# and is complete by construction: a key that is not here is a build error.

tab-untitled = Terminal
panel-projects = Projects
panel-git = Source Control
group-no-project = No project
projects-new-project = New project…
projects-new-terminal = New terminal
projects-rename = Rename project
projects-name-placeholder = Project name
projects-open-folder = Open folder
projects-close-all = Close all sessions
projects-remove = Remove project
project-missing = Folder not found
session-no-git = no git
session-in-window = window { $n }
session-rename = Rename
session-name-placeholder = Session name
session-close = Close session
session-not-open = not open
tab-close = Close tab
session-move-to-menu = Move to
session-move-to = Move to { $project }
session-move-to-new-project = Move to new project…
session-bring-here = Bring here
session-move-to-window = Move to window { $n }
session-open-in-window = Open in new window
session-elsewhere = { $project }
session-elsewhere-branch = { $project } · { $branch }
session-folder-branch = { $folder } · { $branch }
confirm-close-title = Close?
confirm-close-session = An agent is running in “{ $name }”. Close it anyway?
confirm-close-project = An agent is running in { $project }. Close all of its sessions?
confirm-remove-title = Remove?
confirm-remove-project = Remove { $project } from the list? Its sessions stay open.
new-project-title = New project
new-project-path = Path
new-project-browse = Browse…
new-project-create = Create
new-project-show = Show
new-project-cancel = Cancel
check-no-folder = No such folder
check-exists = Already a project: { $name }
check-inside = Inside project { $name }
check-git = Git repository · { $branch }
check-git-root = Git repository at { $root } · { $branch }
check-git-nobranch = Git repository
check-folder = Folder
picker-placeholder = Move to…
switcher-title = Find a session
switcher-placeholder = Session, project, branch, folder or title
switcher-empty = No session matches
switcher-open = open
switcher-bring = bring here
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
palette-unavailable = The command palette is not built yet
agent-present = agent: { $name }
agent-working = working
agent-waiting = waiting: { $what }
agent-done = turn finished
window-title = molf
window-title-numbered = molf — { $n }
new-terminal = New terminal
reattach = Put back into the window it came from
theme-menu = Theme
theme-mode-system = Follow the system
theme-mode-light = Light
theme-mode-dark = Dark

lab-draft = Commit message
lab-queue-full = The panel queue is full. Try again.
lab-git = Git · plugin
lab-runbook = Runbook · plugin
lab-scope = Window { $window } · View { $view } · Context { $epoch } · Runtime { $generation }
lab-crash = Crash plugin
lab-reload = Reload plugin
lab-stopped = Plugin stopped after a trap. Reload to continue.
