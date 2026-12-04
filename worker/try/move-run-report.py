"""The report of a measured run of worker/try/move-run, from what the run keeps in its directory.

usage: move-run-report.py report DIR      the whole report, every pass side by side
       move-run-report.py held PASS_DIR   one line per machine for the run history: machine, moves, held min, median,
                                          max, still min, median, max (us; - where the build does not say still_us)
       move-run-report.py still-approx PASS_DIR LINES
                                          pairs the redirect and arrival lines in LINES (worker TAB line) into
                                          PASS_DIR/still-approx.tsv

Reads, per pass directory DIR/pass-<reader>: window (began ended), nodes.txt, <script>.out, <script>.exit, the
scripts' notes copied to <script>.notes/, and census/<worker>.<log>.txt (ERROR and WARN lines of the window).
Targets come from the environment: RUN_HELD_TARGET_MS (100), RUN_BIGDISK_TARGET_MS (150), RUN_HEAVY_TARGET_MBPS
(2000), RUN_KNOWN (more known ERROR/WARN patterns, regular expressions joined by |).
"""

import json
import os
import re
import sys

SCRIPTS = [("judge", "move-judge"), ("flows", "move-flows"), ("pg", "move-pg")]
HELD_TARGET = int(os.environ.get("RUN_HELD_TARGET_MS", "100"))
BIGDISK_TARGET = int(os.environ.get("RUN_BIGDISK_TARGET_MS", "150"))
HEAVY_TARGET = int(os.environ.get("RUN_HEAVY_TARGET_MBPS", "2000"))
KNOWN = [
    ("Freeze not warm here (ERROR at stops)", re.compile(r" ERROR .*is not warm here")),
    ("the volume is dropped while a vmm has it (WARN, storage.log)", re.compile(r" WARN .*the volume is dropped while a vmm has it")),
]
if os.environ.get("RUN_KNOWN"):
    KNOWN.append(("RUN_KNOWN: " + os.environ["RUN_KNOWN"], re.compile(os.environ["RUN_KNOWN"])))
HISTORY_JUDGE = os.environ.get("JUDGE_HISTORY", os.path.expanduser("~/.cache/virtax/move-judge-held.tsv"))
HISTORY_RUN = os.environ.get("RUN_HISTORY", os.path.expanduser("~/.cache/virtax/move-run-held.tsv"))
# Machines with a net and a small disk, held to RUN_HELD_TARGET_MS.
SMALL = {"judge-idle", "judge-disk", "judge-net", "flows-mover", "pg-mover"}


def read(path, default=""):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return default


def rows(path):
    return [line.split("\t") for line in read(path).splitlines() if line.strip()]


def col(row, i):
    return row[i] if i < len(row) and row[i] not in ("", "-") else ""


def num(text):
    try:
        return float(text)
    except (TypeError, ValueError):
        return None


def median(xs):
    xs = sorted(xs)
    return xs[(len(xs) + 1) // 2 - 1] if xs else None


def spread(xs, scale=1.0, unit="ms"):
    xs = sorted(x / scale for x in xs)
    if not xs:
        return "-"
    return f"min {xs[0]:.1f} median {median(xs):.1f} max {xs[-1]:.1f} {unit} ({len(xs)})"


def pairs(text):
    """key=value pieces of a field like 'a=1,b=2+3' as numbers; a sum is added up."""
    out = {}
    for piece in text.split(","):
        if "=" not in piece:
            continue
        key, value = piece.split("=", 1)
        parts = [num(p) for p in value.split("+")]
        if parts and all(p is not None for p in parts):
            out[key] = sum(parts)
    return out


def silence(text):
    m = re.match(r"(\d+)ms", text or "")
    return int(m.group(1)) if m else None


def notes(pass_dir, script):
    return os.path.join(pass_dir, script + ".notes")


def verdict(pass_dir, script):
    out = read(os.path.join(pass_dir, script + ".out"))
    exit_code = read(os.path.join(pass_dir, script + ".exit")).strip()
    if not exit_code and not out:
        return "NOT RUN"
    lines = [line.strip() for line in out.splitlines()]
    for line in reversed(lines):
        if line in ("PASS", "FAIL"):
            return line
    return f"DID NOT FINISH (exit {exit_code or '?'})"


def judge_rows(pass_dir):
    return rows(os.path.join(notes(pass_dir, "judge"), "moves.tsv"))


def flows_rows(pass_dir):
    return rows(os.path.join(notes(pass_dir, "flows"), "moves.tsv"))


def pg_rows(pass_dir):
    return rows(os.path.join(notes(pass_dir, "pg"), "moves.tsv"))


def held_by_machine(pass_dir):
    """machine -> held still of each move, in us."""
    held = {}
    for r in judge_rows(pass_dir):
        h = num(col(r, 19))
        if h is not None:
            held.setdefault(r[0], []).append(h)
    for r in flows_rows(pass_dir):
        h = num(col(r, 4))
        if h is not None and col(r, 1) != "paused":
            held.setdefault("flows-mover", []).append(h)
    for r in pg_rows(pass_dir):
        h = num(col(r, 3))
        if h is not None:
            held.setdefault("pg-mover", []).append(h)
    return held


def by_machine(pass_dir, judge_index, flows_index, pg_index):
    """machine -> the figure in those columns of each move, in us (judge, flows, pg; None: not there)."""
    out = {}
    for rows_of, index, name in ((judge_rows, judge_index, None), (flows_rows, flows_index, "flows-mover"),
                                 (pg_rows, pg_index, "pg-mover")):
        if index is None:
            continue
        for r in rows_of(pass_dir):
            if name == "flows-mover" and col(r, 1) == "paused":
                continue
            v = num(col(r, index))
            if v is not None:
                out.setdefault(name or r[0], []).append(v)
    return out


def still_by_machine(pass_dir):
    """The machine's real stillness, as the source works it out (still_us), where the build says it."""
    return by_machine(pass_dir, 30, 11, 8)


def approx_by_machine(pass_dir):
    """The destination's 'runs' time minus the source's pause, from two clocks: the judge's column, else
    still-approx.tsv (move-still-approx) for a run whose judge did not work it out."""
    found = by_machine(pass_dir, 32, None, None)
    from_logs = {}
    for r in rows(os.path.join(pass_dir, "still-approx.tsv")):
        v = num(col(r, 3))
        if v is not None:
            from_logs.setdefault(r[0], []).append(v)
    for machine, xs in from_logs.items():
        found.setdefault(machine, xs)
    return found


def redirect_lines(pass_dir, label):
    figures = {}
    for r in judge_rows(pass_dir):
        for piece in col(r, 31).replace(";", ",").split(","):
            key, _, value = piece.partition("=")
            key = key.split(":")[-1]
            if num(value) is not None:
                figures.setdefault(key, []).append(num(value))
    if not figures:
        for line in read(os.path.join(pass_dir, "still-lines.txt")).splitlines():
            if "packets go to the worker it moves to" in line:
                for key in ("redirect_us", "told_us", "taken_us", "flows"):
                    m = re.search(r"\b%s=(\d+)" % key, line)
                    if m:
                        figures.setdefault(key, []).append(float(m.group(1)))
    if not figures:
        return [f"  [{label}] no redirect line read (a build before it)"]
    return [f"  [{label}] medians over {max(len(v) for v in figures.values())} moves: "
            + " ".join(f"{k}={median(v):.0f}" for k, v in figures.items())]


def still_approx(pass_dir, lines_file):
    """Pairs each redirect line of a machine (on the worker it leaves) with the next 'runs here' line of it on
    the worker it goes to, and writes still-approx.tsv: machine, way, at, approximate stillness in us."""
    names = {}
    for script in ("judge", "flows", "pg"):
        directory = notes(pass_dir, script)
        for file in os.listdir(directory) if os.path.isdir(directory) else []:
            if file.endswith(".id"):
                names[read(os.path.join(directory, file)).strip()] = file[:-3]
    stamp = re.compile(r"^\S+T(\d+):(\d+):([\d.]+)Z")
    redirects, arrivals = [], []
    for line in read(lines_file).splitlines():
        worker, _, text = line.partition("\t")
        m = stamp.match(text)
        ident = re.search(r"\bid=(mch_[0-9a-f]+)", text)
        if not m or not ident or ident.group(1) not in names:
            continue
        at = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3))
        if "packets go to the worker it moves to" in text:
            to = re.search(r"\bto=(\S+)", text)
            took = re.search(r"\bredirect_us=(\d+)", text)
            if to and took:
                redirects.append((at, ident.group(1), worker, to.group(1), int(took.group(1))))
        elif "runs here, step by step" in text or "the moved machine runs in the vmm built ahead" in text:
            arrivals.append((at, ident.group(1), worker))
    arrivals.sort()
    out = []
    for at, ident, worker, to, took in sorted(redirects):
        paused = at - took / 1e6
        ran = next((a for a, i, w in arrivals if i == ident and w == to and a > at), None)
        if ran is not None and ran - paused < 30:
            out.append(f"{names[ident]}\t{worker}>{to}\t{at:.6f}\t{(ran - paused) * 1e6:.0f}")
    with open(os.path.join(pass_dir, "still-approx.tsv"), "w", encoding="utf-8") as f:
        f.write("\n".join(out) + ("\n" if out else ""))
    print(f"{len(out)} moves paired")


def window(pass_dir):
    parts = read(os.path.join(pass_dir, "window")).split()
    return (parts + ["", ""])[:2]


def previous(machine, began):
    """The run before BEGAN for MACHINE: (when, build, median us, min us, max us), from move-run's history,
    else the judge's (median only)."""
    best = None
    for r in rows(HISTORY_RUN):
        if len(r) >= 8 and r[3] == machine and r[0] < began:
            best = (r[0], f"{r[2]} {r[1]}", num(r[6]), num(r[5]), num(r[7]))
    if best:
        return best
    for r in rows(HISTORY_JUDGE):
        if len(r) >= 4 and r[2] == machine and r[0] < began:
            best = (r[0], r[1], num(r[3]), None, None)
    return best


def against(machine, xs):
    target = HELD_TARGET if machine in SMALL else BIGDISK_TARGET if machine == "judge-bigdisk" else None
    if target is None or not xs:
        return ""
    over = sum(1 for x in xs if x / 1000 > target)
    return f"; target {target} ms: median {'met' if median(xs) / 1000 <= target else 'MISSED'}, {over} of {len(xs)} moves over"


def held_lines(pass_dir, label):
    began, _ = window(pass_dir)
    out = []
    stills, approx = still_by_machine(pass_dir), approx_by_machine(pass_dir)
    for machine, hs in sorted(held_by_machine(pass_dir).items()):
        if machine in stills:
            out.append(f"  {machine:14} [{label}] STILL (pause to running there, the source's clock) {spread(stills[machine], 1000)}"
                       + against(machine, stills[machine]))
        elif machine in approx:
            out.append(f"  {machine:14} [{label}] still, APPROXIMATE (destination's runs minus source's pause, two clocks ~4 ms apart) "
                       f"{spread(approx[machine], 1000)}" + against(machine, approx[machine]))
        line = f"  {machine:14} [{label}] held as the source counts it {spread(hs, 1000)}"
        if machine not in stills and machine not in approx:
            line += against(machine, hs)
        before = previous(machine, began)
        if before and before[2]:
            change = (median(hs) - before[2]) / before[2] * 100
            line += f"; previous run {before[0]} ({before[1]}): median {before[2] / 1000:.1f} ms ({change:+.0f}%)"
        else:
            line += "; no previous run"
        out.append(line)
    return out


def heavy_lines(pass_dir, label):
    sent, received = {}, {}
    for r in judge_rows(pass_dir):
        if r[0] != "judge-heavy" or col(r, 3) != "moved":
            continue
        into = col(r, 2).split(">")[-1]
        for piece in col(r, 5).split():
            m = re.match(r"(\d+):(\d+)MB@([\d.]+)", piece)
            if m and int(m.group(2)) >= 64:
                sent.setdefault(into, []).append(float(m.group(3)))
        for piece in col(r, 6).split():
            m = re.match(r"(\d+):([\d.]+)", piece)
            if m:
                received.setdefault(into, []).append(float(m.group(2)))
    out = []
    for into in sorted(set(sent) | set(received)):
        s, v = sent.get(into, []), received.get(into, [])
        met = sum(1 for x in s if x >= HEAVY_TARGET)
        out.append(
            f"  judge-heavy    [{label}] into {into}: rounds of 64 MB or more, as the sender says: {spread(s, unit='MB/s')}, "
            f"{met} of {len(s)} at {HEAVY_TARGET} MB/s or more; each sender's rate as the receiver holds it: {spread(v, unit='MB/s')}"
        )
    return out or [f"  judge-heavy    [{label}] no moved round to read"]


def round_rate_lines(pass_dir, label):
    """Each machine's rounds as the sender says, into each worker: round 0 apart from the later rounds."""
    rates = {}
    for r in judge_rows(pass_dir):
        into = col(r, 2).split(">")[-1]
        for piece in col(r, 5).split():
            m = re.match(r"(\d+):(\d+)MB@([\d.]+)", piece)
            if m and int(m.group(2)) > 0:
                kind = "round 0" if m.group(1) == "0" else "later rounds"
                rates.setdefault((r[0], into, kind), []).append(float(m.group(3)))
    out = []
    for (machine, into, kind), xs in sorted(rates.items()):
        out.append(f"  {machine:14} [{label}] into {into}, {kind}: {spread(xs, unit='MB/s')}")
    return out or [f"  [{label}] no round read"]


def share_lines(pass_dir, label):
    """How long each machine's rounds ran under each share of its processors, over all its moves, and the moves
    whose rounds were slowed."""
    total, slowed = {}, {}
    for r in judge_rows(pass_dir):
        for piece in col(r, 33).split(","):
            share, _, seconds = piece.partition(":")
            if num(share) is None or num(seconds) is None:
                continue
            total.setdefault(r[0], {}).setdefault(share, 0.0)
            total[r[0]][share] += num(seconds)
            if num(share) < 1:
                slowed.setdefault(r[0], set()).add(r[1])
    out = []
    for machine, shares in sorted(total.items()):
        parts = ", ".join(f"{share} {seconds:.1f} s" for share, seconds in sorted(shares.items(), key=lambda kv: -float(kv[0])))
        moves = sorted(slowed.get(machine, set()), key=int)
        out.append(f"  {machine:14} [{label}] rounds under each share: {parts}"
                   + (f"; slowed in moves {', '.join(moves)}" if moves else "; never slowed"))
    return out or [f"  [{label}] no share read (a build that does not slow a machine, or a judge before it)"]


def path_lines(pass_dir, label):
    out = []
    by = {}
    for r in judge_rows(pass_dir):
        by.setdefault(r[0], {}).setdefault(col(r, 23) or "-", 0)
        by[r[0]][col(r, 23) or "-"] += 1
    for machine, paths in sorted(by.items()):
        out.append(f"  {machine:14} [{label}] " + ", ".join(f"{p} {n}" for p, n in sorted(paths.items())))
    return out or [f"  [{label}] no judged move"]


def step_lines(pass_dir, label, index, name):
    steps = {}
    for r in judge_rows(pass_dir):
        if col(r, 23) != "switch" and index != 26:
            continue
        for key, value in pairs(col(r, index)).items():
            steps.setdefault(key, []).append(value)
    if not steps:
        return [f"  [{label}] {name}: none"]
    return [f"  [{label}] {name} (median us over {max(len(v) for v in steps.values())} moves): "
            + " ".join(f"{k}={median(v):.0f}" for k, v in steps.items())]


def state_lines(pass_dir, label):
    totals = [num(col(r, 29).split(":")[0]) for r in judge_rows(pass_dir) if col(r, 29)]
    totals = [t for t in totals if t is not None]
    return [f"  [{label}] taking the machine's state on the worker it left: {spread(totals, 1000)}"]


def silence_lines(pass_dir, label):
    out = []
    names = {6: "kept inbound connection", 7: "outside client, a new connection every 50 ms",
             8: "east-west connection", 9: "outbound connection"}
    fr = flows_rows(pass_dir)
    for i, name in names.items():
        running = [silence(col(r, i)) for r in fr if col(r, 1) != "paused" and silence(col(r, i)) is not None]
        paused = [silence(col(r, i)) for r in fr if col(r, 1) == "paused" and silence(col(r, i)) is not None]
        broke = sum(1 for r in fr if "broke" in col(r, i))
        out.append(f"  [{label}] flows {name}: longest silence per move {spread(running)}"
                   + (f"; the paused move {paused[0]} ms" if paused else "") + (f"; BROKE in {broke} moves" if broke else ""))
    pr = pg_rows(pass_dir)
    for i, name in {5: "Postgres kept connection (a write every 50 ms)", 6: "Postgres sign-in + SELECT 1 every 50 ms"}.items():
        xs = [silence(col(r, i)) for r in pr if silence(col(r, i)) is not None]
        broke = sum(1 for r in pr if "broke" in col(r, i))
        out.append(f"  [{label}] {name}: pause per move {spread(xs)}" + (f"; BROKE in {broke} moves" if broke else ""))
    return out


def tap_lines(pass_dir, label):
    moves, frames, left = 0, 0, 0
    for r in judge_rows(pass_dir):
        dropped_here = 0
        for tap in col(r, 28).split(";"):
            m = re.search(r"from_unread/dropped=(\d+|-)/(\d+|-),to_dropped=(\d*)", tap)
            if not m:
                continue
            d = sum(int(x) for x in (m.group(2), m.group(3)) if x.isdigit())
            left += int(m.group(1)) if m.group(1).isdigit() else 0
            dropped_here += d
        if dropped_here:
            moves += 1
            frames += dropped_here
    return [f"  [{label}] frames dropped on a tap (source's vmm at its end, and the coming tap on the destination): "
            f"{frames} in {moves} moves; frames the source's vmm left unread: {left}"]


def differ_lines(pass_dir, label):
    pages = sum(int(col(r, 20)) for r in judge_rows(pass_dir) if col(r, 20).isdigit())
    unread = sum(1 for r in judge_rows(pass_dir) if col(r, 20) == "?")
    failures = read(os.path.join(notes(pass_dir, "judge"), "failures"))
    reader = len([line for line in failures.splitlines() if "pages differ" in line])
    disk = [line for line in failures.splitlines() if "does not read back" in line]
    back = re.findall(r"judge-bigdisk's disk read back: (.*)", read(os.path.join(pass_dir, "judge.err")))
    ok = pages == 0 and reader == 0 and not disk and unread == 0
    return [f"  [{label}] differing pages: {pages} DIFFERS lines inside the machines, {reader} move-reader differ WARNs"
            + (f", {unread} kernel logs not read" if unread else "")
            + f"; judge-bigdisk read back: {back[-1] if back else '-'}" + ("" if ok else "  <-- MUST BE ZERO")]


def called_off_lines(pass_dir, label):
    out = []
    bound = 0
    for script, rs, oc, why in (("judge", judge_rows(pass_dir), 3, 22), ("flows", flows_rows(pass_dir), 3, 10),
                                ("pg", pg_rows(pass_dir), 2, 7)):
        for r in rs:
            outcome = col(r, oc)
            if outcome in ("called-off", "round-bound", "lost"):
                name = r[0] if script == "judge" else script
                n = r[1] if script == "judge" else r[0]
                way = col(r, 2) if script != "pg" else col(r, 1)
                out.append(f"  [{label}] {name} move {n} {way}: {outcome}: {col(r, why)}")
                if outcome == "round-bound" or "did not reach" in " ".join(r):
                    bound += 1
    return [f"  [{label}] rounds past their bound: {bound}"] + (out or [f"  [{label}] no move called off"])


def exec_lines(pass_dir, label):
    out = []
    for script in ("judge", "flows"):
        said = re.findall(r"^execs answered .*$", read(os.path.join(pass_dir, script + ".out")), re.M)
        out.append(f"  [{label}] move-{script}: {said[-1] if said else '-'}")
    return out


def stall_lines(pass_dir, label):
    """Every round that stalled and was sent again, with its move and what the move did next: switched (its
    packets went to the other worker) or was called off, and why."""
    names = {}
    for script in ("judge", "flows", "pg"):
        directory = notes(pass_dir, script)
        for file in os.listdir(directory) if os.path.isdir(directory) else []:
            if file.endswith(".id"):
                names[read(os.path.join(directory, file)).strip()] = file[:-3]
    events = []
    for line in read(os.path.join(pass_dir, "still-lines.txt")).splitlines():
        worker, _, text = line.partition("\t")
        ident = re.search(r"\bid=(mch_[0-9a-f]+)", text)
        if not ident:
            continue
        to = re.search(r"\bto=(\S+)", text)
        if "a round of the move stalled" in text:
            kind = "stalled"
        elif "packets go to the worker it moves to" in text:
            kind = "switched"
        elif "the move is called off" in text:
            kind = "called off"
        else:
            continue
        events.append((text.split()[0], ident.group(1), worker, to.group(1) if to else "?", kind, text))
    events.sort()
    out = []
    for n, (at, ident, worker, to, kind, text) in enumerate(events):
        if kind != "stalled":
            continue
        round_ = re.search(r"\bround=(\d+)", text)
        then = next(((k, t) for a, i, w, _, k, t in events[n + 1:] if i == ident and k != "stalled"), None)
        if then is None:
            outcome = "nothing after it in the window"
        elif then[0] == "switched":
            outcome = "then SWITCHED"
        else:
            outcome = "then CALLED OFF: " + re.sub(r".*the move is called off: ", "", then[1]).split(" id=")[0]
        why = re.sub(r".*sent again on fresh ones: ", "", text).split(" id=")[0][:160]
        out.append(f"  [{label}] {at} {names.get(ident, ident)} {worker}>{to} round {round_.group(1) if round_ else '?'} "
                   f"stalled and was sent again ({why}); {outcome}")
    return out or [f"  [{label}] no round stalled"]


def bigdisk_lines(pass_dir, label):
    """judge-bigdisk's disk read back with its writer paused: before its first move, after each move, and every
    chunk after the last."""
    directory = notes(pass_dir, "judge")
    files = sorted((f for f in os.listdir(directory) if f.startswith("bigdisk-verify-")) if os.path.isdir(directory) else [],
                   key=lambda f: os.path.getmtime(os.path.join(directory, f)))
    out = []
    for file in files:
        lines = read(os.path.join(directory, file)).splitlines()
        last = lines[-1] if lines else "{}"
        try:
            said = json.loads(last)
        except ValueError:
            said = {}
        what = file[len("bigdisk-verify-"):-len(".jsonl")].replace("-", " ")
        if said.get("paused") is not True:
            out.append(f"  [{label}] after {what}: WRITER NOT SEEN PAUSED, not read: {last[:200]}")
            continue
        out.append(f"  [{label}] after {what}: {said.get('checked')} chunks read, bad {said.get('bad')}"
                   f" (through the cache only {said.get('bad_through_the_cache_only')}), writer paused at rewrite "
                   f"{said.get('rewrites_when_paused')}" + ("  <-- BAD CHUNKS LISTED IN " + file if said.get("bad") else ""))
    return out or [f"  [{label}] no read-back (a judge before #730, or no judge-bigdisk)"]


def census(pass_dir):
    known = {name: 0 for name, _ in KNOWN}
    other = {}
    directory = os.path.join(pass_dir, "census")
    for file in sorted(os.listdir(directory)) if os.path.isdir(directory) else []:
        source = file[:-4]
        for line in read(os.path.join(directory, file)).splitlines():
            for name, pattern in KNOWN:
                if pattern.search(line):
                    known[name] += 1
                    break
            else:
                level = "ERROR" if " ERROR " in line else "WARN"
                text = re.sub(r"^\S+\s+(ERROR|WARN)\s+", "", line)
                text = re.sub(r"\b(mch|dsk|vol|pnt|net|lyr|prt|hst|img|key)_[0-9a-f.]+", r"\1_X", text)
                text = re.sub(r"\d+", "N", text)[:240]
                entry = other.setdefault((level, source, text), [0, line[:400]])
                entry[0] += 1
    return known, other


def census_lines(pass_dir, label):
    known, other = census(pass_dir)
    began, ended = window(pass_dir)
    out = [f"  [{label}] window {began} to {ended} UTC; known: " + "; ".join(f"{n} x {name}" for name, n in known.items())]
    if not other:
        out.append(f"  [{label}] no other ERROR or WARN")
    for (level, source, _), (count, example) in sorted(other.items(), key=lambda kv: (kv[0][0] != "ERROR", -kv[1][0])):
        out.append(f"  [{label}] {level} {count}x in {source}: {example}")
    return out


def passes(directory):
    return sorted(p for p in os.listdir(directory) if p.startswith("pass-") and os.path.isdir(os.path.join(directory, p)))


def report(directory):
    out = []
    ps = passes(directory)
    out.append(f"move-run report: {directory}")
    out.append("")
    for p in ps:
        pd = os.path.join(directory, p)
        began, ended = window(pd)
        out.append(f"=== {p}: {began} to {ended or '(not over)'} UTC")
        out.append(read(os.path.join(pd, "nodes.txt")).rstrip())
        made = re.findall(r"^machines the judge makes: .*$", read(os.path.join(pd, "judge.out")), re.M)
        out.append(made[-1] if made else "machines the judge makes: (the judge did not say)")
        stopped = read(os.path.join(pd, "stopped")).strip()
        if stopped:
            out.append(f"STOPPED: {stopped}")
        out.append("")
    out.append("=== SUMMARY")
    for p in ps:
        label = p[5:]
        pd = os.path.join(directory, p)
        out.append(f"  [{label}] " + ", ".join(f"{script} {verdict(pd, script)}" for script, _ in SCRIPTS))
    sections = [("held still per machine", held_lines), ("the heavy machine's rounds", heavy_lines),
                ("the rounds' rates per machine", round_rate_lines),
                ("the rounds under each share of the processors", share_lines), ("the path each move took", path_lines), ("the redirect at the hold (judge)", redirect_lines),
                ("the switch's steps", lambda pd, l: step_lines(pd, l, 24, "switch steps")),
                ("the arrival's steps", lambda pd, l: step_lines(pd, l, 25, "arrival steps")),
                ("the disks' three figures", lambda pd, l: step_lines(pd, l, 26, "disks")),
                ("taking the state", state_lines),
                ("connections across the moves", silence_lines), ("taps", tap_lines),
                ("differing pages (must be zero)", differ_lines),
                ("called off", called_off_lines), ("rounds that stalled and were sent again", stall_lines),
                ("judge-bigdisk's disk read back, writer paused", bigdisk_lines),
                ("execs refused as 'no such machine' after a move", exec_lines), ("ERROR and WARN not on the known list", census_lines)]
    compares = [c for c in os.environ.get("RUN_COMPARE", "").split(":") if c]
    compared = {"the rounds' rates per machine", "the rounds under each share of the processors", "the heavy machine's rounds", "the redirect at the hold (judge)", "the switch's steps", "the arrival's steps",
                "the disks' three figures", "taking the state", "held still per machine"}
    for title, lines in sections:
        out.append("")
        out.append(f"-- {title}")
        for p in ps:
            out.extend(lines(os.path.join(directory, p), p[5:]))
        for compare in compares:
            if title in compared and os.path.isdir(compare):
                for p in passes(compare):
                    out.extend(lines(os.path.join(compare, p), "earlier " + os.path.basename(compare.rstrip("/")) + " " + p[5:]))
    for p in ps:
        pd = os.path.join(directory, p)
        for script, program in SCRIPTS:
            out.append("")
            out.append(f"=== {p}: {program}: {verdict(pd, script)}")
            out.append(read(os.path.join(pd, script + ".out")).rstrip() or "(no output)")
    return "\n".join(out) + "\n"


def held(pass_dir):
    stills = still_by_machine(pass_dir)
    for machine, hs in sorted(held_by_machine(pass_dir).items()):
        hs = sorted(hs)
        st = sorted(stills.get(machine, []))
        still = f"{st[0]:.0f}\t{median(st):.0f}\t{st[-1]:.0f}" if st else "-\t-\t-"
        print(f"{machine}\t{len(hs)}\t{hs[0]:.0f}\t{median(hs):.0f}\t{hs[-1]:.0f}\t{still}")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "report":
        sys.stdout.write(report(sys.argv[2]))
    elif len(sys.argv) == 3 and sys.argv[1] == "held":
        held(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "still-approx":
        still_approx(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
