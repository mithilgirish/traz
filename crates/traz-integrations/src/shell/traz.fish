# Tells traz when this shell starts a coding agent, and when that ends, for
# `traz agents`. Made by `traz shell-hook fish`.
if status is-interactive; and test -x __TRAZ__; and not set -q __traz_bin
    set -g __traz_bin __TRAZ__
    set -g __traz_agents '__AGENTS__'
    set -g __traz_run
    # An agent can have started this shell.
    set -g __traz_outer $TRAZ_RUN

    function __traz_preexec --on-event fish_preexec
        string match -qr -- $__traz_agents "$argv[1]"; or return 0
        set -g __traz_run (date +%s)-$fish_pid
        set -gx TRAZ_RUN $__traz_run
        # Nobody waits for it, and it is no job of this shell.
        TRAZ_COMMAND="$argv[1]" TRAZ_SHELL_PID=$fish_pid $__traz_bin hook shell start </dev/null >/dev/null 2>&1 &
        disown 2>/dev/null
    end

    function __traz_postexec --on-event fish_postexec
        set -l code $status
        test -n "$__traz_run"; or return 0
        TRAZ_EXIT=$code $__traz_bin hook shell end </dev/null >/dev/null 2>&1 &
        disown 2>/dev/null
        set -g __traz_run
        if test -n "$__traz_outer"
            set -gx TRAZ_RUN $__traz_outer
        else
            set -e TRAZ_RUN
        end
    end
end
