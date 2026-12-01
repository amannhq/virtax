import * as grpc from "@grpc/grpc-js";
import * as loader from "@grpc/proto-loader";
import protobuf from "protobufjs";
import { lookup } from "node:dns/promises";
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { VirtaxError, type FailureClass } from "../errors.js";
import { failure, type Detail } from "./failures.js";

export const apiPort = 7400;

export interface Dialer {
  resolve(name: string): Promise<string[]>;
  port: number;
}

const dns: Dialer = {
  async resolve(name) {
    return (await lookup(name, { all: true })).map((found) => found.address);
  },
  port: apiPort,
};

let dialer = dns;

export function dialWith(next: Dialer | undefined): void {
  dialer = next ?? dns;
}

export const outsidePort = 443;

export interface Outside {
  port: number;
  roots?: Buffer;
}

const theWeb: Outside = { port: outsidePort };

let outside = theWeb;

export function outsideWith(next: Outside | undefined): void {
  outside = next ?? theWeb;
}

const https = "https://";

export function outsideHost(endpoint: string): string | undefined {
  if (!endpoint.startsWith(https)) return undefined;
  const host = endpoint.slice(https.length).replace(/\/$/, "");
  const label = /^(?!-)[A-Za-z0-9-]{1,63}(?<!-)$/;
  const labels = host.replace(/\.$/, "").split(".");
  const name = host.length > 0 && host.length <= 253 && labels.every((part) => label.test(part)) && !labels.every((part) => /^[0-9]+$/.test(part));
  if (!name) {
    throw new VirtaxError({ class: "invalid", code: "not-an-api", proposed: true, message: `${endpoint} is not https:// and a name in DNS, written without a port or a path` });
  }
  return host;
}

export interface Watcher {
  sending?(operation: string, request: object): object;
  started(operation: string): void;
  answered(operation: string, answer: unknown): void;
  failed(operation: string, error: VirtaxError): void;
}

let watcher: Watcher | undefined;

export function watchWith(next: Watcher | undefined): void {
  watcher = next;
}

let standingProof: string | undefined;

export function proveWith(proof: string | undefined): void {
  standingProof = proof;
}

const packageRoot = fileURLToPath(new URL("../../", import.meta.url));
const repository = join(packageRoot, "..", "..");
const protoRoots = [
  join(repository, "control", "api", "proto"),
  join(repository, "machine", "proto"),
  join(repository, "cluster", "proto"),
  join(packageRoot, "proto"),
].filter((root) => existsSync(root));

function resolve(target: string): string {
  const found = protoRoots.map((root) => join(root, target)).find((path) => existsSync(path));
  return found ?? join(protoRoots[0] ?? packageRoot, target);
}

function protoFiles(): string[] {
  const control = resolve(join("virtax", "control"));
  return readdirSync(control)
    .filter((file) => file.endsWith(".proto"))
    .sort()
    .map((file) => `virtax/control/${file}`);
}

export const conversion = { longs: Number, enums: String, defaults: true, oneofs: true } as const;

function load(): { root: protobuf.Root; definition: loader.PackageDefinition } {
  const root = new protobuf.Root();
  root.resolvePath = (_origin, target) => resolve(target);
  root.loadSync(protoFiles(), { keepCase: true });
  root.resolveAll();
  return { root, definition: loader.fromJSON(root.toJSON(), { keepCase: true, ...conversion }) };
}

let loaded: ReturnType<typeof load> | undefined;

export function protos(): ReturnType<typeof load> {
  loaded ??= load();
  return loaded;
}

export interface Method {
  readonly path: string;
  readonly requestStream: boolean;
  readonly responseStream: boolean;
  readonly requestSerialize: (value: unknown) => Buffer;
  readonly responseDeserialize: (bytes: Buffer) => unknown;
}

export function method(service: string, name: string): Method {
  const { definition } = protos();
  const full = Object.keys(definition).find((key) => key.startsWith("virtax.control.") && key.endsWith(`.${service}`) && !("format" in definition[key]!));
  const found = full === undefined ? undefined : (definition[full] as Record<string, Method>)[name];
  if (found === undefined) throw notInApi(`${service}.${name}`);
  return found;
}

export function notInApi(what: string): VirtaxError {
  return new VirtaxError({ class: "invalid", code: "not-in-api", proposed: true, message: `${what} is not in the control API yet` });
}

const classes: Partial<Record<grpc.status, FailureClass>> = {
  [grpc.status.INVALID_ARGUMENT]: "invalid",
  [grpc.status.PERMISSION_DENIED]: "forbidden",
  [grpc.status.NOT_FOUND]: "missing",
  [grpc.status.FAILED_PRECONDITION]: "conflict",
  [grpc.status.RESOURCE_EXHAUSTED]: "exhausted",
  [grpc.status.UNAVAILABLE]: "unavailable",
};

const statusType = protobuf.Root.fromJSON({
  nested: {
    google: {
      nested: {
        rpc: {
          nested: {
            Status: { fields: { code: { type: "int32", id: 1 }, message: { type: "string", id: 2 }, details: { rule: "repeated", type: "Any", id: 3 } } },
            Any: { fields: { type_url: { type: "string", id: 1 }, value: { type: "bytes", id: 2 } } },
          },
        },
      },
    },
  },
}).lookupType("google.rpc.Status");

function failureOf(error: grpc.ServiceError): VirtaxError {
  const cls = classes[error.code];
  const detail = detailOf(error.metadata?.get("grpc-status-details-bin")[0]);
  if (cls === undefined) {
    const code = (grpc.status[error.code] ?? "unknown").toLowerCase().replaceAll("_", "-");
    return new VirtaxError({ class: "unavailable", code, proposed: true, message: error.details || code });
  }
  return new VirtaxError(failure(cls, error.details, detail));
}

function words(type: protobuf.Type, value: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [name, field] of Object.entries(type.fields)) {
    const raw = value[name];
    const kind = field.resolve().resolvedType;
    if (kind instanceof protobuf.Enum && typeof raw === "string") {
      const names = Object.keys(kind.values);
      const shared = names.reduce((prefix, other) => {
        while (!other.startsWith(prefix)) prefix = prefix.slice(0, prefix.lastIndexOf("_", prefix.length - 2) + 1);
        return prefix;
      }, names[0] ?? "");
      out[name] = raw.slice(shared.length).toLowerCase().replaceAll("_", "-");
    } else if (kind instanceof protobuf.Type && raw && typeof raw === "object" && !(raw instanceof Uint8Array)) {
      out[name] = words(kind, raw as Record<string, unknown>);
    } else {
      out[name] = raw;
    }
  }
  return out;
}

function detailOf(bytes: string | Buffer | undefined): Detail | undefined {
  if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0) return undefined;
  try {
    const status = statusType.toObject(statusType.decode(bytes)) as { details?: { type_url: string; value: Uint8Array }[] };
    const { root } = protos();
    for (const any of status.details ?? []) {
      const name = any.type_url.slice(any.type_url.lastIndexOf("/") + 1);
      const type = root.lookupType(name);
      return { type: name, fields: words(type, type.toObject(type.decode(any.value), { longs: Number, enums: String, defaults: true, oneofs: false })) };
    }
  } catch {}
  return undefined;
}

export const leaderWait = 10_000;
let leaderWaitNow = leaderWait;

export function waitForLeaderUpTo(ms: number | undefined): void {
  leaderWaitNow = ms ?? leaderWait;
}

const firstPause = 200;
const longestPause = 1_000;

function noLeader(error: grpc.ServiceError): boolean {
  if (error.code !== grpc.status.UNAVAILABLE) return false;
  const bytes = error.metadata?.get("grpc-status-details-bin")[0];
  if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0) return false;
  try {
    const status = statusType.toObject(statusType.decode(bytes)) as { details?: { type_url: string }[] };
    return (status.details ?? []).some((any) => any.type_url.slice(any.type_url.lastIndexOf("/") + 1) === "virtax.cluster.NoLeader");
  } catch {
    return false;
  }
}

class Waiting {
  #first: number | undefined;
  #pause = firstPause;

  again(error: grpc.ServiceError): number | undefined {
    if (!noLeader(error)) return undefined;
    this.#first ??= Date.now();
    if (Date.now() - this.#first + this.#pause > leaderWaitNow) return undefined;
    const pause = this.#pause;
    this.#pause = Math.min(this.#pause * 2, longestPause);
    return pause;
  }
}

function pausing(ms: number, signal: AbortSignal | undefined): Promise<boolean> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve(false);
    const done = (going: boolean) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
      resolve(going);
    };
    const stop = () => done(false);
    const timer = setTimeout(() => done(true), ms);
    signal?.addEventListener("abort", stop, { once: true });
  });
}

function hostPort(address: string, port: number): string {
  return address.includes(":") ? `[${address}]:${port}` : `${address}:${port}`;
}

export interface Cancel {
  signal?: AbortSignal | undefined;
}

export class Wire {
  readonly #endpoint: string;
  readonly #outside: string | undefined;
  readonly #metadata: grpc.Metadata;
  readonly #clients = new Map<string, grpc.Client>();
  #known: string[] = [];
  #next = 0;
  #leader: string | undefined;
  #closed = false;

  constructor(endpoint: string, proof: string | undefined) {
    this.#endpoint = endpoint;
    this.#outside = outsideHost(endpoint);
    this.#metadata = new grpc.Metadata();
    proof ??= standingProof;
    if (proof !== undefined) this.#metadata.set("authorization", `Bearer ${proof}`);
  }

  async open(): Promise<void> {
    if (this.#outside !== undefined) {
      const found = await lookup(this.#outside, { all: true }).catch(() => []);
      if (found.length === 0) {
        throw new VirtaxError({ class: "unavailable", code: "no-address", proposed: true, message: `${this.#endpoint} has no address` });
      }
      return;
    }
    this.#known = await dialer.resolve(this.#endpoint);
    if (this.#known.length === 0) {
      throw new VirtaxError({ class: "unavailable", code: "no-address", proposed: true, message: `${this.#endpoint} has no address` });
    }
    await this.findLeader();
  }

  async findLeader(): Promise<void> {
    if (this.#outside !== undefined) return;
    try {
      const nodes = (await this.unary("Cluster", "Nodes", {}, undefined, true)) as { controls?: { name: string; at: string }[]; leader?: string };
      const leader = nodes.controls?.find((control) => control.name === nodes.leader);
      this.#leader = leader === undefined ? undefined : (await dialer.resolve(leader.at))[0];
    } catch {
      this.#leader = undefined;
    }
  }

  #client(): grpc.Client {
    if (this.#outside !== undefined) return this.#outsideClient(this.#outside);
    const address = this.#leader ?? this.#known[this.#next % this.#known.length];
    if (address === undefined) throw new VirtaxError({ class: "unavailable", code: "not-connected", proposed: true, message: "the client is not connected" });
    const target = hostPort(address, dialer.port);
    let client = this.#clients.get(target);
    if (client === undefined) {
      client = new grpc.Client(target, grpc.credentials.createInsecure());
      this.#clients.set(target, client);
    }
    return client;
  }

  #outsideClient(host: string): grpc.Client {
    const target = outside.port === outsidePort ? host : `${host}:${outside.port}`;
    let client = this.#clients.get(target);
    if (client === undefined) {
      client = new grpc.Client(target, grpc.credentials.createSsl(outside.roots ?? null));
      this.#clients.set(target, client);
    }
    return client;
  }

  #failed(error: grpc.ServiceError): VirtaxError {
    if (this.#outside === undefined && error.code === grpc.status.UNAVAILABLE && !error.metadata?.get("grpc-status-details-bin").length) {
      if (this.#leader !== undefined) this.#leader = undefined;
      else this.#next += 1;
      if (!this.#closed) void this.findLeader();
    }
    return failureOf(error);
  }

  #options(cancel?: Cancel): { call: grpc.CallOptions; signal: AbortSignal | undefined } {
    if (this.#closed) throw new VirtaxError({ class: "unavailable", code: "closed", proposed: true, message: "the client is closed" });
    return { call: {}, signal: cancel?.signal };
  }

  unary(service: string, name: string, request: object, cancel?: Cancel, quiet = false): Promise<any> {
    const found = method(service, name);
    const { call: options, signal } = this.#options(cancel);
    const operation = `${service}.${name}`;
    const watching = quiet ? undefined : watcher;
    request = watching?.sending?.(operation, request) ?? request;
    watching?.started(operation);
    const waiting = new Waiting();
    return new Promise((resolve, reject) => {
      const attempt = () => {
        const call = this.#client().makeUnaryRequest(found.path, found.requestSerialize, found.responseDeserialize, request, this.#metadata, options, (error, answer) => {
          signal?.removeEventListener("abort", abort);
          const pause = error ? waiting.again(error) : undefined;
          if (error && pause !== undefined && !this.#closed) {
            void pausing(pause, signal).then((going) => (going && !this.#closed ? attempt() : give(error)));
          } else if (error) {
            give(error);
          } else {
            watching?.answered(operation, answer);
            resolve(answer);
          }
        });
        const abort = () => call.cancel();
        signal?.addEventListener("abort", abort, { once: true });
      };
      const give = (error: grpc.ServiceError) => {
        const failure = this.#failed(error);
        watching?.failed(operation, failure);
        reject(failure);
      };
      attempt();
    });
  }

  upload(service: string, name: string, requests: AsyncIterable<object> | Iterable<object>, cancel?: Cancel): Promise<any> {
    const found = method(service, name);
    const { call: options, signal } = this.#options(cancel);
    const operation = `${service}.${name}`;
    const watching = watcher;
    watching?.started(operation);
    return new Promise((resolve, reject) => {
      const call = this.#client().makeClientStreamRequest(found.path, found.requestSerialize, found.responseDeserialize, this.#metadata, options, (error, answer) => {
        signal?.removeEventListener("abort", abort);
        if (error) {
          const failure = this.#failed(error);
          watching?.failed(operation, failure);
          reject(failure);
        } else {
          watching?.answered(operation, answer);
          resolve(answer);
        }
      });
      const abort = () => call.cancel();
      signal?.addEventListener("abort", abort, { once: true });
      void (async () => {
        try {
          for await (const request of requests) {
            if (!call.write(request)) await new Promise((drained) => call.once("drain", drained));
          }
          call.end();
        } catch (error) {
          call.cancel();
          reject(error);
        }
      })();
    });
  }

  stream(service: string, name: string, request: object, cancel?: Cancel): AsyncIterable<any> {
    const found = method(service, name);
    const { call: options, signal } = this.#options(cancel);
    const open = () => {
      const call = this.#client().makeServerStreamRequest(found.path, found.requestSerialize, found.responseDeserialize, request, this.#metadata, options);
      call.on("error", () => {});
      return call;
    };
    return this.#answers(`${service}.${name}`, open(), signal, open);
  }

  duplex(service: string, name: string, cancel?: Cancel): Duplex {
    const found = method(service, name);
    const { call: options, signal } = this.#options(cancel);
    const call = this.#client().makeBidiStreamRequest(found.path, found.requestSerialize, found.responseDeserialize, this.#metadata, options);
    call.on("error", () => {});
    return {
      answers: this.#answers(`${service}.${name}`, call, signal),
      send: (request) =>
        new Promise<void>((resolve, reject) => {
          call.write(request, (error: Error | null | undefined) => (error ? reject(error) : resolve()));
        }),
      end: async () => {
        call.end();
      },
      cancel: () => call.cancel(),
    };
  }

  async *#answers(
    operation: string,
    first: grpc.ClientReadableStream<unknown> | grpc.ClientDuplexStream<unknown, unknown>,
    signal: AbortSignal | undefined,
    again?: () => grpc.ClientReadableStream<unknown>,
  ): AsyncGenerator<any> {
    let call = first;
    const abort = () => call.cancel();
    signal?.addEventListener("abort", abort, { once: true });
    const watching = watcher;
    watching?.started(operation);
    let failed = false;
    const waiting = new Waiting();
    try {
      for (;;) {
        let answered = false;
        try {
          for await (const answer of call) {
            answered = true;
            yield answer;
          }
          break;
        } catch (error) {
          const pause = again && !answered && !signal?.aborted ? waiting.again(error as grpc.ServiceError) : undefined;
          if (pause === undefined || !(await pausing(pause, signal)) || this.#closed) throw error;
          call = again!();
        }
      }
    } catch (error) {
      if (signal?.aborted && (error as grpc.ServiceError).code === grpc.status.CANCELLED) return;
      const failure = this.#failed(error as grpc.ServiceError);
      failed = true;
      watching?.failed(operation, failure);
      throw failure;
    } finally {
      if (!failed) watching?.answered(operation, undefined);
      signal?.removeEventListener("abort", abort);
      call.cancel();
    }
  }

  close(): void {
    this.#closed = true;
    for (const client of this.#clients.values()) client.close();
    this.#clients.clear();
  }
}

export interface Duplex {
  readonly answers: AsyncIterable<any>;
  send(request: object): Promise<void>;
  end(): Promise<void>;
  cancel(): void;
}
