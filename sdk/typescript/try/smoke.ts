import { existsSync, writeFileSync } from "node:fs";
import { api, describeFailure, reach, watchCalls } from "./reach.js";

let target = api();
const flag = process.argv.indexOf("--create-key");
const keyFile = flag < 0 ? undefined : process.argv[flag + 1];
if (flag >= 0 && (keyFile === undefined || keyFile.startsWith("-"))) {
  console.error("error: --create-key needs the file to keep the new key's secret in, such as --create-key ~/wt/sdk-key");
  process.exit(2);
}
if (keyFile !== undefined && existsSync(keyFile)) {
  console.error(`error: ${keyFile} already exists; a key's secret is never written over`);
  process.exit(2);
}
const calls = watchCalls();
console.log(`smoke: ${target.host}:${target.port}, ${target.key === undefined ? "no API key" : "with an API key"}`);

let failures = 0;
let client = await reach(target).catch((error: unknown) => {
  console.log(`fail  connect: ${describeFailure(error)}`);
  process.exit(1);
});
console.log("ok    connect");

if (keyFile !== undefined) {
  try {
    const { key, secret } = await client.access.createKey({ name: "try-smoke-key" });
    writeFileSync(keyFile, `${secret}\n`, { mode: 0o600, flag: "wx" });
    console.log(`ok    access.createKey: ${key.id}, its secret is in ${keyFile}`);
    target = { ...target, key: secret };
    await client.close();
    client = await reach(target);
    console.log("ok    connect with the new key");
  } catch (error) {
    failures += 1;
    console.log(`fail  access.createKey: ${describeFailure(error)}`);
  }
}

const steps: [string, () => Promise<unknown[]>][] = [
  ["machine.list", () => client.machine.list()],
  ["network.list", () => client.network.list()],
  ["disk.list", () => client.disk.list()],
];

for (const [name, run] of steps) {
  try {
    const things = await run();
    console.log(`ok    ${name}: ${things.length}`);
    for (const thing of things) console.log(`        ${JSON.stringify(thing)}`);
  } catch (error) {
    failures += 1;
    const at = error instanceof Error ? calls.failedAt.get(error as never) : undefined;
    console.log(`fail  ${name}${at ? ` (${at})` : ""}: ${describeFailure(error)}`);
  }
}

await client.close();
process.exit(failures === 0 ? 0 : 1);
