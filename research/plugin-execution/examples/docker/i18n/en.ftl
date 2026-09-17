# docker — the English catalogue. Every other language falls back to this one,
# message by message. The comment above an argument gives its type: a number
# typed as a string stops selecting plural forms.

name = Docker
panel-title = Containers
cmd-compose-up = Compose up
cmd-compose-down = Compose down

s-host = DOCKER_HOST to talk to; empty uses the CLI default
s-context = Docker context to use; empty uses the current one

# -- container state ---------------------------------------------------------
# Each state is a whole string. Assembling "not running" from "not" and
# "running" is what makes a sentence impossible to translate.
state-created = Created
state-running = Running
state-paused = Paused
state-restarting = Restarting
state-exited = Exited
state-dead = Dead

# -- the table ---------------------------------------------------------------
col-name = Name
col-state = State
col-image = Image
col-status = Status
f-state = State
no-containers = No containers on this engine

a-start = Start
a-stop = Stop
a-restart = Restart
a-remove = Remove
a-shell = Open shell
a-logs = Show logs
q-stop = Stop this container?
q-remove = Remove this container? Its writable layer is lost.

# -- logs --------------------------------------------------------------------
no-logs = No log tabs open. Press "Show logs" on a container.
a-from-start = Read from the beginning
a-close-log = Close this tab

# -- metrics -----------------------------------------------------------------
chart-title = CPU and memory
# $name (String) - container name
s-cpu = CPU, { $name }
# $name (String) - container name
s-mem = Memory, { $name }

# -- compose -----------------------------------------------------------------
no-compose = No compose file in this project
a-up = Up
a-down = Down
a-compose-logs = Follow logs
q-down = Stop and remove everything this compose file defines?

# -- shell -------------------------------------------------------------------
t-boxes = Containers
t-logs = Logs
t-metrics = Metrics
t-compose = Compose

# $running (Number) - containers currently running
# $total (Number) - containers on the engine, running or not
status-count = { $running } of { $total } running

# -- the banner --------------------------------------------------------------
# The button of a banner is an action record: it has a label, and the label has
# a key, like every other string a person reads.
engine-down = Cannot reach the Docker engine
a-retry = Reconnect now
