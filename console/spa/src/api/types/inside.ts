import type { Unavailable } from "./failures";
import type { MachineId } from "./machine";

export type Unreachable = Unavailable<"the machine's worker, or init in the machine, does not answer", { machine: MachineId }>;
