import { describe, expect, test } from "bun:test";
import { address, parse, type Place } from "../src/console/places";

function round(place: Place): Place {
  const url = new URL(address(place), "http://console");
  return parse(url.pathname, url.search);
}

describe("an address names a place", () => {
  test("the machines when it names none", () => {
    expect(parse("/", "")).toEqual({ at: "machines", open: undefined, tab: undefined, doing: undefined, disk: undefined, on: undefined, path: undefined, narrowed: undefined });
  });

  const places: Place[] = [
    { at: "machines", open: "m-1", tab: "files", path: "/etc", doing: { entry: "hosts" } },
    { at: "machines", open: "m-1", tab: "overview", doing: { egress: "web" } },
    { at: "machines", open: { new: { point: "p-1" } } },
    { at: "machines", disk: "d-1", narrowed: { words: "web", labels: { team: "storage" }, tags: ["prod"], sort: "Name", going: "down", more: { phase: "running" } } },
    { at: "disks", open: { new: { copy: "d-2" } } },
    { at: "ports", open: { new: { machine: "m-3" } } },
    { at: "hosts", certificate: "c-1" },
    { at: "services", open: { guest: "files" } },
    { at: "events", node: "worker-1" },
    { at: "approve", code: "ABCD-EFGH" },
  ];

  for (const place of places) {
    test(address(place), () => {
      const back = round(place);
      expect(address(back)).toBe(address(place));
    });
  }

  test("a sheet's address is its list, its id and its tab", () => {
    expect(address({ at: "machines", open: "m-1", tab: "logs" })).toBe("/machines/m-1/logs");
    expect(address({ at: "disks", open: "new" })).toBe("/disks/new");
    expect(address({ at: "services", open: { host: "nfs" } })).toBe("/services/host/nfs");
  });
});
