"""The big busy disk of worker/try/move-judge: a raw block device, found by its serial (its block name), filled with
chunks of 1 MiB that can be made again from a seed, then rewritten one chunk at a time while the machine moves.

  run SERIAL SEED GIB RATE   fills the first GIB GiB, touches /tmp/judge-disk-filled, then rewrites a chunk chosen
                             at random about RATE MiB a second for good; each chunk's generation is kept in a table
                             after the filled part, written after the chunk, both synced; /tmp/judge-disk-writes
                             counts the rewrites
  check SERIAL SEED GIB SAMPLE   every chunk the table says was rewritten, and SAMPLE others, read back and compared
                             with what their generation makes; prints JSON
  verify SERIAL SEED GIB RATE [all]   pauses the writer (it stops between two whole rewrites while /tmp/judge-disk-pause
                             is there, and says so in /tmp/judge-disk-paused with its count: a signal would not do,
                             as a machine's main command is its PID 1 and ignores SIGSTOP) and reads the pause: the
                             count said and unchanged 0.2 s later (else exits 3; the writer's state is printed, not
                             judged), then
                             checks every chunk whose table entry changed since the verify before the last one (a
                             move's loss may lie in the writes just before it), 512 others drawn afresh (the first
                             time: every rewritten chunk; with all: every chunk), and a table entry that went backwards, read
                             with O_DIRECT and through the cache, a line per bad chunk as examine prints it; lets the
                             writer go on; its last line says what it checked
  examine SERIAL SEED GIB RATE   writes nothing: the table and EVERY chunk, each read twice, with
                             O_DIRECT and through the page cache. Prints the table's highest generation and its
                             entries per generation; the rewrite count the table fits (the writer's chunk picker is
                             Random(SEED), so rewrite k's chunk is known); then one JSON line per bad chunk: its table
                             entry, the generation its bytes are (whole, or per 4 KiB page when torn; zeros; or no
                             generation of it), every rewrite whose write is missing with its number and how long
                             before the writer's last rewrite it was (at RATE rewrites a second), and whether the
                             cached read differs from the direct one; then a summary line
A chunk is the generation the table holds, or one newer: the chunk is written and synced before its table entry.
"""

import mmap

import json
import os
import random
import struct
import sys
import time

CHUNK = 1 << 20
PAUSE = "/tmp/judge-disk-pause"
PAUSED = "/tmp/judge-disk-paused"


def device(serial):
    if serial.startswith("/"):
        return serial
    for name in sorted(os.listdir("/sys/block")):
        try:
            if open("/sys/block/%s/serial" % name).read().strip() == serial:
                return "/dev/" + name
        except OSError:
            continue
    raise SystemExit("no block has the serial %s" % serial)


def chunk(seed, index, generation):
    return random.Random(seed * 1_000_003 + index * 1_009 + generation * 7_919_993).randbytes(CHUNK)


def table_at(chunks):
    return chunks * CHUNK


def run(serial, seed, gib, rate):
    chunks = gib * 1024
    fd = os.open(device(serial), os.O_RDWR)
    for index in range(chunks):
        os.pwrite(fd, chunk(seed, index, 0), index * CHUNK)
        if index % 256 == 255:
            os.fsync(fd)
    os.pwrite(fd, bytes(8 * chunks), table_at(chunks))
    os.fsync(fd)
    open("/tmp/judge-disk-filled", "w").write("1")
    generations = [0] * chunks
    writes = 0
    picker = random.Random(seed)
    began = time.time()
    for stale in (PAUSE, PAUSED):
        if os.path.exists(stale):
            os.remove(stale)
    while True:
        if os.path.exists(PAUSE):
            with open(PAUSED + ".new", "w") as out:
                out.write(str(writes))
            os.replace(PAUSED + ".new", PAUSED)
            while os.path.exists(PAUSE):
                time.sleep(0.02)
            os.remove(PAUSED)
            began = time.time() - writes / rate
        index = picker.randrange(chunks)
        generations[index] += 1
        os.pwrite(fd, chunk(seed, index, generations[index]), index * CHUNK)
        os.fsync(fd)
        os.pwrite(fd, struct.pack("<Q", generations[index]), table_at(chunks) + 8 * index)
        os.fsync(fd)
        writes += 1
        if writes % 16 == 0:
            with open("/tmp/judge-disk-writes.new", "w") as out:
                out.write(str(writes))
            os.replace("/tmp/judge-disk-writes.new", "/tmp/judge-disk-writes")
        ahead = writes / rate - (time.time() - began)
        if ahead > 0:
            time.sleep(ahead)


def check(serial, seed, gib, sample):
    chunks = gib * 1024
    fd = os.open(device(serial), os.O_RDONLY)
    table = os.pread(fd, 8 * chunks, table_at(chunks))
    generations = struct.unpack("<%dQ" % chunks, table)
    rewritten = [index for index in range(chunks) if generations[index]]
    others = random.Random(seed + 1).sample([index for index in range(chunks) if not generations[index]], min(sample, chunks - len(rewritten)))
    bad, first = 0, -1
    for index in rewritten + others:
        found = os.pread(fd, CHUNK, index * CHUNK)
        generation = generations[index]
        if found != chunk(seed, index, generation) and found != chunk(seed, index, generation + 1):
            bad += 1
            first = index if first < 0 else first
    print(json.dumps({"rewritten": len(rewritten), "sampled": len(others), "bad": bad, "first_bad": first}))


PAGE = 4096
VERIFIED = "/tmp/judge-disk-verified"
SAMPLE = 512


def read_direct(fd, length, offset):
    buffer = mmap.mmap(-1, length)
    done = os.preadv(fd, [buffer], offset)
    data = bytes(buffer[:done])
    buffer.close()
    return data


def pages_of(seed, index, data, candidates):
    wholes = {g: chunk(seed, index, g) for g in candidates}
    labels = []
    for page in range(len(data) // PAGE):
        part = data[page * PAGE:(page + 1) * PAGE]
        match = [g for g, whole in wholes.items() if whole[page * PAGE:(page + 1) * PAGE] == part]
        labels.append(match[0] if match else ("zeros" if part == bytes(PAGE) else "none"))
    return labels


def replay(seed, chunks, table):
    """The writer's rewrites replayed (its chunk picker is Random(seed)): the count W whose generations match the
    table best, each chunk's rewrite numbers up to W, and the chunks whose entry is unlike that replay."""
    picker = random.Random(seed)
    generations = [0] * chunks
    matching = sum(1 for generation in table if generation == 0)
    best, best_at, picked = matching, 0, []
    for k in range(1, sum(table) + 50_000):
        index = picker.randrange(chunks)
        picked.append(index)
        matching -= generations[index] == table[index]
        generations[index] += 1
        matching += generations[index] == table[index]
        if matching > best:
            best, best_at = matching, k
    written = {}
    for k, index in enumerate(picked[:best_at], start=1):
        written.setdefault(index, []).append(k)
    unlike = [i for i in range(chunks) if len(written.get(i, [])) != table[i]]
    return best_at, written, unlike


def describe(seed, index, entry, data, written, rewrites, rate):
    """One bad chunk: what its bytes are, what is missing, and when each lost write was made."""

    def when(generation):
        ks = written.get(index, [])
        if 1 <= generation <= len(ks):
            k = ks[generation - 1]
            return {"generation": generation, "rewrite": k, "seconds_before_last": round((rewrites - k) / rate, 1)}
        return {"generation": generation, "rewrite": None}

    labels = pages_of(seed, index, data, list(range(max(0, entry - 3), entry + 4)))
    kinds = {}
    for label in labels:
        kinds[str(label)] = kinds.get(str(label), 0) + 1
    found = labels[0] if len(kinds) == 1 else None
    if isinstance(found, int) and found < entry:
        missing, lost = "chunk writes", [when(g) for g in range(found + 1, entry + 1)]
    elif isinstance(found, int):
        missing, lost = "table writes", [when(g) for g in range(entry + 1, found + 1)]
    else:
        missing, lost = "unknown", []
    most = max(kinds, key=kinds.get)
    return {"chunk": index, "table_block": index // 512, "entry": entry,
            "entry_the_rewrites_give": len(written.get(index, [])),
            "bytes": found if found is not None else "torn", "pages": kinds,
            "odd_pages": [[p, l] for p, l in enumerate(labels) if str(l) != most][:64],
            "missing": missing, "lost": lost}


def read_table(direct, cached, chunks):
    table_bytes = read_direct(direct, 8 * chunks, table_at(chunks))
    return struct.unpack("<%dQ" % chunks, table_bytes), os.pread(cached, 8 * chunks, table_at(chunks)) != table_bytes


def check_chunks(seed, chunks, table, indices, direct, cached, rate):
    """Reads each of indices with O_DIRECT and through the cache; prints a line for every bad one; returns the
    counts (bad, bad through the cache alone, cached reads unlike direct ones)."""
    rewrites, written, _ = replay(seed, chunks, table)
    bad = cached_bad = unlike = 0
    for index in indices:
        data = read_direct(direct, CHUNK, index * CHUNK)
        through_cache = os.pread(cached, CHUNK, index * CHUNK)
        entry = table[index]
        good = (chunk(seed, index, entry), chunk(seed, index, entry + 1))
        unlike += through_cache != data
        if data not in good:
            bad += 1
            line = describe(seed, index, entry, data, written, rewrites, rate)
            line["read"] = "direct"
            line["cached_differs"] = through_cache != data
            print(json.dumps(line), flush=True)
        elif through_cache not in good:
            cached_bad += 1
            line = describe(seed, index, entry, through_cache, written, rewrites, rate)
            line["read"] = "cached only"
            print(json.dumps(line), flush=True)
    return bad, cached_bad, unlike


def examine(serial, seed, gib, rate):
    chunks = gib * 1024
    path = device(serial)
    direct = os.open(path, os.O_RDONLY | os.O_DIRECT)
    cached = os.open(path, os.O_RDONLY)
    table, table_cached_differs = read_table(direct, cached, chunks)
    counts = {}
    for generation in table:
        counts[generation] = counts.get(generation, 0) + 1
    print(json.dumps({"table": {"highest": max(table), "chunks_per_generation": dict(sorted(counts.items())),
                                "cached_differs": table_cached_differs}}), flush=True)
    rewrites, _, unlike = replay(seed, chunks, table)
    print(json.dumps({"rewrites_the_table_fits": rewrites, "entries_unlike_those_rewrites": len(unlike),
                      "first_unlike": unlike[:50]}), flush=True)
    bad, cached_bad, cached_unlike = check_chunks(seed, chunks, table, range(chunks), direct, cached, rate)
    print(json.dumps({"chunks": chunks, "bad": bad, "bad_through_the_cache_only": cached_bad,
                      "cached_reads_unlike_direct": cached_unlike}), flush=True)


def writer():
    """The pid of the writer (this program's run), found in /proc, or None."""
    for entry in os.listdir("/proc"):
        if not entry.isdigit() or int(entry) == os.getpid():
            continue
        try:
            argv = open("/proc/%s/cmdline" % entry, "rb").read().split(b"\0")
        except OSError:
            continue
        if b"run" in argv and any(b"judge-disk-writes" in arg for arg in argv):
            return int(entry)
    return None


def state_of(pid):
    try:
        return open("/proc/%d/stat" % pid).read().rsplit(")", 1)[1].split()[0]
    except OSError:
        return None


def paused_count():
    try:
        return int(open(PAUSED).read())
    except (OSError, ValueError):
        return None


def verify(serial, seed, gib, rate, everything):
    """With the writer paused and seen paused: every chunk whose entry changed since the last verify (all of
    them with everything, or the first time: every rewritten chunk), read with O_DIRECT and through the cache.
    The writer goes on after. The last line says what was checked and whether the writer stayed paused throughout."""
    chunks = gib * 1024
    pid = writer()
    if pid is None:
        print(json.dumps({"writer": None, "paused": False, "checked": 0, "bad": 0}))
        sys.exit(3)
    open(PAUSE, "w").close()
    try:
        count = None
        for _ in range(500):
            count = paused_count()
            if count is not None:
                break
            time.sleep(0.02)
        time.sleep(0.2)
        # The count is the proof: the writer looks for the pause only between two whole rewrites, says its count
        # once it has stopped, and writes nothing while the pause is there. Its state is said, never judged: a
        # paused writer polls every 20 ms, and a sample that catches it awake, or waiting for its vCPU, reads R.
        if count is None or paused_count() != count:
            print(json.dumps({"writer": pid, "paused": False, "acknowledged": count, "state": state_of(pid),
                              "checked": 0, "bad": 0}))
            sys.exit(3)
        path = device(serial)
        direct = os.open(path, os.O_RDONLY | os.O_DIRECT)
        cached = os.open(path, os.O_RDONLY)
        table, table_cached_differs = read_table(direct, cached, chunks)
        snapshots = []
        for name in (VERIFIED, VERIFIED + ".older"):
            try:
                snapshots.append(struct.unpack("<%dQ" % chunks, open(name, "rb").read()))
            except (OSError, struct.error):
                pass
        before = snapshots[0] if snapshots else None
        if everything:
            indices = list(range(chunks))
        elif not snapshots:
            indices = [i for i in range(chunks) if table[i]]
        else:
            since = snapshots[-1]
            changed = [i for i in range(chunks) if table[i] != since[i]]
            rest = sorted(set(range(chunks)) - set(changed))
            indices = sorted(changed + random.Random(time.time_ns()).sample(rest, min(SAMPLE, len(rest))))
        backwards = [] if before is None else [i for i in range(chunks) if table[i] < before[i]]
        for index in backwards:
            print(json.dumps({"chunk": index, "entry": table[index], "entry_at_the_last_verify": before[index],
                              "missing": "the table went backwards"}), flush=True)
        bad, cached_bad, cached_unlike = check_chunks(seed, chunks, table, indices, direct, cached, rate)
        if os.path.exists(VERIFIED):
            os.replace(VERIFIED, VERIFIED + ".older")
        with open(VERIFIED + ".new", "wb") as out:
            out.write(struct.pack("<%dQ" % chunks, *table))
        os.replace(VERIFIED + ".new", VERIFIED)
        still = paused_count() == count
        print(json.dumps({"writer": pid, "paused": still, "rewrites_when_paused": count, "state": state_of(pid),
                          "checked": len(indices), "bad": bad + len(backwards),
                          "bad_through_the_cache_only": cached_bad, "cached_reads_unlike_direct": cached_unlike,
                          "table_cached_differs": table_cached_differs, "highest": max(table)}), flush=True)
    finally:
        os.remove(PAUSE)


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "run":
        run(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]))
    elif what == "check":
        check(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]))
    elif what == "verify":
        verify(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]), sys.argv[6:] == ["all"])
    elif what == "examine":
        examine(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]))
