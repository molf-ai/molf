# Every string a person reads in gh-prs. English is the fallback and is complete
# by construction: a key missing here is a compile error at `m!` and an
# install-time refusal for the `%key%` entries of the manifest.

# -- manifest: shown by the host before the plugin has ever run ---------------
name = GitHub pull requests
panel-title = Pull requests
cmd-refresh = Refresh pull requests
cmd-sign-in = Sign in to GitHub
set-interval = Seconds between background refreshes, while a panel is visible.
set-orgs = Only show pull requests from these organisations. Empty means all.
set-gh-host = GitHub host. Change this for GitHub Enterprise.

# -- tabs and rows -----------------------------------------------------------
t-review = Review requested
t-mine = Mine
t-all = All
no-prs = Nothing open here
sign-in-first = Sign in to see your pull requests
file-stat = +{ $added } −{ $removed }

# -- actions -----------------------------------------------------------------
approve = Approve
request-changes = Request changes
merge = Merge
merge-question = Merge this pull request?
checkout = Check out branch
open-web = Open on GitHub
refresh = Refresh
sign-in = Sign in

# -- review form -------------------------------------------------------------
review-body = What should change
review-body-required = GitHub needs a comment when you request changes

# -- pull request card -------------------------------------------------------
f-repo = Repository
f-branch = Branch
f-author = Author
f-checks = Checks

# Four whole strings rather than one with a substituted word: a sentence that
# gets its meaning from a slot cannot be translated.
ci-none = No checks
ci-pending = Checks running
ci-passing = Checks passed
ci-failing = Checks failed

# -- device flow -------------------------------------------------------------
device-flow-title = Finish signing in
f-code = Enter this code
f-url = At this address
f-expires = Expires in
open-browser = Open in browser

# -- banners and notifications -----------------------------------------------
# The moment is an argument, not a fragment pasted in by the plugin: the host
# turns it into «4 minutes ago» in the language of whoever is looking.
offline-since = Offline since { $since }. Showing what was here last.
rate-limited-until = GitHub rate limit reached. Trying again { $until }.
assigned-reviewer = You were asked to review { $pr }
ci-failed = Checks failed on { $pr }
