import assert from "node:assert/strict";
import * as grpc from "@grpc/grpc-js";
import protobuf from "protobufjs";
import { connect, failed } from "../dist/index.js";
import { dialWith, protos } from "../dist/internal/wire.js";

const { definition } = protos();
const server = new grpc.Server();
server.addService(definition["virtax.control.network.Network"], {
  Get(call, callback) {
    assert.equal(call.metadata.get("authorization")[0], "Bearer key-1");
    callback(null, { id: call.request.network, name: "office", labels: {}, tags: [] });
  },
  Remove(_call, callback) {
    const metadata = new grpc.Metadata();
    const { root } = protos();
    const detail = root.lookupType("virtax.machine.NetworkInUse");
    const status = protobuf.Root.fromJSON({
      nested: {
        Status: { fields: { code: { type: "int32", id: 1 }, message: { type: "string", id: 2 }, details: { rule: "repeated", type: "Any", id: 3 } } },
        Any: { fields: { type_url: { type: "string", id: 1 }, value: { type: "bytes", id: 2 } } },
      },
    }).lookupType("Status");
    const value = detail.encode(detail.fromObject({ network: "net_n1" })).finish();
    const bytes = status.encode(status.fromObject({ code: 9, message: "machines still have nets on the network", details: [{ type_url: "type.googleapis.com/virtax.machine.NetworkInUse", value }] })).finish();
    metadata.set("grpc-status-details-bin", Buffer.from(bytes));
    callback({ code: grpc.status.FAILED_PRECONDITION, details: "machines still have nets on the network", metadata });
  },
});
const port = await new Promise((resolve, reject) =>
  server.bindAsync("127.0.0.1:0", grpc.ServerCredentials.createInsecure(), (error, bound) => (error ? reject(error) : resolve(bound))),
);
dialWith({ resolve: async () => ["127.0.0.1"], port });

const client = await connect({ endpoint: "api.virtax.example", apiKey: "key-1" });
assert.deepEqual(await client.network.get("net_n1"), { id: "net_n1", name: "office" });
const error = await client.network.remove("net_n1").catch((caught) => caught);
assert.ok(failed(error, "conflict"));
assert.deepEqual(error.failure, { class: "conflict", code: "network-in-use", network: "net_n1", message: "machines still have nets on the network" });
await client.close();
server.forceShutdown();
console.log("node: ok");
