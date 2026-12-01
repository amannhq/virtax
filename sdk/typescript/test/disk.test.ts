import { afterEach, expect, test } from "bun:test";
import { connect, type Client } from "@virtax/sdk";
import { control, type Control } from "../src/testing/control.js";

let cluster: Control | undefined;
let client: Client | undefined;

afterEach(async () => {
  await client?.close();
  await cluster?.close();
});

test("a disk that is not ready says what it waits for, and a ready one says nothing", async () => {
  cluster = await control({
    handlers: {
      "Disk.Get": ({ request }) =>
        request["disk"] === "dsk_waits"
          ? { id: "dsk_waits", size: 1024 ** 3, ready: false, waiting: "the pool has no room for its layer" }
          : { id: request["disk"], size: 1024 ** 3, ready: true, waiting: null },
    },
  });
  client = await connect({ endpoint: "api.virtax.example", apiKey: "key-1" });
  expect(await client.disk.get("dsk_waits")).toMatchObject({ ready: false, waiting: "the pool has no room for its layer" });
  expect((await client.disk.get("dsk_ready")).waiting).toBeUndefined();
});
