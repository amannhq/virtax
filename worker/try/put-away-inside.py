"""The memory writer inside the machines of worker/try/put-away.

It fills MEM_MB of its own memory with a pattern, one record per page that names the page and its generation, then
goes on rewriting DIRTY_PCT percent of the pages each pass, and keeps for every page the generation it wrote last.
It is told what to do through /putaway.cmd and says where it is in /putaway.state, one line of key=value:
  pause    stop writing; state says paused=1 once no page is being written
  resume   go on writing
  verify   (paused) read every page back against what was written last; state says verified=N bad=M, and verifies
           (how many read-backs have ended) one up once it has: verified and bad left from a read-back before are
           not this one's, so a caller waits for verifies to pass what it was when it asked
  mark     count written pages from zero again (after a freeze: what the machine's own layer holds since)
State: filled=0|1 pages=N written_bytes=B since_mark_bytes=B rate_bytes=B/s paused=0|1 verified=N bad=M verifies=V gen=G
A page that is not what was written last is also said in the kernel's log as "putaway: DIFFERS ..." (at most 100).
"""
import mmap
import os
import struct
import time

MAGIC = 0x3130305941575056  # "VPWAY001"
SEED = int(os.environ.get("SEED", "7"))
MEM_MB = int(os.environ.get("MEM_MB", "1024"))
DIRTY_PCT = float(os.environ.get("DIRTY_PCT", "2"))
PAGE = 4096
UNIT = struct.Struct("<QQQQ")
PAGES = MEM_MB * 256
CMD = os.environ.get("PUTAWAY_DIR", "") + "/putaway.cmd"
STATE = os.environ.get("PUTAWAY_DIR", "") + "/putaway.state"


def kmsg(text):
    try:
        with open("/dev/kmsg", "w") as k:
            k.write("<3>putaway: %s\n" % text)
    except OSError:
        pass


def record(index, gen):
    return UNIT.pack(MAGIC, SEED, index, gen) * (PAGE // UNIT.size)


region = mmap.mmap(-1, PAGES * PAGE, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
gens = bytearray(PAGES * 4)
state = {"filled": 0, "pages": PAGES, "written_bytes": 0, "since_mark_bytes": 0, "rate_bytes": 0,
         "paused": 0, "verified": 0, "bad": 0, "verifies": 0, "gen": 0}
reported = [0]
dirty = bytearray(PAGES)


def say():
    tmp = STATE + ".tmp"
    with open(tmp, "w") as f:
        f.write(" ".join("%s=%s" % kv for kv in state.items()) + "\n")
    os.replace(tmp, tmp[: -len(".tmp")])


def gen_of(i):
    return struct.unpack_from("<I", gens, i * 4)[0]


def write(i, gen):
    region[i * PAGE:(i + 1) * PAGE] = record(i, gen)
    struct.pack_into("<I", gens, i * 4, gen)
    state["written_bytes"] += PAGE
    if not dirty[i]:
        dirty[i] = 1
        state["since_mark_bytes"] += PAGE


def verify():
    bad = 0
    for i in range(PAGES):
        want = record(i, gen_of(i))
        if region[i * PAGE:(i + 1) * PAGE] != want:
            bad += 1
            if reported[0] < 100:
                reported[0] += 1
                got = UNIT.unpack_from(region, i * PAGE)
                kmsg("DIFFERS page=%d wanted gen=%d found magic=%#x seed=%d index=%d gen=%d" % (
                    i, gen_of(i), got[0], got[1], got[2], got[3]))
    state["verified"] = PAGES
    state["bad"] = bad
    state["verifies"] += 1


def command():
    try:
        with open(CMD) as f:
            said = f.read().strip()
        os.remove(CMD)
    except OSError:
        return None
    return said


def main():
    began = time.time()
    for i in range(PAGES):
        write(i, 0)
        if i % 65536 == 0:
            say()
    state["filled"] = 1
    state["rate_bytes"] = int(state["written_bytes"] / max(0.001, time.time() - began))
    say()
    gen = 0
    step = max(1, int(100 / max(DIRTY_PCT, 0.001)))
    while True:
        said = command()
        if said == "pause":
            state["paused"] = 1
        elif said == "resume":
            state["paused"] = 0
        elif said == "verify":
            state["paused"] = 1
            state["verified"] = 0
            state["bad"] = 0
            say()
            verify()
        elif said == "mark":
            dirty[:] = bytes(PAGES)
            state["since_mark_bytes"] = 0
        if state["paused"]:
            say()
            time.sleep(0.1)
            continue
        gen += 1
        state["gen"] = gen
        began = time.time()
        written = state["written_bytes"]
        for i in range(gen % step, PAGES, step):
            write(i, gen)
        state["rate_bytes"] = int((state["written_bytes"] - written) / max(0.001, time.time() - began))
        say()
        time.sleep(0.2)


if __name__ == "__main__":
    main()
