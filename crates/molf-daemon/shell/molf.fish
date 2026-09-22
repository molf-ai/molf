# molf shell integration for fish — found through XDG_DATA_DIRS, which this
# file puts back first so that nothing started from the shell inherits it.
if set -q MOLF_ORIG_XDG_DATA_DIRS
    if test -n "$MOLF_ORIG_XDG_DATA_DIRS"
        set -gx XDG_DATA_DIRS $MOLF_ORIG_XDG_DATA_DIRS
    else
        set -e XDG_DATA_DIRS
    end
    set -e MOLF_ORIG_XDG_DATA_DIRS
end
set -e MOLF_SHELL_DIR

status is-interactive; or exit 0

function _molf_prompt --on-event fish_prompt
    printf '\e]7;file://%s%s\e\\' (hostname) (string escape --style=url -- $PWD)
    printf '\e]133;A\e\\'
end

function _molf_preexec --on-event fish_preexec
    printf '\e]133;C\e\\'
end

function _molf_postexec --on-event fish_postexec
    printf '\e]133;D;%s\e\\' $status
end
