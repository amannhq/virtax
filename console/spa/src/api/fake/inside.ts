import type { Api } from "../api";
import type { Placed } from "../types/cluster";
import type { Chunk, Line, NoSuchService, NoSuchUser, NothingListens, Typed, Written } from "../types/init";
import type { Unreachable } from "../types/inside";
import type { MachineId, NoSuchMachine, WrongPhase } from "../types/machine";
import type { Environment, NoInit, SecretRef } from "../types/model";
import { stream, write, type Ctx } from "./answer";
import { secretMissing } from "./disk";
import { flavour, lineFor, log, treeOf, userOf } from "./logs";
import { noSuchMachine, wrongPhase } from "./machine";
import { run, shell } from "./shell";
import { changed, type World } from "./state";
import { decode, encode } from "./tree";

export type Refusal = NoSuchMachine | NoInit | WrongPhase | Unreachable;

export function noInit(machine: MachineId): NoInit {
  return { failure: "conflict", reason: "nothing of virtax runs inside an efi machine", machine };
}

export function reachable(world: World, machine: MachineId, running = true): Placed | Refusal {
  const found = world.machines.find((each) => each.id === machine);
  if (!found) return noSuchMachine(machine);
  if (found.shape.kind === "efi") return noInit(machine);
  if (running && found.phase !== "running") return wrongPhase(found.phase);
  return found;
}

const followers = new WeakMap<World, Map<MachineId, number>>();

function follow(world: World, machine: MachineId): () => void {
  const counts = followers.get(world) ?? new Map<MachineId, number>();
  followers.set(world, counts);
  const count = (counts.get(machine) ?? 0) + 1;
  counts.set(machine, count);
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (count === 1) {
    const next = (): void => {
      timer = setTimeout(() => {
        const found = world.machines.find((each) => each.id === machine);
        if (found?.phase === "running") log(world, machine, lineFor(flavour(world, found), new Date()));
        next();
      }, 700 + Math.floor(Math.random() * 1600));
    };
    next();
  }
  return () => {
    counts.set(machine, (counts.get(machine) ?? 1) - 1);
    if (timer) clearTimeout(timer);
    if ((counts.get(machine) ?? 0) <= 0) counts.delete(machine);
  };
}

const shells = new Set(["sh", "bash", "zsh", "ash", "dash", "fish"]);

export function insideArea(ctx: Ctx): Api["inside"] {
  return {
    exec: (request) =>
      stream<Written, Typed, NoSuchUser | Refusal>(ctx, (world, out) => {
        const machine = reachable(world, request.machine);
        if ("failure" in machine) return out.end(machine);
        const own = userOf(world, machine);
        const user = request.user || own;
        if (![own, "root", "nobody"].includes(user)) return out.end({ failure: "invalid", reason: "the machine has no such user", user });
        const tree = treeOf(world, machine);
        const terminal = request.terminal !== undefined;
        const said = (text: string, errors = false): void => out.item(errors && !terminal ? { errors: encode(text) } : { output: encode(terminal ? text : text.replace(/\r\n/g, "\n")) });
        const exited = (ended: { code: number } | { signal: string }): void => {
          out.item({ exited: ended });
          out.end();
        };
        if (request.timeout) out.after(request.timeout * 1000, () => exited({ signal: "SIGKILL" }));
        const program = (request.command[0] ?? "").split("/").pop() ?? "";
        const script = request.command.length >= 3 && request.command[1] === "-c" ? request.command.slice(2).join(" ") : undefined;
        if (shells.has(program) && script === undefined) {
          const session = shell(machine, tree, user, { write: (text) => said(text), exit: (code) => exited({ code }) }, request.cwd);
          return {
            send: (typed) => {
              if ("bytes" in typed) session.type(decode(typed.bytes));
              else if ("signal" in typed) {
                if (typed.signal === "int") session.interrupt();
                else exited({ signal: `SIG${typed.signal.toUpperCase()}` });
              } else if ("end" in typed) exited({ code: 0 });
            },
          };
        }
        const place = { at: request.cwd ?? tree.home };
        const line = script ?? request.command.join(" ");
        out.after(80 + Math.floor(Math.random() * 300), () => {
          let last = 0;
          for (const part of line.split(/&&|;/)) {
            const { out: text, code } = run(part, machine, tree, user, place);
            if (text) said(text, code !== 0);
            last = code;
            if (code !== 0 && line.includes("&&")) break;
          }
          exited({ code: last });
        });
        return {
          send: (typed) => {
            if ("signal" in typed) exited({ signal: `SIG${typed.signal.toUpperCase()}` });
          },
        };
      }),
    tunnel: (request) =>
      stream<Chunk, Chunk, NothingListens | Refusal>(ctx, (world, out) => {
        const machine = reachable(world, request.machine);
        if ("failure" in machine) return out.end(machine);
        const listens: Record<string, number[]> = { web: [80], api: [8080], postgres: [5432], redis: [6379], build: [], python: [3000], plain: [] };
        if (!("port" in request.to) || !listens[flavour(world, machine)].includes(request.to.port)) return out.end({ failure: "missing", reason: "nothing listens there inside the machine" });
        return { send: (chunk) => out.item(chunk) };
      }),
    logs: (request) =>
      stream<Line, never, Refusal>(ctx, (world, out) => {
        const machine = reachable(world, request.machine, false);
        if ("failure" in machine) return out.end(machine);
        const lines = world.logs.get(machine.id) ?? [];
        const shown = request.tail !== undefined ? lines.slice(Math.max(0, lines.length - request.tail)) : lines;
        for (const line of shown) out.item(line);
        if (!request.follow || machine.phase !== "running") return out.end();
        const hear = (about: MachineId, line: Line): void => {
          if (about === machine.id) out.item(line);
        };
        world.logged.add(hear);
        out.cleanup(() => world.logged.delete(hear));
        out.cleanup(follow(world, machine.id));
      }),
    call: (request) =>
      stream<Chunk, Chunk, NoSuchService | Refusal>(ctx, (world, out) => {
        const machine = reachable(world, request.machine);
        if ("failure" in machine) return out.end(machine);
        if (!machine.inside?.services?.some((each) => each.service === request.service)) return out.end({ failure: "missing", reason: "the machine has no such guest service", service: request.service });
        return { send: () => out.end() };
      }),
    environment: (request) =>
      write(ctx, (world) => {
        const machine = world.machines.find((each) => each.id === request.machine);
        if (!machine) return noSuchMachine(request.machine);
        if (machine.shape.kind === "efi") return noInit(machine.id);
        for (const store of request.envFrom ?? []) if (!world.stores.some((each) => each.id === store)) return { failure: "missing" as const, reason: "no such secret store" as const, store };
        const refs: SecretRef[] = [...Object.values(request.env ?? {}).filter((value): value is SecretRef => typeof value !== "string"), ...(request.files ?? []).map((file) => file.secret)];
        for (const ref of refs) {
          if (!world.stores.some((each) => each.id === ref.store)) return { failure: "missing" as const, reason: "no such secret store" as const, store: ref.store };
          const missing = secretMissing(world, ref);
          if (missing) return missing;
        }
        const inside = { ...machine.inside };
        for (const key of ["env", "envFrom", "files"] as (keyof Environment)[]) {
          if (request[key] !== undefined && (Array.isArray(request[key]) ? (request[key] as unknown[]).length > 0 : Object.keys(request[key] as object).length > 0)) (inside as Record<string, unknown>)[key] = request[key];
          else delete inside[key];
        }
        machine.inside = inside;
        changed(world, "machine", machine.id);
        return machine;
      }),
    services: (request) =>
      write(ctx, (world) => {
        const machine = world.machines.find((each) => each.id === request.machine);
        if (!machine) return noSuchMachine(request.machine);
        if (machine.shape.kind === "efi") return noInit(machine.id);
        for (const uses of request.services) {
          if (!world.guestServices.some((each) => each.name === uses.service)) return { failure: "missing" as const, reason: "the configuration has no such guest service" as const, service: uses.service };
        }
        const inside = { ...machine.inside };
        if (request.services.length > 0) inside.services = request.services;
        else delete inside.services;
        machine.inside = inside;
        changed(world, "machine", machine.id);
        return machine;
      }),
  };
}
