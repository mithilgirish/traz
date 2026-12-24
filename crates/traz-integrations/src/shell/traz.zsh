# Tells traz when this shell starts a coding agent, and when that ends, for
# `traz agents`. Made by `traz shell-hook zsh`.
if [[ -o interactive && -x __TRAZ__ && -z ${__traz_bin-} ]]; then
  typeset -g __traz_bin=__TRAZ__
  typeset -g __traz_agents='__AGENTS__'
  # An agent can have started this shell.
  typeset -g __traz_outer=${TRAZ_RUN-} __traz_run=
  zmodload zsh/datetime 2>/dev/null

  __traz_preexec() {
    emulate -L zsh
    local MATCH match mbegin mend
    integer MBEGIN MEND
    # In $3, the aliases are replaced.
    [[ $3 =~ $__traz_agents ]] || return 0
    __traz_run="${EPOCHSECONDS:-$SECONDS}-$$"
    export TRAZ_RUN=$__traz_run
    # Nobody waits for it, and it is no job of this shell.
    (
      export TRAZ_COMMAND=$3 TRAZ_SHELL_PID=$$
      "$__traz_bin" hook shell start </dev/null >/dev/null 2>&1 &
    )
  }

  __traz_precmd() {
    local code=$?
    [[ -n $__traz_run ]] || return 0
    (
      export TRAZ_RUN=$__traz_run TRAZ_EXIT=$code
      "$__traz_bin" hook shell end </dev/null >/dev/null 2>&1 &
    )
    __traz_run=
    if [[ -n $__traz_outer ]]; then
      export TRAZ_RUN=$__traz_outer
    else
      unset TRAZ_RUN
    fi
  }

  autoload -Uz add-zsh-hook
  add-zsh-hook preexec __traz_preexec
  precmd_functions=(__traz_precmd $precmd_functions)
fi
