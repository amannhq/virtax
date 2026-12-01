import type { Seconds } from "./cluster";
import type { Conflict, Invalid, Missing, Rfc3339 } from "./failures";
import type { ServiceName } from "./services";

export type Hook = "before-capture" | "after-start-from-point" | "after-wake";

export type Chunk = { bytes: Uint8Array };

export type Typed =
  | Chunk
  | { resize: { columns: number; rows: number } }
  | { signal: "int" | "term" | "kill" | "hup" }
  | { end: true };

export type Written = { output: Uint8Array } | { errors: Uint8Array } | { exited: { code: number } | { signal: string } };

export type Exec = {
  command: string[];
  cwd?: string;
  env?: Record<string, string>;
  user?: string;
  terminal?: { columns: number; rows: number };
  timeout?: Seconds;
};

export type Line = { at: Rfc3339; stream: "output" | "errors"; line: string };

export type NoSuchService = Missing<"the machine has no such guest service", { service: ServiceName }>;
export type NoSuchUser = Invalid<"the machine has no such user", { user: string }>;
export type ConnectionId = string;
export type InUse = Conflict<"something inside the machine listens there already">;
export type NoSuchConnection = Missing<"no such connection waits to be taken", { connection: ConnectionId }>;
export type NothingListens = Missing<"nothing listens there inside the machine">;
