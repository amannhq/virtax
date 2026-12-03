"""The big busy disk of worker/try/move-judge: a raw block device, found by its serial (its block name), filled with
chunks of 1 MiB that can be made again from a seed, then rewritten one chunk at a time while the machine moves.

  run SERIAL SEED GIB RATE   fills the first GIB GiB, touches /tmp/judge-disk-filled, then rewrites a chunk chosen
                             at random about RATE MiB a second for good; each chunk's generation is kept in a table
                             after the filled part, written after the chunk, both synced; /tmp/judge-disk-writes
                             counts the rewrites
  check SERIAL SEED GIB SAMPLE   every chunk the table says was rewritten, and SAMPLE others, read back and compared
                             with what their generation makes; prints JSON
A chunk is the generation the table holds, or one newer: the chunk is written and synced before its table entry.
"""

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


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "run":
        run(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]))
    elif what == "check":
        check(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]))
