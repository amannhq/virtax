import { afterEach, beforeEach, expect, test } from "bun:test";
import { connect, GiB, VirtaxError, type Client, type OciMachine } from "@virtax/sdk";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { known } from "../src/internal/failures.js";
import { control, type Control } from "../src/testing/control.js";

let cluster: Control;
let client: Client;

beforeEach(async () => {
  cluster = await control();
  client = await connect({ endpoint: "api.virtax.example", apiKey: "key-1" });
});

afterEach(async () => {
  await client.close();
  await cluster.close();
});

async function aMachine(): Promise<OciMachine> {
  const network = await client.network.create({});
  return client.machine.create({ cpus: 1, memory: GiB(1), from: await client.image.oci("docker.io/library/alpine:3"), devices: [client.machine.device.net({ network })] });
}

async function failure(promise: Promise<unknown>): Promise<unknown> {
  const caught = await promise.then(
    () => undefined,
    (error: unknown) => error,
  );
  expect(caught).toBeInstanceOf(VirtaxError);
  return (caught as VirtaxError).failure;
}

test("a host that passes TLS through and is given a certificate is refused for that first, before its name, its machine or its port", async () => {
  const machine = await aMachine();
  await client.host.create({ hostname: "taken.example.com", to: { machine, port: 80 } });
  const certificate = await client.certificate.issue({ hostnames: ["taken.example.com"], issuer: "internal" });
  expect(await failure(client.host.create({ hostname: "taken.example.com", mode: "pass", certificate, to: { machine: "mch_none", port: 70000 } }))).toMatchObject({
    class: "invalid",
    code: "unneeded-certificate",
    message: "a host that passes TLS through has no certificate",
  });
});

test("a host's issuer is looked up before its name is checked, as control chooses it before it proposes the host", async () => {
  const machine = await aMachine();
  await client.host.create({ hostname: "taken.example.com", to: { machine, port: 80 } });
  expect(await failure(client.host.create({ hostname: "taken.example.com", certificate: { issuer: "nobody" }, to: { machine, port: 80 } }))).toMatchObject({
    class: "missing",
    code: "no-such-issuer",
    issuer: "nobody",
  });
});

test("gateways are listed by range and by the machine they point at", async () => {
  const one = await aMachine();
  const other = await aMachine();
  const first = await client.gateway.create({ range: "public", to: one });
  const second = await client.gateway.create({ range: "public", to: other });
  const ids = (gateways: { id: string }[]) => gateways.map((gateway) => gateway.id).sort();
  expect(ids(await client.gateway.list({ range: "public" }))).toEqual(ids([first, second]));
  expect(await client.gateway.list({ range: "web" })).toEqual([]);
  expect(ids(await client.gateway.list({ machine: one }))).toEqual([first.id]);
  expect(await client.gateway.list({ range: "web", machine: one })).toEqual([]);
});

test("a public port says when it was made", async () => {
  const before = Date.now() - 1000;
  const port = await client.port.allocate({ range: "public", protocol: "tcp" });
  expect(port.made).toBeInstanceOf(Date);
  expect(port.made.getTime()).toBeGreaterThanOrEqual(before);
  expect((await client.port.get(port)).made).toEqual(port.made);
});

test("a port of nothing asked of a range is not given", async () => {
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 0 }))).toMatchObject({ class: "invalid", code: "not-given", field: "port.port", message: "the request leaves out port.port" });
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: { from: 0, to: 80 } }))).toMatchObject({ code: "not-given", field: "port.ports.from" });
  expect(await failure(client.gateway.create({ range: "public", port: 0 }))).toMatchObject({ code: "not-given", field: "port.port" });
});

test("a port outside the spans the range gives out is not given out, and a span is cut to them", async () => {
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 50000 }))).toMatchObject({ class: "invalid", code: "port-not-given", range: "public", port: 50000 });
  expect(await failure(client.gateway.create({ range: "public", port: 80 }))).toMatchObject({ code: "port-not-given", range: "public", port: 80 });
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: { from: 45000, to: 50000 } }))).toMatchObject({ class: "exhausted", code: "no-free-port" });
  expect((await client.port.allocate({ range: "public", protocol: "tcp", port: { from: 39990, to: 61010 } })).port).toBe(39990);
  expect((await client.port.allocate({ range: "public", protocol: "udp", port: 61000 })).port).toBe(61000);
});

test("Port.Allocate looks at the range, then the target, then what the range is for, then the port, then the address", async () => {
  expect(await failure(client.port.allocate({ range: "nowhere", protocol: "tcp", to: { machine: "mch_none", net: "main", port: 80 } }))).toMatchObject({ class: "missing", code: "no-such-range" });
  expect(await failure(client.port.allocate({ range: "web", protocol: "tcp", to: { machine: "mch_none", net: "main", port: 80 } }))).toMatchObject({ class: "missing", code: "no-such-machine" });
  expect(await failure(client.port.allocate({ range: "web", protocol: "tcp", port: 50000, address: "192.0.2.1" }))).toMatchObject({ class: "invalid", code: "not-for-ports", range: "web" });
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 50000, address: "192.0.2.1" }))).toMatchObject({ code: "port-not-given" });
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 2222, address: "192.0.2.1" }))).toMatchObject({ class: "invalid", code: "not-in-range", address: "192.0.2.1" });
});

const KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdBL44CUm9300laeu1jmBa6W4p7RkF0Uh43utAqf6Hk";

type LeftOut = [field: string, call: () => Promise<unknown>];

function leftOut(client: Client): Record<string, LeftOut[]> {
  const nothing = "" as never;
  const port = (to: number) => ({ machine: "mch_none" as const, net: "main", port: to });
  return {
    "Port.Allocate": [
      ["range", () => client.port.allocate({ range: "", protocol: "tcp", address: "192.0.2.1", port: 70000, to: port(80) })],
      ["address", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "", port: 70000, to: port(80) })],
      ["port.port", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: 0, to: port(80) })],
      ["port.ports.from", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: { from: 0, to: 80 }, to: port(80) })],
      ["port.ports.to", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: { from: 80, to: 0 }, to: port(80) })],
      ["to.machine", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: 2222, to: { ...port(80), machine: nothing } })],
      ["to.net", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: 2222, to: { ...port(80), net: "" } })],
      ["to.port", () => client.port.allocate({ range: "nowhere", protocol: "tcp", address: "192.0.2.1", port: 2222, to: port(0) })],
    ],
    "Port.Point": [
      ["port", () => client.port.point(nothing, port(80))],
      ["to.machine", () => client.port.point("prt_none", { ...port(80), machine: nothing })],
      ["to.net", () => client.port.point("prt_none", { ...port(80), net: "" })],
      ["to.port", () => client.port.point("prt_none", port(0))],
    ],
    "Gateway.Create": [
      ["range", () => client.gateway.create({ range: "", address: "192.0.2.1", port: 2222, to: "mch_none", keys: [{ key: "not a key", users: ["root"] }] })],
      ["address", () => client.gateway.create({ range: "nowhere", address: "", port: 2222, to: "mch_none", keys: [{ key: "not a key", users: ["root"] }] })],
      ["port.port", () => client.gateway.create({ range: "nowhere", address: "192.0.2.1", port: 0, to: "mch_none", keys: [{ key: "not a key", users: ["root"] }] })],
      ["port.ports.from", () => client.gateway.create({ range: "nowhere", address: "192.0.2.1", port: { from: 0, to: 80 }, to: "mch_none" })],
      ["port.ports.to", () => client.gateway.create({ range: "nowhere", address: "192.0.2.1", port: { from: 80, to: 0 }, to: "mch_none" })],
      ["to", () => client.gateway.create({ range: "nowhere", address: "192.0.2.1", port: 2222, to: nothing, keys: [{ key: "not a key", users: ["root"] }] })],
      ["keys[0].key", () => client.gateway.create({ range: "nowhere", to: "mch_none", keys: [{ key: "", users: ["root"] }] })],
      ["keys[1].users[1]", () => client.gateway.create({ range: "nowhere", to: "mch_none", keys: [{ key: KEY }, { key: "not a key", users: ["root", ""] }] })],
    ],
    "Gateway.List": [
      ["range", () => client.gateway.list({ range: "", machine: "mch_none" })],
      ["machine", () => client.gateway.list({ range: "nowhere", machine: nothing })],
    ],
    "Host.Create": [
      ["hostname", () => client.host.create({ hostname: "", mode: "pass", certificate: { issuer: "nobody" }, to: { machine: "mch_none", port: 80 } })],
      ["to.machine", () => client.host.create({ hostname: "x.example.com", mode: "pass", certificate: { issuer: "nobody" }, to: { machine: nothing, port: 80 } })],
      ["to.port", () => client.host.create({ hostname: "x.example.com", mode: "pass", certificate: { issuer: "nobody" }, to: { machine: "mch_none", port: 0 } })],
      ["certificate.certificate", () => client.host.create({ hostname: "x.example.com", mode: "pass", certificate: nothing, to: { machine: "mch_none", port: 80 } })],
      ["certificate.issuer", () => client.host.create({ hostname: "x.example.com", mode: "pass", certificate: { issuer: "" }, to: { machine: "mch_none", port: 80 } })],
    ],
    "Host.Point": [
      ["host", () => client.host.point(nothing, { machine: "mch_none", port: 80 })],
      ["to.machine", () => client.host.point("hst_none", { machine: nothing, port: 80 })],
      ["to.port", () => client.host.point("hst_none", { machine: "mch_none", port: 0 })],
    ],
  };
}

const notReachable: Record<string, string[]> = {
  "Port.Allocate": ["port.port_or_range"],
  "Gateway.Create": ["port.port_or_range"],
  "Host.Create": ["certificate.choice"],
};

const requests: Record<string, string> = {
  "Port.Allocate": "port::AllocateRequest",
  "Port.Point": "port::PointRequest",
  "Gateway.Create": "gateway::CreateRequest",
  "Gateway.List": "gateway::ListRequest",
  "Host.Create": "host::CreateRequest",
  "Host.Point": "host::PointRequest",
};

function namedByControl(): Record<string, string[]> {
  const source = readFileSync(join(import.meta.dir, "../../../control/bin/src/given.rs"), "utf8");
  const body = (head: string) => {
    const start = source.indexOf(head);
    if (start < 0) throw new Error(`given.rs has no ${head}`);
    let depth = 0;
    for (let at = source.indexOf("{", start); at < source.length; at++) {
      if (source[at] === "{") depth++;
      if (source[at] === "}" && --depth === 0) return source.slice(start, at);
    }
    throw new Error(`${head} does not end`);
  };
  const chains = (text: string, from: string) => [...text.matchAll(new RegExp(`${from}((?:\\.then\\("[a-z_]+"\\))+)`, "g"))].map((match) => [...match[1]!.matchAll(/"([a-z_]+)"/g)].map((name) => name[1]).join("."));
  const helpers: Record<string, string[]> = Object.fromEntries(["target", "host_target", "port_or_range", "certificate_choice"].map((name) => [name, chains(body(`fn ${name}(`), "field")]));
  return Object.fromEntries(
    Object.entries(requests).map(([method, request]) => {
      const text = body(`impl Given for ${request} {`);
      const fields = [...text.matchAll(/(\w+)\((?:[^;()]|\(\))*?&of\("([a-z_]+)"\)|let at = of\("([a-z_]+)"\)\.at\(index\)|at\.then\("([a-z_]+)"\)/g)].flatMap((match): string[] => {
        if (match[3] !== undefined) return [];
        if (match[4] !== undefined) return [`keys[].${match[4]}${match[4] === "users" ? "[]" : ""}`];
        const helper = helpers[match[1]!];
        return helper === undefined ? [match[2]!] : helper.map((then) => `${match[2]}.${then}`);
      });
      return [method, fields];
    }),
  );
}

test("the fake names what a request leaves out field by field in control's order, before anything is looked up, and every field control checks is walked", async () => {
  const walked = leftOut(client);
  const control = namedByControl();
  for (const [method, cases] of Object.entries(walked)) {
    const fields = cases.map(([field]) => field.replace(/\[\d+\]/g, "[]"));
    expect([...fields, ...(notReachable[method] ?? [])].sort()).toEqual([...new Set(control[method])].sort());
    for (const [field, call] of cases) {
      expect(await failure(call())).toEqual({ class: "invalid", code: "not-given", field, message: `the request leaves out ${field}` });
    }
  }
});

test("a from that is no address block is refused where control's apply judges it: after the target, before the port, the certificate or the range's port", async () => {
  const machine = await aMachine();
  const net = machine.devices.find((device) => device.kind === "net")!.name;
  const malformed = { class: "invalid", code: "malformed", what: "address blocks such as 203.0.113.0/28" };
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 50000, from: ["x"] }))).toMatchObject(malformed);
  expect(await failure(client.port.allocate({ range: "web", protocol: "tcp", to: { machine, net, port: 80 }, from: ["10.0.0.0/33"] }))).toMatchObject(malformed);
  expect(await failure(client.port.allocate({ range: "web", protocol: "tcp", to: { machine: "mch_none", net, port: 80 }, from: ["x"] }))).toMatchObject({ code: "no-such-machine" });
  expect(await failure(client.host.create({ hostname: "a.example.com", to: { machine, port: 80 }, certificate: "crt_none", from: ["x"] }))).toMatchObject(malformed);
  expect(await failure(client.host.create({ hostname: "a.example.com", to: { machine: "mch_none", port: 80 }, from: ["x"] }))).toMatchObject({ code: "no-such-machine" });
  expect(await failure(client.gateway.create({ range: "public", port: 50000, to: machine, from: ["x"] }))).toMatchObject(malformed);
  expect((await client.port.allocate({ range: "public", protocol: "tcp", from: ["192.0.2.0/24", "2001:db8::/32", "192.0.2.7"] })).from).toEqual(["192.0.2.0/24", "2001:db8::/32", "192.0.2.7"]);
});

test("a key that is no key is refused after the range and before the machine is looked up", async () => {
  expect(await failure(client.gateway.create({ range: "public", to: "mch_none", keys: [{ key: "not a key" }] }))).toMatchObject({ class: "invalid", code: "not-a-key", message: "this is not a public key in OpenSSH's form" });
  expect(await failure(client.gateway.create({ range: "public", to: "mch_none", keys: [{ key: "ssh-ed25519 AAAA" }] }))).toMatchObject({ code: "not-a-key" });
  expect(await failure(client.gateway.create({ range: "nowhere", keys: [{ key: "not a key" }] }))).toMatchObject({ code: "no-such-range" });
  expect(await failure(client.gateway.create({ range: "public", to: "mch_none", keys: [{ key: KEY }] }))).toMatchObject({ code: "no-such-machine" });
});

test("a typed failure has exactly its fields, and every code the Failure type names is known as typed", async () => {
  expect(await failure(client.port.allocate({ range: "public", protocol: "tcp", port: 50000 }))).toEqual({ class: "invalid", code: "port-not-given", range: "public", port: 50000, message: "the range never gives out this port" });
  const named = new Set([...readFileSync(join(import.meta.dir, "../src/errors.ts"), "utf8").matchAll(/code: ((?:"[a-z0-9-]+"(?: \| )?)+)/g)].flatMap((match) => [...match[1]!.matchAll(/"([a-z0-9-]+)"/g)].map((code) => code[1]!)));
  const madeHere = ["disks-not-said"];
  expect([...known].sort()).toEqual([...named].filter((code) => !madeHere.includes(code)).sort());
});

test("pairs of refusals answer the check control makes first", async () => {
  const machine = await aMachine();
  const net = machine.devices.find((device) => device.kind === "net")!.name;
  await client.host.create({ hostname: "taken.example.com", to: { machine, port: 80 } });
  const other = await client.certificate.issue({ hostnames: ["other.example.com"], issuer: "internal" });
  await client.port.allocate({ range: "public", protocol: "tcp", address: "198.51.100.1", port: 2222 });
  const outOfRange = { code: "malformed", what: "a port from 1 to 65535" };
  const pairs: [string, () => Promise<unknown>, Record<string, unknown>][] = [
    ["name taken × missing machine", () => client.host.create({ hostname: "taken.example.com", to: { machine: "mch_none", port: 80 } }), { code: "host-name-taken" }],
    ["name taken × port 70000", () => client.host.create({ hostname: "taken.example.com", to: { machine, port: 70000 } }), { code: "host-name-taken" }],
    ["name taken × missing certificate", () => client.host.create({ hostname: "taken.example.com", to: { machine, port: 80 }, certificate: "crt_none" }), { code: "host-name-taken" }],
    ["name taken × certificate not covering", () => client.host.create({ hostname: "taken.example.com", to: { machine, port: 80 }, certificate: other }), { code: "host-name-taken" }],
    ["missing machine × port 70000", () => client.host.create({ hostname: "a.example.com", to: { machine: "mch_none", port: 70000 } }), { code: "no-such-machine" }],
    ["missing machine × missing certificate", () => client.host.create({ hostname: "a.example.com", to: { machine: "mch_none", port: 80 }, certificate: "crt_none" }), { code: "no-such-machine" }],
    ["host port 70000 × missing certificate", () => client.host.create({ hostname: "a.example.com", to: { machine, port: 70000 }, certificate: "crt_none" }), outOfRange],
    ["port 70000 × bad address", () => client.port.allocate({ range: "public", protocol: "tcp", port: 70000, address: "192.0.2.1" }), outOfRange],
    ["port 70000 × web range", () => client.port.allocate({ range: "web", protocol: "tcp", port: 70000 }), { code: "not-for-ports" }],
    ["span ending before it begins", () => client.port.allocate({ range: "public", protocol: "tcp", port: { from: 3000, to: 2000 } }), { code: "malformed", what: "a span of ports whose first is not after its last" }],
    ["span ending above 65535", () => client.port.allocate({ range: "public", protocol: "tcp", port: { from: 65000, to: 65536 } }), outOfRange],
    ["to.port 70000 × not-for-ports", () => client.port.allocate({ range: "web", protocol: "tcp", to: { machine, net, port: 70000 } }), outOfRange],
    ["to.port 70000 × port-not-given", () => client.port.allocate({ range: "public", protocol: "tcp", port: 50000, to: { machine, net, port: 70000 } }), outOfRange],
    ["one port taken", () => client.port.allocate({ range: "public", protocol: "tcp", address: "198.51.100.1", port: 2222 }), { class: "conflict", code: "port-taken", port: 2222, address: "198.51.100.1" }],
    ["a span all taken", () => client.port.allocate({ range: "public", protocol: "tcp", address: "198.51.100.1", port: { from: 2222, to: 2222 } }), { class: "exhausted", code: "no-free-port", address: "198.51.100.1" }],
  ];
  for (const [pair, call, answer] of pairs) {
    expect([pair, await failure(call())]).toMatchObject([pair, answer]);
  }
});

test("gateways are listed whole, and as none for a range or a machine that has none or does not exist", async () => {
  const one = await aMachine();
  const none = await aMachine();
  const gateway = await client.gateway.create({ range: "public", to: one });
  expect((await client.gateway.list()).map((listed) => listed.id)).toEqual([gateway.id]);
  expect(await client.gateway.list({ range: "nowhere" })).toEqual([]);
  expect(await client.gateway.list({ machine: none })).toEqual([]);
  expect(await client.gateway.list({ machine: "mch_none" })).toEqual([]);
});
