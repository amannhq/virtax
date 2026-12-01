import { control } from "../src/testing/control.js";

const at = process.env["VIRTAX_FAKE"] ?? "127.0.0.1:7400";
const split = at.lastIndexOf(":");
const cluster = await control({ address: at.slice(0, split), port: Number(at.slice(split + 1)), dial: false });
console.log(`a fake control API answers on ${at.slice(0, split)}:${cluster.server.port}; stop it with Ctrl-C`);
process.on("SIGINT", async () => {
  await cluster.close();
  process.exit(130);
});
