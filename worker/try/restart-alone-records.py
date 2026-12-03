# The cluster's record of some volumes, read from a control node's kept state (the one row of table kept in its
# state.sqlite, a prost State), without touching it: opened read-only, nothing written. One JSON line per volume
# asked for: its chain of layers in order (each "layer:frozen" or "layer:live"), its open, held and left; a
# volume the record does not have is {"volume": NAME, "missing": true}. The first line is {"applied": INDEX}.
# The field numbers are cluster/proto/virtax/cluster/{cluster,storage}.proto's: State.volumes = 15; Volume
# name 1, size 2, chain 3, open 4, held 5, left 6; ChainLayer layer 1, is 2 (0 frozen, 1 live); LiveLeft layer 1,
# end 2, sequence 3.
# usage: python3 - STATE_SQLITE VOLUME... < restart-alone-records.py
import json
import sqlite3
import sys


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        if byte < 0x80:
            return value, at
        shift += 7


def fields(data):
    at = 0
    while at < len(data):
        key, at = varint(data, at)
        number, kind = key >> 3, key & 7
        if kind == 0:
            value, at = varint(data, at)
        elif kind == 1:
            value, at = data[at:at + 8], at + 8
        elif kind == 2:
            length, at = varint(data, at)
            value, at = data[at:at + length], at + length
        elif kind == 5:
            value, at = data[at:at + 4], at + 4
        else:
            raise ValueError(f"wire type {kind} at {at}")
        yield number, value


def volume(data):
    out = {"chain": [], "open": None, "held": None, "left": None}
    for number, value in fields(data):
        if number == 1:
            out["volume"] = value.decode()
        elif number == 2:
            out["size"] = value
        elif number == 3:
            layer, live = "", 0
            for n, v in fields(value):
                if n == 1:
                    layer = v.decode()
                elif n == 2:
                    live = v
            out["chain"].append(f"{layer}:{'live' if live == 1 else 'frozen' if live == 0 else live}")
        elif number == 4:
            out["open"] = value.decode()
        elif number == 5:
            out["held"] = value.decode()
        elif number == 6:
            left = {}
            for n, v in fields(value):
                if n == 1:
                    left["layer"] = v.decode()
                elif n == 2:
                    left["end"] = v
                elif n == 3:
                    left["sequence"] = v
            out["left"] = left
    return out


connection = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
applied, state = connection.execute("SELECT applied, state FROM kept").fetchone()
connection.close()
print(json.dumps({"applied": (json.loads(applied) or {}).get("index")}))
wanted = sys.argv[2:]
found = {}
for number, value in fields(state):
    if number == 15:
        record = volume(value)
        if record.get("volume") in wanted:
            found[record["volume"]] = record
for name in wanted:
    print(json.dumps(found.get(name, {"volume": name, "missing": True}), sort_keys=True))
