"""The big busy disk of worker/try/move-judge: a raw block device, found by its serial (its block name), filled with
chunks of 1 MiB that can be made again from a seed, then rewritten one chunk at a time while the machine moves.

  run SERIAL SEED GIB RATE   fills the first GIB GiB, touches /tmp/judge-disk-filled, then rewrites a chunk chosen
                             at random about RATE MiB a second for good; each chunk's generation is kept in a table
                             after the filled part, written after the chunk, both synced; /tmp/judge-disk-writes
                             counts the rewrites
  check SERIAL SEED GIB SAMPLE   every chunk the table says was rewritten, and SAMPLE others, read back and compared
                             with what their generation makes; prints JSON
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
    while True:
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


def examine(serial, seed, gib, rate):
    chunks = gib * 1024
    path = device(serial)
    direct = os.open(path, os.O_RDONLY | os.O_DIRECT)
    cached = os.open(path, os.O_RDONLY)
    table_bytes = read_direct(direct, 8 * chunks, table_at(chunks))
    table = struct.unpack("<%dQ" % chunks, table_bytes)
    table_cached = os.pread(cached, 8 * chunks, table_at(chunks))
    counts = {}
    for generation in table:
        counts[generation] = counts.get(generation, 0) + 1
    print(json.dumps({"table": {"highest": max(table), "chunks_per_generation": dict(sorted(counts.items())),
                                "cached_differs": table_cached != table_bytes}}), flush=True)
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
    rewrites = best_at
    written = {}
    for k, index in enumerate(picked[:rewrites], start=1):
        written.setdefault(index, []).append(k)
    unlike = [i for i in range(chunks) if len(written.get(i, [])) != table[i]]
    print(json.dumps({"rewrites_the_table_fits": rewrites, "entries_unlike_those_rewrites": len(unlike),
                      "first_unlike": unlike[:50]}), flush=True)

    def when(index, generation):
        ks = written.get(index, [])
        if 1 <= generation <= len(ks):
            k = ks[generation - 1]
            return {"generation": generation, "rewrite": k, "seconds_before_last": round((rewrites - k) / rate, 1)}
        return {"generation": generation, "rewrite": None}

    bad, cached_differ = 0, []
    for index in range(chunks):
        data = read_direct(direct, CHUNK, index * CHUNK)
        through_cache = os.pread(cached, CHUNK, index * CHUNK)
        if through_cache != data:
            cached_differ.append(index)
        entry = table[index]
        if data == chunk(seed, index, entry) or data == chunk(seed, index, entry + 1):
            continue
        bad += 1
        near = list(range(max(0, entry - 3), entry + 4))
        labels = pages_of(seed, index, data, near)
        kinds = {}
        for label in labels:
            kinds[str(label)] = kinds.get(str(label), 0) + 1
        found = labels[0] if len(kinds) == 1 else None
        if found is None or found in ("zeros", "none"):
            lost = []
        elif found < entry:
            lost = [when(index, g) for g in range(found + 1, entry + 1)]
        else:
            lost = [when(index, g) for g in range(entry + 1, found + 1)]
        print(json.dumps({
            "chunk": index, "table_block": index // 512, "entry": entry,
            "entry_the_rewrites_give": len(written.get(index, [])),
            "bytes": found if found is not None else "torn", "pages": kinds,
            "odd_pages": [[p, l] for p, l in enumerate(labels) if str(l) != max(kinds, key=kinds.get)][:64],
            "missing": ("chunk writes" if isinstance(found, int) and found < entry else
                        "table writes" if isinstance(found, int) else "unknown"),
            "lost": lost,
            "cached_differs": through_cache != data,
        }), flush=True)
    print(json.dumps({"chunks": chunks, "bad": bad, "cached_reads_unlike_direct": len(cached_differ),
                      "first_cached_unlike": cached_differ[:50]}), flush=True)


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "run":
        run(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]))
    elif what == "check":
        check(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]))
    elif what == "examine":
        examine(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]))
