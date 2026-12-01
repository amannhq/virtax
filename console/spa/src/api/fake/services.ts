import type { Api } from "../api";
import type { NoSuchGuestService, NoSuchHostService, ServiceName } from "../types/services";
import { read, type Ctx } from "./answer";

const noSuchHostService = (service: ServiceName): NoSuchHostService => ({ failure: "missing", reason: "the configuration has no such host service", service });
const noSuchGuestService = (service: ServiceName): NoSuchGuestService => ({ failure: "missing", reason: "the configuration has no such guest service", service });

export function hostServiceArea(ctx: Ctx): Api["hostService"] {
  return {
    get: (request) => read(ctx, (world) => world.hostServices.find((each) => each.name === request.service) ?? noSuchHostService(request.service)),
    list: () => read(ctx, (world) => ({ hostServices: world.hostServices })),
  };
}

export function guestServiceArea(ctx: Ctx): Api["guestService"] {
  return {
    get: (request) => read(ctx, (world) => world.guestServices.find((each) => each.name === request.service) ?? noSuchGuestService(request.service)),
    list: () => read(ctx, (world) => ({ guestServices: world.guestServices })),
  };
}
