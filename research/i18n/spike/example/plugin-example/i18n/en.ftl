# The plugin author's catalogue. English is mandatory — it is what every other
# language falls back to, message by message.
#
# The comment above an argument is not decoration: the SDK reads it to decide
# the argument's type, and a number typed as a string stops selecting plural
# forms.

commit-empty = Write a commit message first

# $count (Number) - how many files are staged
staged-count = { $count ->
    [one] { $count } file staged
   *[other] { $count } files staged
}

# $branch (String) - the branch the worktree is on
on-branch = On branch { $branch }
