# swarm — every string a person reads. English is the catalogue of record: a key
# that is missing here is a compile error at `m!`, and a key nothing displays is
# a failure of the catalogue gate.

# Manifest: shown by the host before the plugin is instantiated.
name = Swarm
panel-title = Swarm
cmd-start = Start the queue
cmd-stop-all = Stop every task
cmd-report = Export queue report
set-max-parallel = How many agents may run at once
set-stuck-after = How long an agent may wait before it counts as stuck
set-base = Branch new work starts from and merges back into
set-worktrees = Folder that holds one worktree per task

# Queue
queue-empty = No tasks yet. Add one, or write tasks.yaml in the project root.
add-task = Add task
start-queue = Start
export-report = Export report
stop = Stop
stop-q = Stop this task?
stop-all = Stop all
stop-all-q = Stop every running task?
show-session = Show session
accept = Accept
accept-q = Merge this branch into the base branch?
reject = Reject
reject-q = Remove the worktree and drop this work?
delete = Delete
delete-q = Delete this task from the queue?
reply = Reply
edit = Edit

# Task states
st-queued = waiting for a slot
st-starting = preparing the worktree
st-running = working
st-waiting = waiting for an answer
st-stuck = stuck
st-stopping = stopping
st-done = finished
st-merged = merged
st-failed = failed
st-cancelled = cancelled

# Task card
p-worktree = Worktree
p-diff = Diff

# Forms
f-title = Title
f-prompt = Prompt
f-branch = Branch
f-agent = Agent
f-fresh = Run in a new worktree
f-reply = Answer for the agent
agent-claude = Claude Code
agent-codex = Codex
agent-aider = Aider
branch-taken = A branch with this name already exists

# Notifications
stuck = { $task } has been waiting for an answer
report-written = Report written to { $path }
