import type { Api } from "../api";
import type { NoSuchNetwork } from "../types/model";
import { read, write, type Ctx } from "./answer";
import { describe, described, emit, id, matches, now, changed } from "./state";

export const noSuchNetwork = (network: string): NoSuchNetwork => ({ failure: "missing", reason: "no such network", network });

export function networkArea(ctx: Ctx): Api["network"] {
  return {
    create: (request) =>
      write(ctx, (world) => {
        const network = { id: id("net"), ...described(request), made: now() };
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
