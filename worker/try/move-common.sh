# Sourced (bash) by worker/try/move-soak, move-cross and move-drain: the pieces they share to make pattern
# machines on a running cluster, move one and judge the move, and keep or clean up what they made.
#
# The sourcing script sets before it calls these: vx (the vx to run), state (a directory of its own), here (the
# directory of these scripts), network (the network its machines go on, once made), base (the image disk, once
# made), prefix (the name its things start with). It may set JUDGE_SSH ("worker-0=ubuntu@10.0.0.1 ...").
#
# Each move is one line of $state/moves.tsv: machine, its move, way, outcome (moved, called-off or lost), path
# (switch, point(why) or -), still in ms (pause to running there, as the source works it out; - before a build that
# says it), held in ms as the source counts it, and why a move was called off. A failure is one line of
# $state/failures: a page or block that DIFFERS inside a machine, a writer that does not go on, a move refused or not
# over in time, or a machine that is not as it was before the move.

inside=$(cat "$here/move-judge-inside.py")
touch "$state/made" "$state/failures" "$state/moves.tsv"

say() { printf '%s %s\n' "$(date -u +%H:%M:%S)" "$*" >&2; }
json() { "$vx" --json "$@"; }
failed() { printf '%s %s\n' "$(date -u +%H:%M:%S)" "$*" >>"$state/failures"; say "FAILURE: $*"; }
id_of() { cat "$state/$1.id"; }
# Machine ID's record from vx, asked up to five times while the read fails; fails when it never answers a record.
record_of() {
    local said try
    for try in 1 2 3 4 5; do
        said=$(json machine get "$1" 2>/dev/null) && jq -e 'type == "object"' <<<"$said" >/dev/null 2>&1 &&
            { printf '%s\n' "$said"; return 0; }
        [ "$try" = 5 ] || sleep "${MOVE_READ_PAUSE:-1}"
    done
    return 1
}
# Where machine ID is ("-": placed nowhere), and its phase; "?" and a failure when its record cannot be read, which is
# never taken for an answer.
on_of() { local r; r=$(record_of "$1") || { echo "?"; return 1; }; jq -r '.on // "-"' <<<"$r"; }
phase_of() { local r; r=$(record_of "$1") || { echo "?"; return 1; }; jq -r '(.phase // "-") | ascii_downcase | sub("^phase_"; "")' <<<"$r"; }
field() { grep -o "$1=[^ ]*" <<<"$2" | head -1 | cut -d= -f2- | tr -d '"'; }
ssh_to() {
    local pair
    for pair in ${JUDGE_SSH:-}; do
        [ "${pair%%=*}" = "$1" ] && { echo "${pair#*=}"; return; }
    done
    echo "$1"
}

# The lines of WORKER's log that name machine ID, from SINCE (UTC) on, without colours; the worker's directory is
# found from its systemd unit, never with ps or pgrep (a process stuck in the kernel makes them hang).
lines_of() {
    ssh -o BatchMode=yes -o ConnectTimeout=10 "$(ssh_to "$1")" "config=\$(systemctl show -p ExecStart virtax-worker-$1.service | grep -o -- '--config [^ ;]*' | head -1 | cut -d' ' -f2); [ -n \"\$config\" ] && sudo -n grep -a '$2' \"\$(dirname \"\$config\")/worker.log\"" </dev/null 2>/dev/null |
        sed -E 's/\x1b\[[0-9;]*m//g' | awk -v s="$3" '$1 >= s'
}

# vx machine exec with ARGS, asked again for up to 5 s while the cluster says it has no such machine, as it may for
# a moment after a move.
exec_in() {
    local began answer status err
    began=$(date +%s.%N)
    err=$(mktemp "$state/exec.XXXXXX")
    while :; do
        answer=$("$vx" machine exec --no-terminal "$@" 2>"$err")
        status=$?
        if [ $status -ne 0 ] && grep -q "no such machine" "$err" &&
            awk -v a="$began" -v b="$(date +%s.%N)" 'BEGIN { exit !(b - a < 5) }'; then
            sleep 0.2
            continue
        fi
        break
    done
    printf '%s' "$answer"
    [ -n "$answer" ] && echo
    rm -f "$err"
    return $status
}

# What the machine's kernel log says of its pattern: "differs alive-line". Fails (1) when the exec fails while the
# cluster still answers for the machine: the guest does not answer. Fails (3) when the exec fails and the machine's
# record cannot be had either: the reading itself failed (vx or the cluster), which is no word on the guest.
inside_says() {
    local said
    if said=$(exec_in --timeout 30s "$1" -- sh -c \
        'echo "$(dmesg | grep -c "vxpat: DIFFERS") $(dmesg | grep "vxpat: alive who=w0" | tail -n 1 | sed "s/.*vxpat: //")"' 2>/dev/null); then
        tail -n 1 <<<"$said"
        return 0
    fi
    [ -z "$said" ] || tail -n 1 <<<"$said"
    record_of "$1" >/dev/null 2>&1 && return 1
    return 3
}

# Makes a pattern machine NAME on ON with MEMORY and the environment pairs that follow (move-judge-inside.py).
make_machine() {
    local name=$1 on=$2 memory=$3 disk made envs=() pair
    shift 3
    disk=$(json disk copy --name "$name-disk" "$base" | jq -r '.id // empty')
    [ -n "$disk" ] || { failed "$name: no copy of the image disk"; return 1; }
    echo "disk $disk" >>"$state/made"
    echo "$disk" >"$state/$name.disk"
    printf '%s\n' "$@" >"$state/$name.env"
    "$vx" disk wait "$disk" >/dev/null || { failed "$name: its disk is not ready"; return 1; }
    for pair in "$@"; do envs+=(--env "$pair"); done
    made=$(json machine create --name "$name" --on "$on" --memory "$memory" --net "eth0=$network" "${envs[@]}" \
        --command python3 --command=-c --command "$inside" "$disk" 2>/dev/null)
    jq -e .id <<<"$made" >/dev/null 2>&1 || { failed "$name: not made: $(tr '\n' ' ' <<<"$made" | cut -c1-300)"; return 1; }
    jq -r .id <<<"$made" >"$state/$name.id"
    echo "machine $(id_of "$name")" >>"$state/made"
}

# Waits up to 15 minutes until NAME's first writer says it is alive.
alive() {
    local id until=$((SECONDS + 900))
    id=$(id_of "$1")
    while [ $SECONDS -lt $until ]; do
        [[ "$(inside_says "$id")" == *"alive who=w0"* ]] && return 0
        sleep 3
    done
    return 1
}

address_of() {
    json machine get "$1" | jq -r '[.shape.devices[]? | select(.kind == "net") | .address // empty][0] // empty'
}

# The writer's pass and the DIFFERS count of NAME, for judge_inside: "differs pass".
pattern_of() {
    local said status
    said=$(inside_says "$(id_of "$1")")
    status=$?
    echo "$(awk '{ print $1 }' <<<"$said") $(grep -o 'cpu=[0-9]*' <<<"$said" | cut -d= -f2)"
    return "$status"
}

# What a script does with a reading that could not be made (inside_says' 3): fails, unless the script says otherwise
# (the cross-build gate refuses).
unread_reading() { failed "$@"; }

# Judges NAME's pattern after a move: no DIFFERS line, and its writer went on past BEFORE (a "differs pass" of
# pattern_of); WHAT names the move in a failure. The writer says where it is only every 5 s or so, and a guest busy
# after a move may say it later: a pass not past BEFORE is read again every 2 s, for up to JUDGE_ALIVE_WAIT (60) s,
# and judged on the last reading; the wait is said.
judge_inside() {
    local name=$1 before=$2 what=$3 after differs pass_before pass_after again waited=0
    after=$(pattern_of "$name")
    [ $? != 3 ] || { unread_reading "$name after $what: its kernel log cannot be read: neither the exec nor its record answered"; return; }
    read -r differs pass_after <<<"$after"
    pass_before=$(awk '{ print $2 }' <<<"$before")
    if [[ "$differs" =~ ^[0-9]+$ ]] && [ "$differs" = 0 ] && [[ "$pass_before" =~ ^[0-9]+$ ]] &&
        [[ "$pass_after" =~ ^[0-9]+$ ]] && [ "$pass_after" -le "$pass_before" ]; then
        local began=$SECONDS until=$((SECONDS + ${JUDGE_ALIVE_WAIT:-60}))
        while [ $SECONDS -lt $until ]; do
            sleep 2
            again=$(pattern_of "$name") || continue
            read -r differs pass_after <<<"$again"
            after=$again
            [[ "$differs" =~ ^[0-9]+$ ]] && [ "$differs" = 0 ] || break
            [[ "$pass_after" =~ ^[0-9]+$ ]] && [ "$pass_after" -gt "$pass_before" ] && break
        done
        waited=$((SECONDS - began))
        say "$name after $what: its writer said where it is again after $waited s more (pass $pass_before before, $pass_after now)"
    fi
    if ! [[ "$differs" =~ ^[0-9]+$ ]]; then
        failed "$name after $what: its kernel log cannot be read ($after)"
    elif [ "$differs" -gt 0 ]; then
        failed "$name after $what: $differs DIFFERS lines in its kernel log: $(exec_in --timeout 30s "$(id_of "$name")" -- sh -c 'dmesg | grep "vxpat: DIFFERS" | head -n 3' 2>&1 | tr '\n' ' ' | cut -c1-400)"
    elif [ -n "$pass_before" ] && [ -n "$pass_after" ] && [ "$pass_after" -le "$pass_before" ]; then
        failed "$name after $what: its writer does not go on (pass $pass_before before, $pass_after after, read again for $waited s)"
    fi
}

# How a move of machine ID that began at SINCE on worker FROM went, from FROM's log: "path still_ms held_ms why".
move_said() {
    local id=$1 from=$2 since=$3 src switch point off path still held why
    src=$(lines_of "$from" "$id" "$since")
    switch=$(grep "the move's switch, step by step" <<<"$src" | tail -1)
    point=$(grep "the move switches through a point" <<<"$src" | tail -1)
    off=$(grep "the move is called off" <<<"$src" | tail -1)
    path=-
    if grep -q "paused_saved_us=" <<<"$switch"; then
        path=switch
    elif [ -n "$point" ]; then
        path="point($(sed -nE 's/.* why=(.*)$/\1/p' <<<"$point" | tr -d '"' | tr ' ' '_'))"
    fi
    still=$(field still_us "$switch")
    held=$(field held_us "$switch")
    why=$(sed -E 's/.*the move is called off: //; s/ id=mch_.*//' <<<"$off" | tr '\t' ' ')
    printf '%s\t%s\t%s\t%s' "$path" "$(awk -v u="${still:-}" 'BEGIN { if (u == "") print "-"; else printf "%.1f", u / 1000 }')" \
        "$(awk -v u="${held:-}" 'BEGIN { if (u == "") print "-"; else printf "%.1f", u / 1000 }')" "${why:--}"
}

# Where a move's window in the source worker's log starts: this machine's clock, unless the script gives its own
# (the cross-build gate reads the source worker's).
move_since() { date -u +%Y-%m-%dT%H:%M:%S; }

# Moves machine NAME to TO and judges the move; N names it. Appends its line to moves.tsv and prints it. A move
# that is not over within WAIT (300 s) is a failure; one called off is not, and says why. One around a reading that
# cannot be made (where the machine is, or the window's start) fails too, as "lost", unless MOVE_UNREAD=refuse: then
# it is "unread", kept in $state/unread for the script to refuse.
move_once() {
    local name=$1 to=$2 n=$3 id from since answer status on outcome said
    id=$(id_of "$name")
    from=$(on_of "$id")
    since=$(move_since "$from")
    answer=$(timeout "${WAIT:-300}" "$vx" --json machine move "$id" --to "$to" --wait 2>&1)
    status=$?
    on=$(on_of "$id")
    if [ "$from" = "?" ] || [ "$on" = "?" ] || [ "$since" = "?" ]; then
        case "${MOVE_UNREAD:-fail}" in
        refuse)
            outcome=unread
            echo "$name move $n: where it is, or its window's start, could not be read (before: $from, after: $on, since: $since; vx said $status)" >>"$state/unread"
            ;;
        *)
            outcome=lost
            failed "$name move $n $from>$to: where it is could not be read (before: $from, after: $on; vx said $status: $(tr '\n' ' ' <<<"$answer" | cut -c1-200))"
            ;;
        esac
    elif [ "$on" = "$to" ]; then
        outcome=moved
    elif [ "$on" = "$from" ]; then
        outcome=called-off
    else
        outcome=lost
        failed "$name move $n $from>$to: not over within ${WAIT:-300} s (vx said $status: $(tr '\n' ' ' <<<"$answer" | cut -c1-200)); it is on $on"
    fi
    said=$(move_said "$id" "$from" "$since")
    printf '%s\t%s\t%s>%s\t%s\t%s\n' "$name" "$n" "$from" "$to" "$outcome" "$said" | tee -a "$state/moves.tsv"
}

# The worker that is not WORKER, of A and B.
other_of() { [ "$1" = "$a" ] && echo "$b" || echo "$a"; }

# Keeps everything made and pauses the machines, after a failure, for it to be read.
keep_and_pause() {
    local id
    while read -r id <&3; do
        "$vx" machine pause "$id" --wait >/dev/null 2>&1 || say "not paused: machine $id"
    done 3< <(awk '$1 == "machine" { print $2 }' "$state/made")
    say "KEPT AND PAUSED, as the run failed: nothing it made is removed ($(tr '\n' ' ' <"$state/made"); image disk ${base:-none}; network ${network:-none})"
}

# Removes everything made: machines, then disks, the image disk and the network; after any failure, keeps and
# pauses instead. KEEP=1 keeps everything as it is.
cleanup() {
    local id
    [ "${KEEP:-0}" = 1 ] && { say "kept: $(tr '\n' ' ' <"$state/made")"; return; }
    [ -s "$state/failures" ] && { keep_and_pause; return; }
    while read -r id <&3; do "$vx" port release "$id" >/dev/null 2>&1; done 3< <(awk '$1 == "port" { print $2 }' "$state/made")
    while read -r id <&3; do
        "$vx" machine stop "$id" --force --wait >/dev/null 2>&1
        "$vx" machine remove "$id" >/dev/null 2>&1 || say "not removed: machine $id"
    done 3< <(awk '$1 == "machine" { print $2 }' "$state/made")
    sleep 5
    while read -r id <&3; do "$vx" disk remove "$id" >/dev/null 2>&1; done 3< <(awk '$1 == "disk" { print $2 }' "$state/made")
    [ -n "${base:-}" ] && "$vx" disk remove "$base" >/dev/null 2>&1
    [ -n "${network:-}" ] && for _ in 1 2 3 4 5 6; do "$vx" network remove "$network" >/dev/null 2>&1 && break; sleep 5; done
}

# Makes the network and image disk the machines share, after the cluster was seen to hold no machine of anyone else.
make_ground() {
    . "$here/alone.sh"
    alone_or_refuse "$prefix" "$vx" --json machine list
    local worker
    for worker in "$a" "$b"; do
        ssh -o BatchMode=yes -o ConnectTimeout=10 "$(ssh_to "$worker")" 'sudo -n true' </dev/null 2>/dev/null ||
            { say "cannot read $worker's log: ssh $(ssh_to "$worker") with sudo -n does not work (JUDGE_SSH)"; exit 2; }
    done
    network=$(json network create --name "$prefix-net" | jq -r '.id // empty')
    [ -n "$network" ] || { say "the network $prefix-net is not made"; exit 2; }
    base=$(json disk from-image "${IMAGE:-docker.io/library/python:3.12-alpine}" --name "$prefix-image" | jq -r '.id // empty')
    [ -n "$base" ] || { say "the image disk is not made"; exit 2; }
    "$vx" disk wait "$base" >/dev/null || { say "the image disk is not ready"; exit 2; }
}

# Per machine: moves, outcomes and the still median and largest, of moves.tsv.
summary() {
    awk -F'\t' '{ n[$1]++; o[$1 " " $4]++; if ($7 ~ /^[0-9.]+$/) s[$1] = s[$1] " " $7 }
        END { for (m in n) { printf "%s: %d moves", m, n[m]; for (k in o) { split(k, x, " "); if (x[1] == m) printf ", %s %d", x[2], o[k] }
            c = split(s[m], v, " "); asort(v); if (c) printf "; still median %s ms, largest %s ms", v[int((c + 1) / 2)], v[c]; print "" } }' "$state/moves.tsv"
}
