# Tells traz when this shell starts a coding agent, and when that ends, for
# `traz agents`. Made by `traz shell-hook bash`.
if [[ $- == *i* && -x __TRAZ__ && -z ${__traz_bin-} ]]; then
  __traz_bin=__TRAZ__
  __traz_agents='__AGENTS__'
  __traz_nothing=
  # An agent can have started this shell.
  __traz_outer=${TRAZ_RUN-}
  # Git for Windows has numbers of its own for programs.
  read -r __traz_pid 2>/dev/null </proc/$$/winpid || __traz_pid=$$

  # Tells traz that the command $1 starts, if it starts an agent. With $2, it may
  # also be the one before.
  __traz_start() {
    [[ $1 =~ $__traz_agents ]] || return 1
    __traz_run=$((${EPOCHSECONDS:-$(date +%s)} * 10000000 + $$))
    # Nobody waits for it, and it is no job of this shell.
    (
      export TRAZ_COMMAND=$1 TRAZ_SHELL_PID=$__traz_pid TRAZ_RUN=$__traz_run TRAZ_AGAIN=${2-}
      "$__traz_bin" hook shell start </dev/null >/dev/null 2>&1 &
    )
  }

  __traz_precmd() {
    local code=$?
    if [[ ${TRAZ_RUN-} != "$__traz_outer" ]]; then
      (
        export TRAZ_EXIT=$code
        "$__traz_bin" hook shell end </dev/null >/dev/null 2>&1 &
      )
      unset TRAZ_RUN
      # Without a value, it is not there for other programs.
      export TRAZ_RUN
      [[ -z $__traz_outer ]] || TRAZ_RUN=$__traz_outer
    fi
    # The number that the history has for the next command.
    __traz_next=${HISTCMD-}
    return $code
  }

  if [[ -n ${bash_preexec_imported-}${__bp_imported-} ]]; then
    __traz_preexec() {
      if __traz_start "$1"; then export TRAZ_RUN=$__traz_run; fi
    }
    preexec_functions+=(__traz_preexec)
    precmd_functions+=(__traz_precmd)
  elif ((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404)) && shopt -q promptvars; then
    # Bash expands PS0 before it runs a command, and has nothing else for that.
    # Only arithmetic can change a variable there: an offset in a text that is
    # empty.
    __traz_ps0() {
      local change=0 line again=
      line=$(HISTTIMEFORMAT= builtin history 1)
      # With usual settings, the history has no command that was typed after a
      # space, and none that is the same as the one before. It has no new number
      # then, and this line can be an older one.
      [[ ${HISTCMD-} != "$__traz_next" ]] || again=1
      if [[ "${PROMPT_COMMAND[*]}" == *__traz_precmd* &&
        $line =~ ^[[:space:]]*[0-9]+[[:space:]*][[:space:]](.*)$ ]] &&
        __traz_start "${BASH_REMATCH[1]}" "$again"; then
        change="TRAZ_RUN=$__traz_run"
      fi
      echo "$change"
    }
    export TRAZ_RUN
    PS0='${__traz_nothing:$(__traz_ps0):0}'"${PS0-}"
    if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
      PROMPT_COMMAND=(__traz_precmd "${PROMPT_COMMAND[@]}")
    else
      PROMPT_COMMAND=__traz_precmd${PROMPT_COMMAND:+$'\n'$PROMPT_COMMAND}
    fi
  fi
fi
