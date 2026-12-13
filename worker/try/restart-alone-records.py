# The cluster's record of some volumes, as the control node running on this host answers it (virtax-control
# layers DISK, the Volumes call, read-only): never read from the node's kept state, which from rules 5 is kept
# row by row in its store and of which state.sqlite holds only the whole copy written at the raise. One JSON line
# per volume asked for: its chain of layers in order (each "layer:frozen" or "layer:live"), its open and held; a
# volume the control node does not have is {"volume": NAME, "missing": true}. The first line names the control
# program asked. RECORDS_CONTROL, when set, is the command asked instead (a test's stand-in), given the same words.
# usage: python3 - VOLUME... < restart-alone-records.py
import json
import os
import shlex
import subprocess
import sys


# Where rollout starts control, for a process this user may not look into.
STARTED_IN = "/var/tmp/virtax-control"


def running_control():
    """The command line that asks the control node running here: its program and its --config, from /proc."""
    for pid in sorted((p for p in os.listdir("/proc") if p.isdigit()), key=int):
        try:
            with open(f"/proc/{pid}/comm") as comm:
                if comm.read().strip() != "virtax-control":
                    continue
            with open(f"/proc/{pid}/cmdline", "rb") as cmdline:
                words = [w.decode() for w in cmdline.read().split(b"\0") if w]
        except OSError:
            continue
        try:
            program = os.readlink(f"/proc/{pid}/exe")
            cwd = os.readlink(f"/proc/{pid}/cwd")
        except OSError:
            program, cwd = os.path.join(STARTED_IN, words[0]), STARTED_IN
        config = next((words[i + 1] for i, w in enumerate(words[:-1]) if w == "--config"), None)
        if config is None:
            config = next((w.split("=", 1)[1] for w in words if w.startswith("--config=")), None)
        if config is None:
            continue
        return [program.removesuffix(" (deleted)"), "--config", os.path.join(cwd, config)]
    sys.exit("no virtax-control runs on this host with a --config")


def volume(name, shown):
    """The record of NAME from what `layers NAME` printed."""
    out = {"volume": name, "chain": [], "open": None, "held": None}
    in_layers = False
    for line in shown.splitlines():
        words = line.split("\t")
        if in_layers and len(words) >= 2:
            out["chain"].append(f"{words[0]}:{words[1]}")
        elif words[0] == "OPEN":
            out["open"] = None if words[1] == "-" else words[1]
        elif words[0] == "HELD":
            out["held"] = None if words[1] == "-" else words[1]
        elif words[0] == "LAYER":
            in_layers = True
    return out


asking = shlex.split(os.environ["RECORDS_CONTROL"]) if os.environ.get("RECORDS_CONTROL") else running_control()
print(json.dumps({"asked": asking[0]}))
for name in sys.argv[1:]:
    done = subprocess.run(asking + ["layers", name], capture_output=True, text=True, timeout=60)
    if done.returncode != 0:
        if "no disk" in done.stderr:
            print(json.dumps({"volume": name, "missing": True}, sort_keys=True))
            continue
        sys.exit(f"virtax-control layers {name} failed: {done.stderr.strip()[-300:]}")
    print(json.dumps(volume(name, done.stdout), sort_keys=True))
