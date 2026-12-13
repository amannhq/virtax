# Compares the segment headers the pool holds (virtax-poolread headers, run on a worker) with control's record
# (what cluster/examples/kept_state read from a copy of a control node's keep: its rows in state.rows from rules 5,
# its whole copy in state.sqlite below them; or a copy of state.sqlite itself, opened read-only), both ways, and
# prints one JSON object a line:
# - every place whose header names a layer something in control's record refers to (a volume's chain, an image, a
#   machine's region, a point, a point taken or carried) while control does not hold that place for it: the places a
#   storage server wrote that control has as free, or holds for another layer ("flag"; "suspect" for a log segment
#   of a live layer inside the ordinals control holds for it, with "held_places_of" for its layer). A header of a
#   layer nothing refers to any more is counted: what is left of it waits to be collected, and no reader reaches it;
# - every place control holds or has sealed for a layer whose header is absent or not that layer's at that place:
#   held, or sealed with no header at all, it is a place given to the layer and never written for it, as a grant
#   whose answer was lost, or a give-back the cluster never had: room the pool lost, which no reader is harmed by
#   ("leak"); sealed with another layer's header or another place's, a reader of the layer meets that header and
#   refuses the layer as given twice ("flag"). Judged only against STATE_BEFORE, a copy taken before the headers were
#   read: a place held for the same layer in both copies was granted before the read, and its header is written as
#   it is granted. Without STATE_BEFORE such places are "suspect".
# - two places held or sealed for one layer that both carry its own header for the same kind and ordinal, which a
#   reader of the layer refuses as corrupt: "flag" when one is sealed, "suspect" when both are held (a give-back after
#   a failed take may be on its way).
# The applied index of STATE comes first and the counts last. Nothing is written anywhere but standard output.
# Field numbers are cluster/proto/virtax/cluster/{cluster,storage}.proto's and machine/proto's model.proto: State
# points 5, volumes 15, segments 16, layers 17, taken 18, regions 19, images 22, carried 31 (a map: value 2);
# Volume.chain 3, ChainLayer.layer 1, ChainLayer.is 2; Segment on 1, at 2, free 3, held 4 (by 1, layer 2), sealed 5
# (layer 1); StoredLayer.layer 1; StoredLayerName disk 1, memory 2, state 3; Point.id 1; PointTaken.point 1,
# PointTaken.taken 2; Taken.memory 2; MemoryRegion.layers 3; MachineRegion.layers 4; ImageLayer.layer 3.
# usage: python3 compare.py STATE HEADERS_TSV [STATE_BEFORE]   (each STATE kept_state's OUT, its line in STATE.json,
#   or a copy of state.sqlite)
import json
import sqlite3
import sys
from collections import defaultdict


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


KINDS = {1: "disk", 2: "memory", 3: "state"}


def layer_name(data):
    for number, value in fields(data):
        if number in KINDS:
            return (KINDS[number], value.decode())
    return None


def segment(data):
    out = {"on": "", "at": 0, "use": "free", "by": None, "layer": None}
    for number, value in fields(data):
        if number == 1:
            out["on"] = value.decode()
        elif number == 2:
            out["at"] = value
        elif number == 3:
            out["use"] = "free"
        elif number == 4:
            out["use"] = "held"
            for n, v in fields(value):
                if n == 1:
                    out["by"] = v.decode()
                elif n == 2:
                    out["layer"] = layer_name(v)
        elif number == 5:
            out["use"] = "sealed"
            for n, v in fields(value):
                if n == 1:
                    out["layer"] = layer_name(v)
    return out


def header_class(kind):
    return {"log": "disk", "map": "disk", "checkpoint": "disk", "memory": "memory", "state": "state"}.get(kind)


def kept(path):
    """The position and the whole state of PATH: a copy of state.sqlite (its kept row, below rules 5), or the state
    kept_state wrote from a copy of a keep, with kept_state's line beside it in PATH.json."""
    with open(path, "rb") as file:
        if file.read(16) == b"SQLite format 3\0":
            connection = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
            applied, state = connection.execute("SELECT applied, state FROM kept").fetchone()
            connection.close()
            return (json.loads(applied) or {}).get("index"), state
        file.seek(0)
        state = file.read()
    try:
        with open(f"{path}.json") as said:
            return json.load(said).get("applied"), state
    except FileNotFoundError:
        return None, state


def load(path):
    index, state = kept(path)
    places = {}
    referenced = set()
    live = set()
    for number, value in fields(state):
        if number == 16:
            record = segment(value)
            places[(record["on"], record["at"])] = record
        elif number == 15:
            for n, v in fields(value):
                if n == 3:
                    name, is_live = None, 0
                    for m, w in fields(v):
                        if m == 1:
                            name = w.decode()
                        elif m == 2:
                            is_live = w
                    if name:
                        referenced.add(("disk", name))
                        if is_live == 1:
                            live.add(("disk", name))
        elif number == 22:
            for n, v in fields(value):
                if n == 3:
                    referenced.add(("disk", v.decode()))
        elif number == 19:
            for n, v in fields(value):
                if n == 4:
                    referenced.add(("memory", v.decode()))
        elif number == 18:
            for n, v in fields(value):
                if n == 1:
                    referenced.add(("state", v.decode()))
                elif n == 2:
                    for m, w in fields(v):
                        if m == 2:
                            for k, x in fields(w):
                                if k == 3:
                                    referenced.add(("memory", x.decode()))
        elif number == 5:
            for n, v in fields(value):
                if n == 1:
                    referenced.add(("state", v.decode()))
        elif number == 31:
            for n, v in fields(value):
                if n == 2:
                    referenced.add(("state", v.decode()))
    return index, places, referenced, live


applied, places, referenced, live = load(sys.argv[1])
before = load(sys.argv[3])[1] if len(sys.argv) > 3 else None
print(json.dumps({"applied": applied}))

headers = []
read = {}
with open(sys.argv[2]) as tsv:
    next(tsv)
    for line in tsv:
        pool, at, has, kind, ordinal, size, place, layer, node = line.rstrip("\n").split("\t")
        if has != "segment":
            read[(pool, int(at))] = None
            continue
        header = {"on": pool, "at": int(at), "kind": kind, "ordinal": int(ordinal), "place": int(place),
                  "layer": (header_class(kind), layer), "node": node}
        headers.append(header)
        read[(pool, int(at))] = header

def holds(record, layer):
    return record is not None and record["use"] in ("held", "sealed") and record["layer"] == layer

held_by_layer = defaultdict(list)
for h in headers:
    if holds(places.get((h["on"], h["at"])), h["layer"]):
        held_by_layer[h["layer"]].append(h)

counts = defaultdict(int)
suspected = set()
for h in headers:
    record = places.get((h["on"], h["at"]))
    if holds(record, h["layer"]):
        counts["held for its layer"] += 1
        continue
    if h["place"] != h["at"]:
        counts["header of another place"] += 1
        continue
    if h["layer"] not in referenced:
        counts["header of a layer nothing refers to"] += 1
        continue
    same = [o for o in held_by_layer[h["layer"]] if o["kind"] == h["kind"] and o["ordinal"] == h["ordinal"]]
    if same:
        counts["superseded by a held place of the same kind and ordinal"] += 1
        continue
    use = "missing from control" if record is None else record["use"]
    other = record["layer"] if record is not None and record["use"] in ("held", "sealed") else None
    held_logs = [o["ordinal"] for o in held_by_layer[h["layer"]] if o["kind"] == "log"]
    held_kinds = {o["kind"] for o in held_by_layer[h["layer"]]}
    if other is not None:
        why = f"control holds this place for another layer, {other[0]} {other[1]} ({record['use']}, by {record['by']})"
    elif h["kind"] == "log" and (not held_logs or h["ordinal"] > max(held_logs)):
        why = f"log segment {h['ordinal']} past every log segment control holds for the layer ({max(held_logs) if held_logs else 'none'})"
    elif h["kind"] != "log" and h["kind"] not in held_kinds:
        why = f"a {h['kind']} segment of a layer control holds no {h['kind']} segment for"
    elif h["layer"] in live and h["kind"] == "log" and held_logs and h["ordinal"] >= min(held_logs):
        counts["SUSPECT"] += 1
        suspected.add(h["layer"])
        print(json.dumps({"suspect": "a log segment of a live layer, inside the ordinals control holds for it: "
                          "given back, or a grant lost before later ones; the layer's map tells (see the check below)",
                          "pool": h["on"], "at": h["at"], "ordinal": h["ordinal"], "layer": h["layer"][1],
                          "writer": h["node"], "control": use}, sort_keys=True))
        continue
    else:
        counts["an older segment given back"] += 1
        continue
    counts["FLAGGED"] += 1
    print(json.dumps({"flag": why, "pool": h["on"], "at": h["at"], "kind": h["kind"], "ordinal": h["ordinal"],
                      "layer": h["layer"][1], "writer": h["node"], "control": use}, sort_keys=True))
for layer in sorted(suspected):
    print(json.dumps({"held_places_of": layer[1], "places": sorted(
        [o["on"], o["at"]] for o in held_by_layer[layer])}, sort_keys=True))
for (on, at), record in sorted(places.items()):
    if record["use"] not in ("held", "sealed") or not record["layer"]:
        continue
    if (on, at) not in read:
        counts["held place the reader did not read"] += 1
        continue
    if before is not None:
        earlier = before.get((on, at))
        if earlier is None or earlier["use"] not in ("held", "sealed") or earlier["layer"] != record["layer"]:
            counts["held place granted since the headers were read"] += 1
            continue
    h = read[(on, at)]
    if h is not None and h["layer"] == record["layer"] and h["place"] == at:
        counts["held place written for its layer"] += 1
        continue
    if h is None:
        why = f"control has this place {record['use']} for the layer, and the pool holds no segment header there"
    elif h["place"] != at:
        why = f"control has this place {record['use']} for the layer, and the pool's header there is a copy of the one at {h['place']}"
    else:
        why = (f"control has this place {record['use']} for the layer, and the pool's header there is of another "
               f"layer, {h['layer'][0]} {h['layer'][1]} ({h['kind']} {h['ordinal']}, by {h['node']})")
    refused = record["use"] == "sealed" and h is not None
    if before is None:
        kind = "suspect"
    elif refused:
        kind = "flag"
        why += ": a reader of the layer refuses it as given twice"
    else:
        kind = "leak"
    counts["FLAGGED" if kind == "flag" else "LEAKED" if kind == "leak" else "UNWRITTEN"] += 1
    print(json.dumps({kind: why, "pool": on, "at": at, "layer": record["layer"][1], "kind": record["layer"][0],
                      "control": record["use"], "by": record["by"]}, sort_keys=True))
# Two places held or sealed for one layer that both carry that layer's own header for the same kind and ordinal: a
# reader opening the layer refuses it as corrupt ("two segments are its <kind> segment N"). With a sealed one among
# them the layer is finished and that refusal is for good ("flag"); held only, the layer is live and one of them may
# be on its way back to the pool after a take that failed, but the layer's next open refuses it unless one is given
# back first ("suspect"). Judged, as above, only on places held for the same layer in both copies.
owned = defaultdict(list)
for (on, at), record in sorted(places.items()):
    if record["use"] not in ("held", "sealed") or not record["layer"]:
        continue
    if before is not None:
        earlier = before.get((on, at))
        if earlier is None or earlier["use"] not in ("held", "sealed") or earlier["layer"] != record["layer"]:
            continue
    h = read.get((on, at))
    if h is not None and h["layer"] == record["layer"] and h["place"] == at:
        owned[(record["layer"], h["kind"], h["ordinal"])].append((on, at, record["use"]))
for (layer, kind, ordinal), twice in sorted(owned.items()):
    if len(twice) < 2:
        continue
    sealed = any(use == "sealed" for _, _, use in twice)
    word = "flag" if sealed and before is not None else "suspect"
    counts["TWICE"] += 1
    print(json.dumps({word: f"{len(twice)} places of the layer carry its own {kind} segment {ordinal}: a reader "
                            "opening the layer refuses it as corrupt" + ("" if sealed else
                            ", unless one is given back before its next open"),
                      "layer": layer[1], "kind": layer[0], "places": [[on, at, use] for on, at, use in twice]},
                     sort_keys=True))
print(json.dumps({"headers": len(headers), **counts}, sort_keys=True))
