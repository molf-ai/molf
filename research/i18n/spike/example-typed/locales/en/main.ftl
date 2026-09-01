# The English catalogue: the source of truth, and the one that must be complete.

## Window and tabs
tab-close = Close tab
tab-close-tooltip = Close this tab and end its process
pane-split-right = Split right

## Status
agent-waiting = Waiting for input
agent-running = Running
# $code (Number) - the exit status the process returned
agent-exited = Exited with code { $code }

# $count (Number) - how many tabs are open
tabs-open = { $count ->
    [one] { $count } tab open
   *[other] { $count } tabs open
}

## Errors a person reads
# $plugin (String) - id of the plugin that went quiet
plugin-not-responding = { $plugin } is not responding
