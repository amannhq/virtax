# Sourced (POSIX sh) by every script here that makes machines on a running cluster: none makes anything while
# machines it did not make are on the cluster.
#
# alone_or_refuse WHO [--mine KEY=VALUE] COMMAND...
#   COMMAND prints the cluster's machines as `vx --json machine list` does. When a machine on the cluster is not
#   the script's own (one labelled KEY=VALUE, with --mine) and not named in TRY_ALLOWED, or the list cannot be read
#   or understood, it says so with the command's own words and ends the calling script with status 2. A script
#   calls it before it makes anything.
# alone_check WHO [--mine KEY=VALUE] COMMAND...
#   The same, but it returns 1 instead of ending the script: for a check in the middle of a run.
# TRY_BESIDE_OTHERS=1 runs beside such machines; it still says how many there are.
# TRY_ALLOWED: names of machines that may stay on the cluster, separated by spaces; check unless set.
# A machine, disk, network or port labelled virtax.beside=yes is not foreign: it is someone's own (the owner's
#   server on staging), a script runs beside it and never moves, stops, removes or counts it. Both functions say
#   "WHO: beside: NAMES" once when such machines are there, and leave their names in alone_beside for a run's
#   record.
# alone_beside_on WORKER COMMAND...
#   Prints the names of the machines labelled virtax.beside=yes that run on WORKER, one a line, from COMMAND's list
#   of machines; returns 1 when the list cannot be read or understood. A script that drains or restarts WORKER
#   calls it first: those would move or touch such a machine.
alone_or_refuse() {
    alone_check "$@" || exit 2
}

alone_check() {
    alone_who=$1
    shift
    alone_mine=
    alone_beside=
    if [ "${1:-}" = --mine ]; then
        alone_mine=$2
        shift 2
    fi
    if ! alone_said=$("$@" 2>&1); then
        printf '%s: the cluster'"'"'s machines cannot be read, so it makes nothing. %s said: %s\n' \
            "$alone_who" "$*" "$(printf '%s' "$alone_said" | head -c 600 | tr '\n' ' ')" >&2
        return 1
    fi
    if ! alone_others=$(printf '%s' "$alone_said" | jq -er --arg allowed " ${TRY_ALLOWED-check} " --arg mine "$alone_mine" '
        .machines
        | if type == "array" then . else error("the answer holds no list of machines") end
        | map((.name // "") as $name
            | select(((.labels // {})["virtax.beside"]) != "yes")
            | select($mine == "" or ((.labels // {})[$mine | split("=")[0]] != ($mine | split("=")[1:] | join("="))))
            | select($name == "" or (($allowed | contains(" " + $name + " ")) | not))
            | if $name == "" then (.id // "a machine without a name or id") else $name end)
        | join("\n")' 2>&1); then
        printf '%s: the cluster'"'"'s machines cannot be understood, so it makes nothing. jq said: %s; the answer began: %s\n' \
            "$alone_who" "$(printf '%s' "$alone_others" | head -c 300 | tr '\n' ' ')" \
            "$(printf '%s' "$alone_said" | head -c 300 | tr '\n' ' ')" >&2
        return 1
    fi
    alone_beside=$(printf '%s' "$alone_said" | jq -r '
        .machines | map(select(((.labels // {})["virtax.beside"]) == "yes") | (.name // .id // "a machine without a name or id"))
        | join(", ")')
    [ -n "$alone_beside" ] &&
        printf '%s: beside: %s (labelled virtax.beside=yes: never moved, stopped, removed or counted)\n' \
            "$alone_who" "$alone_beside" >&2
    [ -z "$alone_others" ] && return 0
    alone_count=$(printf '%s\n' "$alone_others" | grep -c .)
    alone_names=$(printf '%s\n' "$alone_others" | head -n 8 | paste -sd, - | sed 's/,/, /g')
    [ "$alone_count" -gt 8 ] && alone_names="$alone_names and $((alone_count - 8)) more"
    if [ "${TRY_BESIDE_OTHERS:-0}" = 1 ]; then
        printf '%s: runs beside %s machines it did not make, as TRY_BESIDE_OTHERS=1 says: %s\n' \
            "$alone_who" "$alone_count" "$alone_names" >&2
        return 0
    fi
    printf '%s: %s machines it did not make are on the cluster (%s), so it makes nothing. TRY_BESIDE_OTHERS=1 runs beside them; TRY_ALLOWED names machines that may stay.\n' \
        "$alone_who" "$alone_count" "$alone_names" >&2
    return 1
}

alone_beside_on() {
    alone_worker=$1
    shift
    alone_listed=$("$@" 2>/dev/null) || return 1
    printf '%s' "$alone_listed" | jq -er --arg worker "$alone_worker" '
        .machines
        | if type == "array" then . else error("the answer holds no list of machines") end
        | map(select(((.labels // {})["virtax.beside"]) == "yes" and .on == $worker) | (.name // .id))
        | join("\n")' 2>/dev/null
}
