import type { Failure } from "@/kit/failure";
import type { Connection, Ending, Stream } from "../api";
import type { Unproven } from "../types/access";
import type { NoLeader } from "../types/proposer";
import { between, copy, type World } from "./state";

export type Face = "rows" | "empty" | "failed" | "waiting";

export type Ctx = { face: () => Face; rows: World; empty: World };

export const noLeader: NoLeader = { failure: "unavailable", reason: "no control node is leading right now" };

export function world(ctx: Ctx): World {
  return ctx.face() === "empty" ? ctx.empty : ctx.rows;
}

function pause(): Promise<void> {
  return new Promise((done) => setTimeout(done, between(250, 700)));
}

const never = <T>(): Promise<T> => new Promise<T>(() => {});

export function read<T>(ctx: Ctx, work: (world: World) => T | Promise<T>): Promise<T | Unproven> {
  const face = ctx.face();
  if (face === "waiting") return never();
  return pause().then(async () => (face === "failed" ? (noLeader as unknown as T) : copy(await work(world(ctx)))));
}

export function always<T>(ctx: Ctx, work: (world: World) => T | Promise<T>): Promise<T | Unproven> {
  return pause().then(async () => copy(await work(world(ctx))));
}

export function write<T>(ctx: Ctx, work: (world: World) => T | Promise<T>): Promise<T | Unproven> {
  const face = ctx.face();
  return pause().then(async () => (face === "failed" ? (noLeader as unknown as T) : copy(await work(world(ctx)))));
}

export function until<T>(check: () => T | undefined, every = 250): Promise<T> {
  return new Promise((done) => {
    const look = (): void => {
      const found = check();
      if (found !== undefined) done(found);
      else setTimeout(look, every);
    };
    look();
  });
}

export type Out<Item, Fails extends Failure> = {
  item: (item: Item) => void;
  end: (failure?: Fails) => void;
  open: () => boolean;
  after: (ms: number, then: () => void) => void;
  every: (low: number, high: number, then: () => void) => void;
  cleanup: (then: () => void) => void;
};

export type Taking<Input> = { send?: (input: Input) => void; close?: () => void };

export function stream<Item, Input = never, Fails extends Failure = Failure>(
  ctx: Ctx,
  start: (world: World, out: Out<Item, Fails>) => Taking<Input> | void,
): Stream<Item, Input, Fails> {
  return {
    open(on) {
      const face = ctx.face();
      let live = true;
      const cleanups: (() => void)[] = [];
      const timers = new Set<ReturnType<typeof setTimeout>>();
      let taking: Taking<Input> | void = undefined;
      const stop = (): void => {
        if (!live) return;
        live = false;
        for (const timer of timers) clearTimeout(timer);
        for (const cleanup of cleanups) cleanup();
        taking?.close?.();
      };
      const finish = (ending: Ending<Fails>): void => {
        if (!live) return;
        stop();
        on.end(ending);
      };
      const out: Out<Item, Fails> = {
        item: (item) => {
          if (live) on.item(copy(item));
        },
        end: (failure) => finish(failure ? { failure: copy(failure) } : {}),
        open: () => live,
        after: (ms, then) => {
          const timer = setTimeout(() => {
            timers.delete(timer);
            if (live) then();
          }, ms);
          timers.add(timer);
        },
        every: (low, high, then) => {
          const next = (): void => out.after(between(low, high), () => {
            then();
            next();
          });
          next();
        },
        cleanup: (then) => cleanups.push(then),
      };
      const queued: Input[] = [];
      if (face !== "waiting") {
        out.after(between(120, 400), () => {
          if (face === "failed") {
            finish({ failure: noLeader as unknown as Fails });
            return;
          }
          taking = start(world(ctx), out);
          for (const input of queued.splice(0)) taking?.send?.(input);
        });
      }
      const connection: Connection<Input> = {
        send: (input) => {
          if (!live) return;
          if (taking) taking.send?.(input);
          else queued.push(input);
        },
        close: stop,
      };
      return connection;
    },
  };
}
