import type { Api } from "../api";
import type { Member } from "../types/cluster";
import type { Evpn, ExternSeen, NoSuchNetwork, NoTargets, NotATarget, NotAVni, NotConnected } from "../types/model";
import { read, write, type Ctx } from "./answer";
import { describe, described, emit, id, matches, now, changed, type World } from "./state";

export const noSuchNetwork = (network: string): NoSuchNetwork => ({ failure: "missing", reason: "no such network", network });

const own = { base: (10 << 24) | (64 << 16), size: 1 << 22, block: "10.64.0.0/10" };

function target(text: string): boolean {
  const match = /^(\d+):(\d+)$/.exec(text);
  if (!match) return false;
  const [one, two] = [Number(match[1]), Number(match[2])];
  return (one <= 65535 && two <= 4294967295) || (one <= 4294967295 && two <= 65535);
}

function judged(evpn: Partial<Evpn>): NotAVni | NotATarget | NoTargets | undefined {
  if (evpn.vni !== undefined && !(Number.isInteger(evpn.vni) && evpn.vni >= 1 && evpn.vni <= 16777215)) {
    return { failure: "invalid", reason: "this is not a number a fabric knows a routed network by", vni: evpn.vni };
  }
  const wrong = [...(evpn.import ?? []), ...(evpn.export ?? [])].find((one) => !target(one));
  if (wrong !== undefined) return { failure: "invalid", reason: "this is not a route target", target: wrong };
  for (const missing of ["import", "export"] as const) {
    const list = evpn[missing];
    if (list !== undefined && list.length === 0) {
      return { failure: "invalid", reason: "a connected network imports at least one route target and exports at least one", missing };
    }
  }
  return undefined;
}

function block(range: string): { base: number; size: number } | undefined {
  const match = /^(\d+)\.(\d+)\.(\d+)\.(\d+)\/(\d+)$/.exec(range);
  if (!match) return undefined;
  const [a, b, c, d, bits] = match.slice(1).map(Number) as [number, number, number, number, number];
  return { base: ((a << 24) | (b << 16) | (c << 8) | d) >>> 0, size: 2 ** (32 - bits) };
}

function overlaps(range: string): boolean {
  const mine = block(range);
  return mine !== undefined && mine.base < own.base + own.size && own.base < mine.base + mine.size;
}

function sessions(world: World): { up: number; of: number } {
  const links = world.members.flatMap((member: Member) => (member.kind === "worker" ? (member.endpoint?.links ?? []) : []));
  return { up: links.filter((one) => one.up).length, of: links.length };
}

function seen(world: World, evpn: Evpn): ExternSeen {
  return { kind: "evpn", evpn: { vni: evpn.vni, import: [...evpn.import], export: [...evpn.export], routes: { learned: 0, announced: 0 }, sessions: sessions(world) } };
}

export function networkArea(ctx: Ctx): Api["network"] {
  return {
    create: (request) =>
      write(ctx, (world) => {
        const evpn = request.extern?.evpn;
        if (evpn) {
          const wrong = judged({ vni: evpn.vni, import: evpn.import, export: evpn.export });
          if (wrong) return wrong;
          if (request.range === undefined) return { failure: "invalid" as const, reason: "a connected network needs a range of its own" as const };
          if (overlaps(request.range)) {
            return {
              failure: "invalid" as const,
              reason: "the range of a connected network shares addresses with the addresses the cluster gives its own machines" as const,
              range: request.range,
              addresses: own.block,
            };
          }
        }
        const network = {
          id: id("net"),
          ...described(request),
          made: now(),
          ...(request.range !== undefined ? { range: request.range } : {}),
          ...(evpn ? { extern: seen(world, evpn) } : {}),
        };
        world.networks.push(network);
        emit(world, { what: "network-created", network: network.id });
        return network;
      }),
    get: (request) => read(ctx, (world) => world.networks.find((each) => each.id === request.network) ?? noSuchNetwork(request.network)),
    list: (request) => read(ctx, (world) => ({ networks: world.networks.filter((each) => matches(each, request)) })),
    update: (request) =>
      write(ctx, (world) => {
        const network = world.networks.find((each) => each.id === request.network);
        if (!network) return noSuchNetwork(request.network);
        const change = request.extern?.evpn;
        if (change) {
          const wrong = judged(change) as NotATarget | NoTargets | undefined;
          if (wrong) return wrong;
          if (!network.extern) {
            const refused: NotConnected = { failure: "conflict", reason: "the network is not connected to anything outside the cluster", network: network.id };
            return refused;
          }
          if (change.import) network.extern.evpn.import = [...change.import];
          if (change.export) network.extern.evpn.export = [...change.export];
        }
        describe(network, request);
        changed(world, "network", network.id);
        return network;
      }),
    remove: (request) =>
      write(ctx, (world) => {
        const network = world.networks.find((each) => each.id === request.network);
        if (!network) return noSuchNetwork(request.network);
        if (world.machines.some((machine) => machine.shape.devices.some((device) => device.kind === "net" && device.network === network.id))) {
          return { failure: "conflict" as const, reason: "machines still have nets on the network" as const, network: network.id };
        }
        world.networks = world.networks.filter((each) => each !== network);
        emit(world, { what: "network-removed", network: network.id });
        return { removed: network.id };
      }),
  };
}
