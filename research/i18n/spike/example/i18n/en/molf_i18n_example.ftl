# The English catalogue. It is the fallback and the source of truth: a key that
# is missing here fails the build, not the run.

## Window and tabs
tab-close = Close tab
tab-close-tooltip = Close this tab and end its process
pane-split-right = Split right

agent-running = Running
agent-exited = Exited with code { $code }

## Counting. Fluent selects the form; the code never assembles one.
tabs-open = { $count ->
    [one] { $count } tab open
   *[other] { $count } tabs open
}

plugin-not-responding = { $plugin } is not responding

## Labels the host owns
# Standard actions a plugin names by role instead of spelling out, the same way
# it names a tone instead of a colour. Translated once, by us, for everyone.
common-cancel = Cancel
common-retry = Retry

# $name (String) - what is about to be deleted
common-delete-item = Delete { $name }?
# $count (Number) - how many tabs will close
common-close-tabs = { $count ->
    [one] Close { $count } tab?
   *[other] Close { $count } tabs?
}
