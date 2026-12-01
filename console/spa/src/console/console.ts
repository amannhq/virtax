import type { Api, Connection, Ending, Stream } from "@/api/api";
import { fakeApi, type Face } from "@/api/fake";
import { streaming } from "@/api/streaming";
import type { Person } from "@/api/types/access";
import { fail, type Failure } from "@/kit/failure";

export type Unproven = Failure<"forbidden", "the call does not prove who is calling">;
type Signed = { person: Person; until: string };

export const faked: boolean = import.meta.env.VITE_FAKE === "1" || (import.meta.env.DEV && localStorage.getItem("virtax.fake") !== "off");

export function face(): Face {
  const kept = localStorage.getItem("virtax.face");
  return kept === "empty" || kept === "failed" || kept === "waiting" ? kept : "rows";
}

function base64(bytes: Uint8Array): string {
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text);
}

export function wire(value: unknown): string {
  return JSON.stringify(value ?? {}, (_, item: unknown) => (item instanceof Uint8Array ? base64(item) : item));
}

function unbase64(text: string): Uint8Array {
  const raw = atob(text);
  const bytes = new Uint8Array(raw.length);
  for (let at = 0; at < raw.length; at++) bytes[at] = raw.charCodeAt(at);
  return bytes;
}

const bytesEverywhere = new Set(["bytes", "output", "errors"]);
const bytesInFiles = new Set(["bytes", "name", "path", "symlink", "removed"]);

export function unwired(area: string, value: unknown): unknown {
  const names = area === "fs" ? bytesInFiles : bytesEverywhere;
  const walk = (item: unknown): unknown => {
    if (Array.isArray(item)) return item.map(walk);
    if (item === null || typeof item !== "object") return item;
    const out: Record<string, unknown> = {};
    for (const [name, inner] of Object.entries(item)) out[name] = typeof inner === "string" && names.has(name) ? unbase64(inner) : walk(inner);
    return out;
  };
  return walk(value);
}

async function drained(request: unknown): Promise<unknown> {
  if (typeof request !== "object" || request === null) return request;
  const out: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(request)) {
    if (value !== null && typeof value === "object" && Symbol.asyncIterator in value) {
      const chunks: Uint8Array[] = [];
      for await (const chunk of value as AsyncIterable<Uint8Array | { bytes: Uint8Array }>) chunks.push(chunk instanceof Uint8Array ? chunk : chunk.bytes);
      const whole = new Uint8Array(chunks.reduce((sum, chunk) => sum + chunk.length, 0));
      let at = 0;
      for (const chunk of chunks) {
        whole.set(chunk, at);
        at += chunk.length;
      }
      out[name] = whole;
    } else out[name] = value;
  }
  return out;
}

async function post<Answer>(operation: string, body: unknown): Promise<Answer | Failure> {
  try {
    const response = await fetch(`/console/${operation}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: wire(body),
      credentials: "same-origin",
    });
    const text = await response.text();
    const answer: unknown = text === "" ? {} : JSON.parse(text);
    return answer as Answer | Failure;
  } catch (error) {
    return fail("unavailable", "the console cannot be reached", { error: String(error) });
  }
}

const fakeSession = {
  get signedIn() {
    return localStorage.getItem("virtax.signedOut") !== "yes";
  },
  set signedIn(on: boolean) {
    if (on) localStorage.removeItem("virtax.signedOut");
    else localStorage.setItem("virtax.signedOut", "yes");
  },
};

const fakePerson: Person = { id: "p-7f3a9c2e", email: "laur@boxd.sh", name: "Laurentiu Ciobanu" } as Person;

export const asked = {
  signIn: async (): Promise<{ at: string } | Failure> => {
    if (faked) return { at: `${location.origin}/?code=fake&state=fake` };
    return post("signIn", {});
  },
  signedIn: async (request: { answer: string }): Promise<Signed | Failure> => {
    if (faked) {
      fakeSession.signedIn = true;
      return { person: fakePerson, until: new Date(Date.now() + 30 * 86400_000).toISOString() };
    }
    return post("signedIn", request);
  },
  signOut: async (): Promise<{ signedOut: string } | Failure> => {
    if (faked) {
      fakeSession.signedIn = false;
      return { signedOut: fakePerson.id };
    }
    return post("signOut", {});
  },
  proving: async (): Promise<{ proving: "sessions" | "key" } | Failure> => {
    if (faked) return { proving: localStorage.getItem("virtax.proving") === "key" ? "key" : "sessions" };
    return post("proving", {});
  },
  ask: async (request: { area: string; operation: string; request: unknown }): Promise<unknown> => unwired(request.area, await post("ask", { ...request, request: await drained(request.request) })),
};

function follow<Item, Input>(area: string, operation: string, request: unknown): Stream<Item, Input> {
  return {
    open(on) {
      const query = new URLSearchParams({ area, operation, request: wire(request) });
      const scheme = location.protocol === "https:" ? "wss:" : "ws:";
      const socket = new WebSocket(`${scheme}//${location.host}/live/follow?${query}`);
      let ended = false;
      let waiting: Input[] = [];
      const end = (ending: Ending) => {
        if (ended) return;
        ended = true;
        on.end(ending);
      };
      socket.onopen = () => {
        for (const input of waiting) socket.send(wire(input));
        waiting = [];
      };
      socket.onmessage = (message) => {
        const item: unknown = unwired(area, JSON.parse(String(message.data)));
        if (typeof item === "object" && item !== null && "failure" in item && "reason" in item) end({ failure: item as Failure });
        else on.item(item as Item);
      };
      socket.onerror = () => end({ failure: fail("unavailable", "the connection to the console broke") });
      socket.onclose = () => end({});
      const connection: Connection<Input> = {
        send: (input) => {
          if (socket.readyState === WebSocket.OPEN) socket.send(wire(input));
          else waiting.push(input);
        },
        close: () => {
          ended = true;
          socket.close();
        },
      };
      return connection;
    },
  };
}

function realApi(): Api {
  return new Proxy({} as Api, {
    get(_, area: string) {
      const streams: readonly string[] = (streaming as Record<string, readonly string[] | undefined>)[area] ?? [];
      return new Proxy(
        {},
        {
          get(_, operation: string) {
            if (streams.includes(operation)) return (request: unknown) => follow(area, operation, request);
            return (request: unknown) => asked.ask({ area, operation, request: request ?? {} });
          },
        },
      );
    },
  });
}

function signedFake(): Api {
  const inner = fakeApi(face);
  const always = fakeApi(() => "rows");
  return new Proxy(inner, {
    get(target, area: string) {
      const operations = target[area as keyof Api] as unknown as Record<string, (request: unknown) => unknown>;
      if (area === "access") {
        return new Proxy(operations, {
          get(of, operation: string) {
            const steady = always.access as unknown as Record<string, (request: unknown) => unknown>;
            if (operation === "provider") return steady[operation];
            if (!fakeSession.signedIn) return async () => fail("forbidden", "the call does not prove who is calling");
            return operation === "me" ? steady[operation] : of[operation];
          },
        });
      }
      return operations;
    },
  });
}

export const api: Api = faked ? signedFake() : realApi();
