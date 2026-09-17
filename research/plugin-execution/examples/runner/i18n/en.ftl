# runner — every string a person reads. English is the catalogue of record: a key
# that is missing here is a compile error at `m!`, and a key nothing displays is
# a failure of the catalogue gate.

# Manifest: shown by the host before the plugin is instantiated.
name = Runner
panel-title = Runner
cmd-cancel-all = Cancel every running task
cmd-slot-1 = Run favourite 1
cmd-slot-2 = Run favourite 2
cmd-slot-3 = Run favourite 3
cmd-slot-4 = Run favourite 4
cmd-slot-5 = Run favourite 5
cmd-slot-6 = Run favourite 6
cmd-slot-7 = Run favourite 7
cmd-slot-8 = Run favourite 8
cmd-slot-9 = Run favourite 9
set-shell = Shell that runs a recipe
set-env = Environment variables added to every run
set-watch = Globs watched per recipe in watch mode
set-log-mb = Size limit of one saved run log, in megabytes

# Recipes
no-recipes = Nothing to run here. Add a justfile, package.json, Makefile or Cargo.toml.
run = Run
run-in-terminal = Run in a terminal
favourite = Favourite
watch = Watch
retry-failed = Retry failed
cancel = Cancel
cancel-q = Stop this run?

# Dependency graph
plan-empty = Nothing is planned right now.

# History
no-history = No runs recorded yet.
c-name = Recipe
c-started = Started
c-took = Took
c-status = Status
st-queued = waiting for its turn
st-running = running
st-ok = ok
st-failed = failed
st-cancelled = cancelled
st-skipped = skipped

# Tabs
t-recipes = Recipes
t-plan = Graph
t-history = History
