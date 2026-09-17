# showcase — the English catalogue. Every other language falls back to this
# one, message by message. The comment above an argument gives its type: a
# number typed as a string stops selecting plural forms.

name = Showcase
panel-title = Showcase
cmd-head = Read HEAD
cmd-shell = Open scratch shell

# -- parts -------------------------------------------------------------------
p-tree = Work directory
p-latency = Echo round-trip
p-setup = Settings

t-workspace = Workspace
t-runs = Runs
t-output = Peer output
t-pipeline = Pipeline
t-latency = Latency
t-setup = Setup

# -- the tree ----------------------------------------------------------------
no-nodes = Nothing in the work directory yet
a-head = Read HEAD
a-shell = Open scratch shell
a-docs = Open the docs
a-rescan = Look again
a-show-token = Log the token
a-watch = Watch the project

# -- the table ---------------------------------------------------------------
c-what = What
c-outcome = Outcome
c-took = Took
c-at = When
f-outcome = Outcome
no-runs = Nothing has run yet

# Each outcome is a whole string. Building "not ok" out of "not" and "ok" is
# what makes a sentence untranslatable.
o-ok = Succeeded
o-failed = Failed
o-cancelled = Cancelled
o-timed-out = Timed out

# -- the chart ---------------------------------------------------------------
s-latency = Round-trip

# -- the log -----------------------------------------------------------------
# The label of the input field under the peer's output.
f-send = Send to the peer

# -- the form ----------------------------------------------------------------
f-name = Name
f-name-hint = Something not already in the tree
f-note = Note
f-token = API token
f-token-help = Stored in the daemon's secret store, never in settings or logs
f-limit = Lines of trace to keep
f-watch = Restart on file changes
f-shape = Chart shape
f-root = Project root
f-every = Ping interval
f-save = Save
f-cancel = Cancel
e-name-taken = That name is already in the tree

sh-line = Line
sh-area = Area
sh-bars = Bars

# -- the detail --------------------------------------------------------------
d-subtitle = Every archetype, every way of waiting, once each
d-head = HEAD
d-release = Latest release
d-probe = Probe status
d-asset = Downloaded asset
d-token = Token stored
d-root = Project of this window
d-none = Not yet
d-yes = Yes
d-no = No

# -- shell -------------------------------------------------------------------
# $count (Number) - how many things this plugin has launched
st-runs = { $count ->
    [one] { $count } run
   *[other] { $count } runs
}

n-downloading = Downloading the demo asset
# The button of a banner is an action record: it has a label, and the label has
# a key, like every other string a person reads.
a-cancel-download = Stop the download
# $count (Number) - input events the host dropped while we were frozen
n-dropped = { $count ->
    [one] { $count } press was dropped while this plugin was busy
   *[other] { $count } presses were dropped while this plugin was busy
}
# $count (Number) - how many calls the human interrupted
n-interrupted = { $count ->
    [one] { $count } call was interrupted
   *[other] { $count } calls were interrupted
}
