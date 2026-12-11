import { afterEach, beforeEach, expect, test } from "bun:test";
import { connect, GiB, VirtaxError, type Client, type OciMachine } from "@virtax/sdk";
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
