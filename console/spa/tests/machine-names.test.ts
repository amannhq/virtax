import { describe, expect, test } from "bun:test";
import type { Placed } from "../src/api/types/cluster";
import type { Event } from "../src/api/types/control";
import type { Host } from "../src/api/types/names";
import type { MachineId } from "../src/api/types/machine";
import { fail, type Failure } from "../src/kit/failure";
import { machineNames, type NameSource } from "../src/console/ingress/machine-name";
import { pointsAt } from "../src/console/ingress/hosts";

const placed = (id: MachineId, name: string) => ({ id, name }) as Placed;
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

function cluster(machines: Placed[]) {
  const heard = new Set<(event: Event) => void>();
  const reconnects = new Set<() => void>();
  const asked = { lists: 0, gets: [] as MachineId[] };
  const source: NameSource = {
    list: async () => {
      asked.lists += 1;
      return { machines: [...machines] };
    },
    get: async (id): Promise<Placed | Failure> => {
      asked.gets.push(id);
      return machines.find((one) => one.id === id) ?? fail("missing", "no such machine", { machine: id });
    },
    hear: (one) => {
      heard.add(one);
      return () => heard.delete(one);
    },
    reconnected: (then) => {
      reconnects.add(then);
      return () => reconnects.delete(then);
    },
  };
  return { machines, source, asked, heard, reconnect: () => reconnects.forEach((then) => then()) };
}

describe("the name of a machine that hosts, ports and gateways point at", () => {
  test("a machine made after the list was filled, with no event heard, is named, never called removed", async () => {
    const world = cluster([placed("mch_aaaaaaaaaaaaaaaaaaaa", "web")]);
    const names = machineNames(world.source);
    const stop = names.subscribe(() => {});
    await settled();
    expect(names.called("mch_aaaaaaaaaaaaaaaaaaaa")).toBe("web");

    world.machines.push(placed("mch_16e9ce8c2f9cc80e02ae", "hello"));
    const meanwhile = names.called("mch_16e9ce8c2f9cc80e02ae");
    expect(meanwhile).not.toContain("removed");
    expect(meanwhile).not.toBe("mch_16e9ce8c2f9cc80e02ae");
    await settled();
    expect(names.called("mch_16e9ce8c2f9cc80e02ae")).toBe("hello");
    stop();
  });

  test("an id it cannot find is asked about once, not in a loop, and shows shortened", async () => {
    const world = cluster([]);
    const names = machineNames(world.source);
    const stop = names.subscribe(() => {});
    await settled();
    for (let round = 0; round < 5; round++) {
      expect(names.called("mch_ffffffffffffffffffff")).not.toContain("removed");
      await settled();
    }
    expect(world.asked.gets).toEqual(["mch_ffffffffffffffffffff"]);
    stop();
  });

  test("the list is asked again when a page that uses it is mounted, and after the event stream reconnects", async () => {
    const world = cluster([]);
    const names = machineNames(world.source);
    const first = names.subscribe(() => {});
    await settled();
    first();
    const lists = world.asked.lists;
    const second = names.subscribe(() => {});
    await settled();
    expect(world.asked.lists).toBe(lists + 1);
    world.reconnect();
    await settled();
    expect(world.asked.lists).toBe(lists + 2);
    second();
  });

  test("a list asked before a machine was looked up does not take its name away again", async () => {
    const world = cluster([]);
    const names = machineNames(world.source);
    const stop = names.subscribe(() => {});
    await settled();
    world.machines.push(placed("mch_bbbbbbbbbbbbbbbbbbbb", "late"));
    names.called("mch_bbbbbbbbbbbbbbbbbbbb");
    await settled();
    expect(names.called("mch_bbbbbbbbbbbbbbbbbbbb")).toBe("late");
    world.heard.forEach((one) => one({ at: 2, time: "2026-12-04T13:46:00Z", what: "changed", of: "machine", id: "mch_bbbbbbbbbbbbbbbbbbbb" }));
    await settled();
    expect(names.called("mch_bbbbbbbbbbbbbbbbbbbb")).toBe("late");
    stop();
  });
});

describe("the machine of a point", () => {
  test("is called removed only once the cluster says it has no such machine", async () => {
    const world = cluster([]);
    const names = machineNames(world.source);
    const stop = names.subscribe(() => {});
    await settled();
    expect(names.calledOrRemoved("mch_cccccccccccccccccccc")).not.toContain("removed");
    await settled();
    expect(names.calledOrRemoved("mch_cccccccccccccccccccc")).toMatch(/ removed$/);
    expect(names.called("mch_cccccccccccccccccccc")).not.toContain("removed");
    stop();
  });
});

describe("a host's target", () => {
  test("a host that points at nothing says so", () => {
    expect(pointsAt({ id: "hst_1", hostname: "a.example.com" } as Host)).toBe("Nothing: it answers as for a machine that does not answer");
  });
});
