import { mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, expect, test } from "bun:test";
import { control, type Control } from "../src/testing/control.js";

let cluster: Control;

beforeAll(async () => {
  cluster = await control({ dial: false });
});

afterAll(async () => {
  await cluster.close();
});

async function run(script: string, env: Record<string, string> = {}, on: Control = cluster): Promise<{ code: number; output: string }> {
  const child = Bun.spawn(["bun", script], {
    cwd: `${import.meta.dir}/..`,
    env: { ...process.env, VIRTAX_API: `127.0.0.1:${on.server.port}`, VIRTAX_API_KEY: "anything", ...env },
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

const kinds = ["machines", "points", "disks", "networks", "stores", "ports", "gateways", "hosts", "zones", "certificates", "keys"];

function leftovers(on: Control): string[] {
  return kinds.flatMap((kind) => [...(on.state[kind] as Map<string, { name?: string }>).values()].map((thing) => `${kind} ${thing.name ?? ""}`));
}

const making = ["Network.Create", "Disk.Create", "Disk.FromImage", "Disk.FromUrl", "Disk.Copy", "Machine.Create", "Machine.Capture", "Port.Allocate", "Gateway.Create", "Host.Create", "Zone.Create", "Certificate.Given", "Certificate.Issue", "Secret.CreateStore"];

test("try/examples runs every example, says how each ended, names what it makes try- and removes it all", async () => {
  const own = await control({ dial: false });
  try {
    const { code, output } = await run("try/examples", { VIRTAX_TRY_OPERATE: "worker-1", VIRTAX_TRY_TIMEOUT: "60" }, own);
    expect(code).toBe(0);
    expect(output).toContain("ok    fresh-machine\n");
    expect(output).toContain("ok    fork.forkAll\n");
    expect(output).toContain("fail  efi.windows at client.machine.addMemory -> Machine.Resize: invalid over-most: more than the machine can be grown to");
    expect(output).toContain("ok    ingress.website\n");
    expect(output).toContain("ok    operate\n");
    expect(output).toContain("ok    ids.byId\n");
    expect(output).toContain("ok    template.bake\n");
    expect(output).toMatch(/\n\d+ of \d+ ran to the end\n/);
    expect(output).not.toContain("left behind");
    const names = own.server.calls.filter((call) => making.includes(call.method)).map((call) => (call.request as { described?: { name?: string } }).described?.name ?? "");
    expect(names.length).toBeGreaterThan(20);
    expect(names.filter((name) => !name.startsWith("try-"))).toEqual([]);
    expect(names).toContain("try-fork-fork-fork of try-setup-fork source");
    expect(leftovers(own)).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

// The clean-up's own calls, and the SDK's quiet Cluster.Nodes, which is the SDK finding a node for them, not a call of the run.
const cleaningUp = ["Machine.Stop", "Machine.Get", "Machine.Remove", "Point.Remove", "Disk.Remove", "Network.Remove", "Port.Release", "Gateway.Remove", "Host.Remove", "Zone.Remove", "Certificate.Remove", "Secret.RemoveStore", "Access.RevokeKey", "Cluster.Undrain", "Cluster.Nodes"];

test("an interrupted try/examples removes what it made before it ends", async () => {
  const own = await control({ dial: false });
  try {
    const child = Bun.spawn(["bun", "try/examples"], {
      cwd: `${import.meta.dir}/..`,
      env: { ...process.env, VIRTAX_API: `127.0.0.1:${own.server.port}`, VIRTAX_API_KEY: "anything", VIRTAX_TRY_TIMEOUT: "60" },
      stdout: "pipe",
    });
    let output = "";
    const decoder = new TextDecoder();
    const reader = child.stdout.getReader();
    let interrupted = false;
    let mark: number | undefined;
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      output += decoder.decode(value);
      if (!interrupted && output.includes("ok    fork.forkAll\n") && leftovers(own).length > 0) {
        interrupted = true;
        child.kill("SIGINT");
      }
      if (mark === undefined && output.includes("SIGINT: removing what was made")) mark = own.server.calls.length;
    }
    const flying = output.match(/\nstill on its way: (.*)\n/)?.[1]?.split(", ") ?? [];
    expect(await child.exited).toBe(130);
    expect(output).toContain("SIGINT: removing what was made");
    expect(output).not.toContain("left behind");
    expect(leftovers(own)).toEqual([]);
    expect(own.server.calls.slice(mark).map((call) => call.method).filter((method) => !cleaningUp.includes(method) && !flying.includes(method))).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

async function interrupting(own: Control, env: Record<string, string>, when: (output: string) => boolean, again?: (output: string) => boolean): Promise<{ code: number; output: string }> {
  const child = Bun.spawn(["bun", "try/examples"], {
    cwd: `${import.meta.dir}/..`,
    env: { ...process.env, VIRTAX_API: `127.0.0.1:${own.server.port}`, VIRTAX_API_KEY: "anything", VIRTAX_TRY_TIMEOUT: "60", ...env },
    stdout: "pipe",
  });
  let output = "";
  let signals = 0;
  const watching = setInterval(() => {
    if (signals === 0 && when(output)) {
      signals = 1;
      child.kill("SIGINT");
    } else if (signals === 1 && again?.(output)) {
      signals = 2;
      child.kill("SIGINT");
    }
  }, 20);
  const decoder = new TextDecoder();
  for await (const chunk of child.stdout) output += decoder.decode(chunk);
  const code = await child.exited;
  clearInterval(watching);
  return { code, output };
}

test("an interrupted try/examples undoes a drain it began, while the drain still waits", async () => {
  let own: Control | undefined;
  own = await control({
    dial: false,
    handlers: {
      "Cluster.Drain": ({ request }: { request: { node: string } }) => {
        const member = (own!.state["members"] as { node: { worker?: { name: string } }; membership: string }[]).find((one) => one.node.worker?.name === request.node)!;
        member.membership = "MEMBERSHIP_DRAINING";
        return member;
      },
    },
  });
  try {
    const { code, output } = await interrupting(own, { VIRTAX_TRY_OPERATE: "worker-1" }, () => own!.server.calls.some((call) => call.method === "Cluster.Drain"));
    expect(code).toBe(130);
    expect(output).toContain("SIGINT: removing what was made");
    expect(output).not.toContain("left behind");
    expect((own.state["members"] as { node: { worker?: { name: string } }; membership: string }[]).find((one) => one.node.worker?.name === "worker-1")!.membership).toBe("MEMBERSHIP_SERVING");
    expect(leftovers(own)).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

test("a second interrupt ends try/examples at once and names a make still unanswered", async () => {
  const own = await control({ dial: false, handlers: { "Network.Create": () => new Promise(() => {}) } });
  try {
    const started = Date.now();
    const { code, output } = await interrupting(
      own,
      {},
      () => own.server.calls.some((call) => call.method === "Network.Create"),
      (output) => output.includes("SIGINT: removing what was made"),
    );
    expect(code).toBe(1);
    expect(output).toContain("SIGINT again: ending now");
    expect(output).toContain("left behind: Network.Create still unanswered");
    expect(Date.now() - started).toBeLessThan(8_000);
  } finally {
    await own.close();
  }
}, 60_000);

type Member = { node: { worker?: { name: string } }; membership: string };
const workerOf = (own: Control, name: string) => (own.state["members"] as Member[]).find((one) => one.node.worker?.name === name)!;
const never = () => new Promise<never>(() => {});

test("an interrupt during the run's own final clean-up is a first one: the clean-up goes on to its end", async () => {
  let own: Control | undefined;
  own = await control({
    dial: false,
    handlers: {
      "Network.Remove": async ({ request }: { request: { network: string } }) => {
        await new Promise((later) => setTimeout(later, 300));
        own!.state["networks"].delete(request.network);
        return { removed: request.network };
      },
    },
  });
  try {
    let bake = -1;
    const { code, output } = await interrupting(own, {}, (output) => {
      if (bake < 0 && output.includes("ok    template.bake\n")) bake = own!.server.calls.length;
      return bake >= 0 && own!.server.calls.slice(bake).some((call) => call.method.endsWith(".Remove"));
    });
    expect(code).toBe(130);
    expect(output).toContain("SIGINT: removing what was made");
    expect(output).not.toContain("again");
    expect(output).not.toContain("left behind");
    expect(output).toMatch(/clean removed (\d+) of the \1 things made/);
    expect(leftovers(own)).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

test("a second interrupt names everything the run made and has not seen removed, the disks of its points and the certificates of its hosts too", async () => {
  const own = await control({ dial: false, handlers: { "Host.Remove": never } });
  try {
    const { code, output } = await interrupting(
      own,
      {},
      (output) => output.includes("ok    ingress.website\n"),
      (output) => output.includes("SIGINT: removing what was made"),
    );
    expect(code).toBe(1);
    const named = output.split("\n").filter((line) => line.startsWith("left behind: "));
    const left = kinds.flatMap((kind) => [...(own.state[kind] as Map<string, { id: string }>).keys()]);
    expect(left.some((id) => id.startsWith("crt_"))).toBe(true);
    expect([...own.state["points"].values()].some((point: { disks: unknown[] }) => point.disks.length > 0)).toBe(true);
    expect(left.filter((id) => !named.some((line) => line.includes(id)))).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

test("a stream open at the interrupt is ended then, not at the exit, and no call but the clean-up's starts after it", async () => {
  let own: Control | undefined;
  own = await control({
    dial: false,
    handlers: {
      "Cluster.Drain": ({ request }: { request: { node: string } }) => {
        const member = workerOf(own!, request.node);
        member.membership = "MEMBERSHIP_DRAINING";
        return member;
      },
    },
  });
  try {
    let mark = -1;
    let ended = -1;
    const listening = () => (own!.state["listeners"] as Set<unknown>).size;
    const watching = setInterval(() => {
      if (mark >= 0 && ended < 0 && listening() === 0) ended = own!.server.calls.length;
    }, 1);
    const { code, output } = await interrupting(own, { VIRTAX_TRY_OPERATE: "worker-1" }, () => {
      const waiting = own!.server.calls.some((call) => call.method === "Cluster.Drain") && listening() > 0;
      if (waiting && mark < 0) mark = own!.server.calls.length;
      return waiting;
    });
    clearInterval(watching);
    expect(code).toBe(130);
    const after = own.server.calls.slice(mark);
    const removals = after.map((call, at) => (call.method.endsWith(".Remove") ? mark + at : -1)).filter((at) => at >= 0);
    expect(removals.length).toBeGreaterThan(2);
    expect(ended).toBeGreaterThanOrEqual(0);
    expect(ended).toBeLessThan(removals.at(-1)!);
    const flying = output.match(/\nstill on its way: (.*)\n/)?.[1]?.split(", ") ?? [];
    expect(after.map((call) => call.method).filter((method) => !cleaningUp.includes(method) && !flying.includes(method))).toEqual([]);
    expect(workerOf(own, "worker-1").membership).toBe("MEMBERSHIP_SERVING");
    expect(leftovers(own)).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);

test("the clean-up waits for a change in flight, a Plug too, and tries a refused removal again after the others", async () => {
  let own: Control | undefined;
  let answered = -1;
  own = await control({
    dial: false,
    handlers: {
      "Machine.Plug": async ({ request }: { request: { machine: string; device: object } }) => {
        const machine = own!.state["machines"].get(request.machine);
        machine.shape.devices.push(request.device);
        await new Promise((later) => setTimeout(later, 500));
        answered = own!.server.calls.length;
        return machine;
      },
    },
  });
  try {
    const { code, output } = await interrupting(own, { VIRTAX_TRY_OPERATE: "worker-1" }, () => own!.server.calls.some((call) => call.method === "Machine.Plug"));
    expect(output).toContain("still on its way: Machine.Plug");
    expect(output).not.toContain("left behind");
    expect(code).toBe(130);
    expect(leftovers(own)).toEqual([]);
    expect(answered).toBeGreaterThanOrEqual(0);
    expect(own.server.calls.slice(0, answered).filter((call) => call.method.endsWith(".Remove") || call.method === "Port.Release")).toEqual([]);
    expect(own.server.calls.filter((call) => call.method === "Disk.Remove").length).toBeGreaterThan(new Set(own.server.calls.filter((call) => call.method === "Disk.Remove").map((call) => (call.request as { disk: string }).disk)).size);
  } finally {
    await own.close();
  }
}, 300_000);

test("a second interrupt while a drain is not undone names the drained worker", async () => {
  let own: Control | undefined;
  own = await control({
    dial: false,
    handlers: {
      "Cluster.Drain": ({ request }: { request: { node: string } }) => {
        const member = workerOf(own!, request.node);
        member.membership = "MEMBERSHIP_DRAINING";
        return member;
      },
      "Cluster.Undrain": never,
    },
  });
  try {
    const { code, output } = await interrupting(
      own,
      { VIRTAX_TRY_OPERATE: "worker-1" },
      () => own!.server.calls.some((call) => call.method === "Cluster.Drain"),
      () => own!.server.calls.some((call) => call.method === "Cluster.Undrain"),
    );
    expect(code).toBe(1);
    expect(output).toContain("left behind: worker worker-1 drained");
  } finally {
    await own.close();
  }
}, 300_000);

test("a worker the examples had leave is named as left behind, and the run exits 1", async () => {
  const own = await control({ dial: false });
  try {
    const { code, output } = await run("try/examples", { VIRTAX_TRY_OPERATE: "worker-1", VIRTAX_TRY_LEAVE: "1", VIRTAX_TRY_TIMEOUT: "60" }, own);
    expect(output).toContain("left behind: worker worker-1 left");
    expect(code).toBe(1);
    expect(leftovers(own)).toEqual([]);
  } finally {
    await own.close();
  }
}, 300_000);
