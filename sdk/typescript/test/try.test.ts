import { mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, expect, test } from "bun:test";
import { control, type Control } from "./control.js";

let cluster: Control;

beforeAll(async () => {
  cluster = await control({ dial: false });
});

afterAll(async () => {
  await cluster.close();
});

async function run(script: string, env: Record<string, string> = {}): Promise<{ code: number; output: string }> {
  const child = Bun.spawn(["bun", script], {
    cwd: `${import.meta.dir}/..`,
    env: { ...process.env, VIRTAX_API: `127.0.0.1:${cluster.server.port}`, VIRTAX_API_KEY: "anything", ...env },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [output, errors, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  return { code, output: output + errors };
}

test("try/smoke connects and lists machines, networks and disks", async () => {
  const { code, output } = await run("try/smoke");
  expect(output).toContain("ok    machine.list: ");
  expect(output).toContain("ok    network.list: ");
  expect(output).toContain("ok    disk.list: ");
  expect(code).toBe(0);
});

test("try/smoke --create-key makes a key, keeps its secret in a file of its own and goes on with it", async () => {
  const file = join(mkdtempSync(join(tmpdir(), "sdk-key-")), "key");
  const child = Bun.spawn(["bun", "try/smoke", "--create-key", file], {
    cwd: `${import.meta.dir}/..`,
    env: { ...process.env, VIRTAX_API: `127.0.0.1:${cluster.server.port}`, VIRTAX_API_KEY: "" },
    stdout: "pipe",
  });
  const [output, code] = await Promise.all([new Response(child.stdout).text(), child.exited]);
  const secret = readFileSync(file, "utf8");
  expect(secret).toMatch(/^vx_\S+\n$/);
  expect(statSync(file).mode & 0o777).toBe(0o600);
  expect(output).not.toContain(secret.trim());
  expect(output).toContain(`its secret is in ${file}`);
  expect(output).toContain("ok    connect with the new key");
  expect(output).toContain("ok    disk.list: ");
  expect(code).toBe(0);
});

test("try/examples runs every example and says how each ended", async () => {
  const { code, output } = await run("try/examples", { VIRTAX_TRY_OPERATE: "worker-1", VIRTAX_TRY_TIMEOUT: "60" });
  expect(code).toBe(0);
  expect(output).toContain("ok    fresh-machine\n");
  expect(output).toContain("ok    fork.forkAll\n");
  expect(output).toContain("fail  efi.windows at client.machine.addMemory -> Machine.Resize: invalid over-most: more than the machine can be grown to");
  expect(output).toContain("fail  ingress.website at client.host.create -> no call made: invalid not-in-api");
  expect(output).toMatch(/\nfail  operate at client\.machine\.\w+ -> /);
  expect(output).toContain("ok    template.bake\n");
  expect(output).toMatch(/\n\d+ of \d+ ran to the end\n/);
}, 300_000);
