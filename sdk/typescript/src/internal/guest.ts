import * as grpc from "@grpc/grpc-js";
import { rmSync } from "node:fs";
import type { Json } from "../common.js";
import type { GuestServiceContract, Hook, ServedGuestService } from "../services.js";
import { VirtaxError } from "../errors.js";
import { serviceIn } from "./wire.js";

type W = Record<string, any>;

const hooks: Record<string, Hook> = {
  HOOK_BEFORE_CAPTURE: "before-capture",
  HOOK_AFTER_START_FROM_POINT: "after-start-from-point",
  HOOK_AFTER_WAKE: "after-wake",
};

const raw = {
  requestSerialize: (value: Uint8Array) => Buffer.from(value),
  requestDeserialize: (bytes: Buffer) => new Uint8Array(bytes),
  responseSerialize: (value: Uint8Array) => Buffer.from(value),
  responseDeserialize: (bytes: Buffer) => new Uint8Array(bytes),
};

function failing(error: unknown): grpc.ServiceError {
  const message = error instanceof Error ? error.message : String(error);
  return Object.assign(new Error(message), { code: grpc.status.INTERNAL, details: message, metadata: new grpc.Metadata() });
}

export async function serveGuest(
  contract: GuestServiceContract,
  args: readonly string[],
  methods: Readonly<Record<string, (request: Uint8Array) => Promise<Uint8Array>>>,
): Promise<ServedGuestService> {
  const socket = args.at(-1);
  if (socket === undefined || socket.startsWith("-")) {
    throw new VirtaxError({
      class: "invalid",
      code: "not-a-guest-service",
      proposed: true,
      message: "a guest service is started by init with the path of its socket after its own arguments",
    });
  }
  const server = new grpc.Server();
  const guest = serviceIn("virtax/init/guest.proto", "virtax.init.Guest") as unknown as grpc.ServiceDefinition;
  server.addService(guest, {
    Configure: (call: grpc.ServerUnaryCall<W, W>, answer: grpc.sendUnaryData<W>) => {
      const request = call.request;
      let config: Json = null;
      try {
        config = request["config"] ? (JSON.parse(request["config"]) as Json) : null;
      } catch {
        config = request["config"];
      }
      const why = request["why"] === "WHY_CONFIG_CHANGED" ? "config-changed" : "started";
      contract.init({ config, machine: request["machine"], why }).then(
        () => answer(null, { configured: true }),
        (error: unknown) => answer(failing(error)),
      );
    },
    Hook: (call: grpc.ServerUnaryCall<W, W>, answer: grpc.sendUnaryData<W>) => {
      const moment = hooks[call.request["moment"]] ?? "before-capture";
      contract.hook({ moment }).then(
        () => answer(null, { done: true }),
        (error: unknown) => answer(failing(error)),
      );
    },
  });
  for (const [path, handle] of Object.entries(methods)) {
    server.addService(
      { [path]: { path, requestStream: false, responseStream: false, ...raw } } as grpc.ServiceDefinition,
      {
        [path]: (call: grpc.ServerUnaryCall<Uint8Array, Uint8Array>, answer: grpc.sendUnaryData<Uint8Array>) => {
          handle(call.request).then(
            (answered) => answer(null, answered),
            (error: unknown) => answer(failing(error)),
          );
        },
      },
    );
  }
  rmSync(socket, { force: true });
  await new Promise<void>((resolve, reject) =>
    server.bindAsync(`unix://${socket}`, grpc.ServerCredentials.createInsecure(), (error) => (error ? reject(error) : resolve())),
  );
  return {
    socket,
    close: () =>
      new Promise<void>((resolve) => {
        server.tryShutdown(() => resolve());
        setTimeout(() => server.forceShutdown(), 1_000).unref();
      }),
  };
}
