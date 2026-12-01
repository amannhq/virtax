import type { Unavailable } from "./failures";

export type NoLeader = Unavailable<"no control node is leading right now">;

export type Usage = { load: number; cpu: number; memory: number };

export const reportEverySeconds = 10;
