# molf shell integration for zsh: the working directory (OSC 7) and the
# boundaries of prompt, input and output (OSC 133 A/B/C/D). The prompt itself
# is not touched: marks are printed from hooks, never spliced into PS1.
builtin typeset -g _molf_ran=""
builtin typeset -g _molf_shims="${MOLF_SHIM_DIR-}"

_molf_urlencode() {
  builtin emulate -L zsh
  builtin setopt no_multibyte
  builtin local out="" i c
  for ((i = 1; i <= ${#1}; i++)); do
    c="${1[i]}"
    case "$c" in
      [a-zA-Z0-9/._~-]) out+="$c" ;;
      *) out+="%$(builtin printf '%02X' "'$c")" ;;
    esac
  done
  builtin print -rn -- "$out"
}

_molf_precmd() {
  builtin local code=$?
  if [[ -n "$_molf_shims" ]]; then
    path=("$_molf_shims" "${(@)path:#${(b)_molf_shims}}")
  fi
  if [[ -n "$_molf_ran" ]]; then
    builtin printf '\e]133;D;%s\e\\' "$code"
    _molf_ran=""
  fi
  builtin printf '\e]7;file://%s%s\e\\' "${HOST}" "$(_molf_urlencode "$PWD")"
  builtin printf '\e]133;A\e\\'
}

_molf_preexec() {
  _molf_ran=1
  builtin printf '\e]133;C\e\\'
}

_molf_line_init() {
  builtin printf '\e]133;B\e\\'
}

builtin autoload -Uz add-zsh-hook add-zle-hook-widget 2>/dev/null
add-zsh-hook precmd _molf_precmd
add-zsh-hook preexec _molf_preexec
if (( $+functions[add-zle-hook-widget] )); then
  add-zle-hook-widget line-init _molf_line_init 2>/dev/null
fi
builtin unset MOLF_SHELL_DIR MOLF_SHIM_DIR
