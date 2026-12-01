import { api, describeFailure, reach, watchCalls } from "./reach.js";

const target = api();
const calls = watchCalls();
console.log(`smoke: ${target.host}:${target.port}, ${target.key === undefined ? "no API key" : "with an API key"}`);

let failures = 0;
const client = await reach(target).catch((error: unknown) => {
  console.log(`fail  connect: ${describeFailure(error)}`);
  process.exit(1);
});
console.log("ok    connect");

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
