# Orbit shell integration for fish (OSC 133 + OSC 633;P CWD)
# Wraps the existing fish_prompt (starship/tide/custom) and uses fish's own
# preexec/postexec events, so user config keeps working as before.

status is-interactive; or exit 0
set -q __orbit_shell_integration_loaded; and exit 0
set -g __orbit_shell_integration_loaded 1
set -g __orbit_in_command 0

function __orbit_escape
    # string reads piped input line by line, so split on newlines first and
    # join the escaped lines back with the escaped newline.
    string split \n -- $argv[1] \
        | string replace -a '\\' '\\x5c' \
        | string replace -a ';' '\\x3b' \
        | string replace -a \r '\\x0d' \
        | string join '\\x0a'
end

function __orbit_preexec --on-event fish_preexec
    set -g __orbit_in_command 1
    set -l cmd (__orbit_escape (string join \n -- $argv))
    printf '\e]133;E;%s\a\e]133;C\a' "$cmd"
end

function __orbit_postexec --on-event fish_postexec
    set -l __orbit_exit $status
    if test "$__orbit_in_command" = 1
        if string match -qr '^[0-9]+$' -- "$CMD_DURATION"
            printf '\e]133;D;%d;dur_us=%d\a' $__orbit_exit (math "$CMD_DURATION * 1000")
        else
            printf '\e]133;D;%d\a' $__orbit_exit
        end
        set -g __orbit_in_command 0
    end
end

# Keep a copy of the user's prompt (functions -q also autoloads it) and wrap it
# with the prompt start/end marks.
if functions -q fish_prompt
    functions -c fish_prompt __orbit_user_fish_prompt
else
    function __orbit_user_fish_prompt
        printf '%s> ' (prompt_pwd)
    end
end

function fish_prompt
    set -l __orbit_exit $status
    printf '\e]633;P;Cwd=%s\a' (__orbit_escape "$PWD")
    printf '\e]133;A\a'
    # Give the user's prompt the real exit status (many prompts color on it).
    __orbit_set_status $__orbit_exit
    __orbit_user_fish_prompt
    printf '\e]133;B\a'
end

function __orbit_set_status
    return $argv[1]
end
