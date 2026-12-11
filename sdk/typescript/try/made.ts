import { AsyncLocalStorage } from "node:async_hooks";
import { VirtaxError, type Client } from "@virtax/sdk";
import { outward } from "../src/internal/ids.js";
import { describeFailure, type Calls } from "./reach.js";

type Kind = "machine" | "point" | "disk" | "network" | "port" | "gateway" | "host" | "zone" | "certificate" | "store" | "key";

const makes: Record<string, { kind: Kind; word: string }> = {
  "Network.Create": { kind: "network", word: "network" },
  "Disk.Create": { kind: "disk", word: "disk" },
  "Disk.FromImage": { kind: "disk", word: "disk" },
  "Disk.FromUrl": { kind: "disk", word: "disk" },
  "Disk.Copy": { kind: "disk", word: "disk" },
  "Machine.Create": { kind: "machine", word: "machine" },
  "Machine.Capture": { kind: "point", word: "point" },
  "Port.Allocate": { kind: "port", word: "port" },
  "Gateway.Create": { kind: "gateway", word: "gateway" },
  "Host.Create": { kind: "host", word: "host" },
  "Zone.Create": { kind: "zone", word: "zone" },
  "Certificate.Given": { kind: "certificate", word: "certificate" },
  "Certificate.Issue": { kind: "certificate", word: "certificate" },
  "Secret.CreateStore": { kind: "store", word: "store" },
  "Access.CreateKey": { kind: "key", word: "key" },
};

export interface Thing {
  readonly kind: Kind;
  readonly id: string;
  readonly name: string;
}

function slug(words: string): string {
  return words.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

const cleaning = new AsyncLocalStorage<true>();

export class Made {
  readonly things: Thing[] = [];
  example = "setup";
  #cleaning: Promise<void> | undefined;
  readonly #calls: Calls;
  #closing = false;
  readonly #drained = new Set<string>();
  readonly #left = new Set<string>();
  readonly #removed = new Set<string>();

  constructor(calls: Calls) {
    this.#calls = calls;
    calls.sending = (operation, request) => {
      if (this.#closing && cleaning.getStore() === undefined) throw this.refusal();
      const node = (request as { node?: string }).node;
      if (operation === "Cluster.Drain" && node !== undefined) this.#drained.add(node);
      if (operation === "Cluster.Undrain" && node !== undefined) this.#drained.delete(node);
      if (operation === "Cluster.Leave" && node !== undefined) {
        this.#drained.delete(node);
        this.#left.add(node);
      }
      const making = makes[operation];
      if (making === undefined) return request;
      const described: Record<string, unknown> = { ...((request as { described?: Record<string, unknown> }).described ?? {}) };
      const given = typeof described["name"] === "string" && described["name"] !== "" ? (described["name"] as string) : making.word;
      described["name"] = given.startsWith("try-") ? given : `try-${slug(this.example)}-${given}`.slice(0, 128);
      return { ...request, described };
    };
    calls.onMade = (operation, answer) => {
      const making = makes[operation];
      if (making === undefined) return;
      const thing = (making.kind === "key" ? answer["key"] : answer) as { id?: string; name?: string } | undefined;
      if (thing?.id) this.things.push({ kind: making.kind, id: thing.id, name: thing.name ?? "" });
    };
  }

  inFlight(): string[] {
    return [...this.#calls.pending.keys()];
  }

  get interrupted(): boolean {
    return this.#closing;
  }

  refusal(): VirtaxError {
    return new VirtaxError({ class: "unavailable", code: "interrupted", proposed: true, message: "what the examples made is being removed, so nothing more is asked of the cluster" });
  }

  cleanUp(client: Client, say: (line: string) => void): Promise<void> {
    this.#closing = true;
    this.#cleaning ??= cleaning.run(true, () => this.#cleanUp(client, say));
    return this.#cleaning;
  }

  mayBeLeft(): string[] {
    const unanswered = [...this.#calls.pending.keys()].filter((operation) => operation in makes).map((operation) => `${operation} still unanswered`);
    const things = this.things.filter((thing) => !this.#removed.has(`${thing.kind} ${thing.id}`)).map((thing) => `${thing.kind} ${thing.id} ${thing.name}`);
    const workers = [...this.#drained].map((node) => `worker ${node} drained`);
    const gone = [...this.#left].map((node) => `worker ${node} left`);
    return [...unanswered, ...things, ...workers, ...gone];
  }

  async #settled(): Promise<void> {
    while ([...this.#calls.pending.keys()].some((operation) => operation in makes)) {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }

  async #cleanUp(client: Client, say: (line: string) => void): Promise<void> {
    await this.#settled();
    const done = new Set<string>();
    const left: string[] = [];
    for (;;) {
      const todo = [...this.things].reverse().filter((thing) => !done.has(`${thing.kind} ${thing.id}`));
      if (todo.length === 0) break;
      for (const thing of todo) {
        const key = `${thing.kind} ${thing.id}`;
        done.add(key);
        try {
          await remove(client, thing);
          this.#removed.add(key);
        } catch (error) {
          if (error instanceof VirtaxError && error.failure.class === "missing") this.#removed.add(key);
          else left.push(`${key} ${thing.name} (${describeFailure(error)})`);
        }
      }
    }
    for (const node of [...this.#drained]) {
      try {
        await client.node.undrain(node as never);
      } catch (error) {
        left.push(`worker ${node} drained (${describeFailure(error)})`);
      }
    }
    say(`clean removed ${this.#removed.size} of the ${this.things.length} things made`);
    for (const thing of left) say(`left behind: ${thing}`);
    for (const node of this.#left) say(`left behind: worker ${node} left`);
  }
}

async function stopped(client: Client, id: string): Promise<void> {
  await client.machine.stop(outward("machine", id), { force: true }).catch(() => undefined);
  const until = Date.now() + 60_000;
  while (Date.now() < until) {
    const phase = (await client.machine.get(outward("machine", id))).phase;
    if (phase === "stopped" || phase === "hibernated") return;
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

async function remove(client: Client, thing: Thing): Promise<void> {
  switch (thing.kind) {
    case "machine":
      await stopped(client, thing.id);
      await client.machine.remove(outward("machine", thing.id));
      return;
    case "point":
      return client.point.remove(outward("point", thing.id));
    case "disk":
      return client.disk.remove(outward("disk", thing.id));
    case "network":
      return client.network.remove(outward("network", thing.id));
    case "port":
      return client.port.release(outward("port", thing.id));
    case "gateway":
      return client.gateway.remove(outward("gateway", thing.id));
    case "host":
      return client.host.remove(outward("host", thing.id));
    case "zone":
      return client.zone.remove(outward("zone", thing.id));
    case "certificate":
      return client.certificate.remove(outward("certificate", thing.id));
    case "store":
      return client.secret.removeStore(outward("store", thing.id));
    case "key":
      return client.access.revokeKey(outward("key", thing.id));
  }
}

export function onInterrupt(cleanUp: () => Promise<void>, made: Made, say: (line: string) => void): void {
  for (const [signal, code] of [
    ["SIGINT", 130],
    ["SIGTERM", 143],
  ] as const) {
    process.on(signal, () => {
      if (made.interrupted) {
        say(`\n${signal} again: ending now`);
        for (const thing of made.mayBeLeft()) say(`left behind: ${thing}`);
        process.exit(code);
      }
      say(`\n${signal}: removing what was made`);
      const flying = made.inFlight();
      if (flying.length > 0) say(`still on its way: ${flying.join(", ")}`);
      void cleanUp().finally(() => process.exit(code));
    });
  }
}
