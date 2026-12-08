import mmap, os, struct, sys, time, threading, socket

MAGIC = 0x3130305441505856  # "VXPAT001"
SEED = int(os.environ.get("SEED", "7"))
CPU_PAGES = int(os.environ.get("CPU_PAGES", "16384"))
DISK = os.environ.get("DISK", "") == "1"
NET = os.environ.get("NET", "") == "1"
KINDS = {1: "cpu", 2: "disk", 3: "net"}
PROCS = int(os.environ.get("PROCS", "1"))
DIRTY_MB = int(os.environ.get("DIRTY_MB", "0"))
DIRTY_RATE = int(os.environ.get("DIRTY_RATE", "1500"))
WHO = "w0"
PAGE = 4096
UNIT = struct.Struct("<QQQQQQQQ")  # magic seed index gen t_ns kind 0 0 -> 64 bytes
REPORTS = [0]
LOCK = threading.Lock()


def kmsg(level, text):
    try:
        with open("/dev/kmsg", "w") as k:
            k.write("<%d>vxpat: %s\n" % (level, text))
    except OSError:
        pass
    print(text, flush=True)


def physical(addr):
    try:
        with open("/proc/self/pagemap", "rb") as p:
            p.seek((addr // PAGE) * 8)
            entry = struct.unpack("<Q", p.read(8))[0]
        if entry >> 63:
            return (entry & ((1 << 55) - 1)) * PAGE
    except OSError:
        pass
    return -1


def record(index, gen, kind, seed, now=None):
    now = time.time_ns() if now is None else now
    return UNIT.pack(MAGIC, seed, index, gen, now, kind, 0, 0) * (PAGE // UNIT.size)


def clock(t_ns):
    return "%s.%09d" % (time.strftime("%H:%M:%S", time.gmtime(t_ns // 10**9)), t_ns % 10**9)


def describe(page):
    magic, seed, index, gen, t_ns, kind, _, _ = UNIT.unpack_from(page, 0)
    whole = bytes(page) == bytes(page[: UNIT.size]) * (PAGE // UNIT.size)
    if not any(page):
        return "a page of zeros"
    if magic != MAGIC:
        return "not a pattern page (first bytes %s)" % bytes(page[:16]).hex()
    return "%s page index=%d gen=%d seed=%d written=%s.%09d%s" % (
        KINDS.get(kind, kind), index, gen, seed,
        time.strftime("%H:%M:%S", time.gmtime(t_ns // 10**9)), t_ns % 10**9,
        "" if whole else " TORN")


def bad(kind, region, base, slot, want, page):
    with LOCK:
        REPORTS[0] += 1
        n = REPORTS[0]
    if n <= 200:
        kmsg(3, "DIFFERS %s who=%s slot=%d gpa=%#x wanted %s found %s" % (
            kind, WHO, slot, physical(base + slot * PAGE), want, describe(page)))


def cpu_writer():
    region = mmap.mmap(-1, CPU_PAGES * PAGE, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
    base = memoryview(region)
    import ctypes
    addr = ctypes.addressof(ctypes.c_char.from_buffer(region))
    import array
    written = array.array("q", [0]) * CPU_PAGES
    for i in range(CPU_PAGES):
        now = time.time_ns()
        region[i * PAGE:(i + 1) * PAGE] = record(i, 0, 1, SEED, now)
        written[i] = now
    gen = 1
    checked = 0
    while True:
        for i in range(CPU_PAGES):
            page = base[i * PAGE:(i + 1) * PAGE]
            magic, seed, index, g, t_ns, kind, _, _ = UNIT.unpack_from(page, 0)
            if not (magic == MAGIC and seed == SEED and index == i and g == gen - 1 and kind == 1
                    and bytes(page) == bytes(page[: UNIT.size]) * (PAGE // UNIT.size)):
                bad("cpu", region, addr, i, "cpu page index=%d gen=%d written=%s" % (
                    i, gen - 1, clock(written[i])), page)
            now = time.time_ns()
            region[i * PAGE:(i + 1) * PAGE] = record(i, gen, 1, SEED, now)
            written[i] = now
            checked += 1
        STATS["cpu"] = gen
        gen += 1
        time.sleep(0.05)


def disk_reader():
    blocks = 4096
    path = os.environ.get("DISKFILE", "/vxpat.disk")
    def ours():
        try:
            with open(path, "rb") as f:
                head = f.read(UNIT.size)
            return len(head) == UNIT.size and UNIT.unpack(head)[1] == SEED + 1
        except OSError:
            return False
    # EXPECT_DISK=1 (a machine booted from a copy of a pattern disk): the file must be there, whole and ours; it is
    # never written again, so a copy that lost it, or its head, says DIFFERS and reads nothing.
    if os.environ.get("EXPECT_DISK", "") == "1":
        size = os.path.getsize(path) if os.path.exists(path) else -1
        if size != blocks * PAGE or not ours():
            with open(path, "rb") if size >= 0 else open(os.devnull, "rb") as f:
                head = bytearray(f.read(PAGE).ljust(PAGE, b"\0"))
            with LOCK:
                REPORTS[0] += 1
            kmsg(3, "DIFFERS disk who=%s file %s %s, wanted %d bytes of seed %d: %s" % (
                WHO, path, "is missing" if size < 0 else "has %d bytes" % size, blocks * PAGE, SEED + 1,
                "nothing" if size < 0 else "first block " + describe(head)))
            return
    elif not os.path.exists(path) or os.path.getsize(path) != blocks * PAGE or not ours():
        with open(path, "wb") as f:
            for b in range(blocks):
                f.write(record(b, b, 2, SEED + 1))
            f.flush()
            os.fsync(f.fileno())
    fd = os.open(path, os.O_RDONLY | os.O_DIRECT)
    slots = 256
    buf = mmap.mmap(-1, slots * PAGE, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
    view = memoryview(buf)
    import ctypes
    addr = ctypes.addressof(ctypes.c_char.from_buffer(buf))
    cycle = 0
    while True:
        for j in range(slots):
            page = view[j * PAGE:(j + 1) * PAGE]
            if cycle > 0:
                want = ((cycle - 1) * slots + j) % blocks
                magic, seed, index, g, t_ns, kind, _, _ = UNIT.unpack_from(page, 0)
                if not (magic == MAGIC and seed == SEED + 1 and index == want and kind == 2
                        and bytes(page) == bytes(page[: UNIT.size]) * (PAGE // UNIT.size)):
                    bad("disk", buf, addr, j, "disk block %d (cycle %d)" % (want, cycle - 1), page)
            block = (cycle * slots + j) % blocks
            os.preadv(fd, [page], block * PAGE)
        STATS["disk"] = cycle
        cycle += 1


def net_receiver():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 8 << 20)
    s.bind(("0.0.0.0", 9999))
    last = -1
    while True:
        data = s.recv(2048)
        if len(data) < 16:
            continue
        seq, seed = struct.unpack_from("<QQ", data, 0)
        unit = data[:16]
        if seed != SEED + 2 or data != unit * (len(data) // 16):
            with LOCK:
                REPORTS[0] += 1
                n = REPORTS[0]
            if n <= 200:
                kmsg(3, "DIFFERS net packet len=%d seq=%d seed=%d after seq %d: %s" % (
                    len(data), seq, seed, last, data[:48].hex()))
        last = seq
        STATS["net"] = STATS.get("net", 0) + 1


def sender(target):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    seq = 0
    while True:
        payload = struct.pack("<QQ", seq, SEED + 2) * 87
        try:
            s.sendto(payload, (target, 9999))
        except OSError:
            time.sleep(0.01)
        seq += 1
        if seq % 64 == 0:
            time.sleep(0.002)


def dirtier():
    size = DIRTY_MB << 20
    region = mmap.mmap(-1, size, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS)
    chunk = 32 << 20
    bufs = [b"\x5a" * chunk, b"\xa5" * chunk]
    done, start, turn, told = 0, time.time(), 0, time.time()
    while True:
        for off in range(0, size, chunk):
            n = min(chunk, size - off)
            region[off:off + n] = bufs[turn & 1][:n]
            done += n
            ahead = done / (DIRTY_RATE << 20) - (time.time() - start)
            if ahead > 0:
                time.sleep(ahead)
            if time.time() - told >= 5:
                told = time.time()
                kmsg(6, "dirtier %d MB/s over %d MB" % (done / (1 << 20) / (told - start), DIRTY_MB))
        turn += 1


STATS = {}
if PROCS > 1 or DIRTY_MB:
    for k in range(1, PROCS):
        if os.fork() == 0:
            SEED += 1000 * k
            WHO = "w%d" % k
            DISK = NET = False
            break
    else:
        if DIRTY_MB and os.fork() == 0:
            dirtier()
            os._exit(0)
if os.environ.get("SEND"):
    sender(os.environ["SEND"])
threads = [threading.Thread(target=cpu_writer, daemon=True)]
if DISK:
    threads.append(threading.Thread(target=disk_reader, daemon=True))
if NET:
    threads.append(threading.Thread(target=net_receiver, daemon=True))
for t in threads:
    t.start()
# Random at each start and held only in memory (this process and the kernel's log): a machine carried on keeps it,
# one booted afresh has another.
TOKEN = os.urandom(8).hex()
kmsg(5, "started who=%s seed=%d cpu_pages=%d disk=%s net=%s token=%s" % (WHO, SEED, CPU_PAGES, DISK, NET, TOKEN))
while True:
    time.sleep(5)
    kmsg(6, "alive who=%s %s reports=%d token=%s" % (WHO, " ".join("%s=%s" % kv for kv in sorted(STATS.items())), REPORTS[0], TOKEN))
