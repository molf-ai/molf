# Every string a person reads in lsp-diag. English is the fallback and is
# complete by construction: a key that is missing here is a compile error at
# `m!` and an install-time refusal for the `%key%` entries of the manifest.

# -- manifest: shown by the host before the plugin has ever run ---------------
name = Rust diagnostics
panel-title = Diagnostics
cmd-restart = Restart language server
cmd-update = Update language server
set-server-path = Path to an existing language server. When set, nothing is downloaded.
set-min-severity = Lowest severity to show.
set-exclude = Folders the file watcher ignores, on top of the built-in defaults.
set-editor = Command sent to the active session. { "{" }line{ "}" } and { "{" }file{ "}" } are replaced.

# -- panel -------------------------------------------------------------------
no-diagnostics = No diagnostics
open-in-editor = Open in editor
restart = Restart server
update-server = Check for a newer server
cancel = Cancel
at-line = Line { $line }

# Two whole sentences rather than one with a substituted noun: only the count
# varies, and every grammatical form is written out.
d-count = { $count ->
    [one] { $count } problem
   *[other] { $count } problems
}
error-count = { $count ->
    [zero] No errors
    [one] { $count } error
   *[other] { $count } errors
}

# -- severity facet ----------------------------------------------------------
f-severity = Severity
sev-error = Error
sev-warning = Warning
sev-info = Information
sev-hint = Hint

# -- banners -----------------------------------------------------------------
downloading-server = Downloading rust-analyzer
download-failed = Could not install rust-analyzer
server-failed = The language server keeps stopping after { $tries } restarts
