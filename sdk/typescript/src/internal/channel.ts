import type { MachineId, ServiceName } from "../common.js";
import type { GuestChannel } from "../services.js";
import type { Cancel } from "./wire.js";

type W = Record<string, any>;

export interface Opened {
  send(request: W): Promise<void>;
  end(): Promise<void>;
  readonly answers: AsyncIterable<W>;
}

function joined(parts: Uint8Array[]): Uint8Array {
  const whole = new Uint8Array(parts.reduce((size, part) => size + part.byteLength, 0));
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.byteLength;
  }
  return whole;
}

export function channelOver(machine: MachineId, service: ServiceName, open: (options: Cancel) => Opened, start: (machine: MachineId) => string = (id) => id): GuestChannel {
  const channel: GuestChannel = {
    machine,
    service,
    async unary(method, request, options = {}) {
      const call = open(options);
      await call.send({ start: { machine: start(machine), service, method } });
      await call.send({ chunk: { bytes: request } });
      await call.end();
      const answers: Uint8Array[] = [];
      for await (const answer of call.answers) answers.push(new Uint8Array(answer["bytes"] ?? []));
      return joined(answers);
    },
    async stream(method, options = {}) {
      const call = open(options);
      await call.send({ start: { machine: start(machine), service, method } });
      return {
        answers: (async function* () {
          for await (const answer of call.answers) yield new Uint8Array(answer["bytes"] ?? []);
        })(),
        send: (request: Uint8Array) => call.send({ chunk: { bytes: request } }),
        end: () => call.end(),
      };
    },
    as: (make) => make(channel),
  };
  return channel;
}
