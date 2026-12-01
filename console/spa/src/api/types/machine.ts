import type { Conflict, Invalid, Missing, Unavailable } from "./failures";

export type MachineId = string;
export type BlockName = string;
export type NetName = string;
export type Bytes = number;
export type Architecture = "x86-64" | "arm64";
export type HostFile = string;
export type VolumeName = string;
export type MachineAddress = string;

export type Block = { name: BlockName; volume: VolumeName };
export type Net = { name: NetName; address: MachineAddress };

export type Boot = { by: "kernel" } | { by: "firmware" };

export type Machine = {
  id: MachineId;
  cpus: number;
  memory: Bytes;
  most: { cpus: number; memory: Bytes };
  blocks: [Block, ...Block[]];
  boot: Boot & { block: BlockName };
  nets: Net[];
};

export type Phase = "stopped" | "running" | "paused" | "hibernated";

export type NoBootBlock = Invalid<"the boot block is not one of the machine's blocks", { block: BlockName }>;
export type NoSuchMachine = Missing<"no such machine", { machine: MachineId }>;
export type CannotStart = Unavailable<"the machine cannot be built on this worker", { why: string }>;
export type CannotSave = Unavailable<"the machine's state cannot be taken now", { why: string }>;
export type WrongPhase = Conflict<"the machine cannot do this in the phase it is in", { phase: Phase }>;
export type NameInUse = Conflict<"the machine has a block or a net of this name already", { name: BlockName | NetName }>;
export type NoSuchDevice = Missing<"the machine has no block or net of this name", { name: BlockName | NetName }>;
export type OverMost = Invalid<"more than the machine can be grown to", { most: { cpus: number; memory: Bytes } }>;
export type WrongFittings = Invalid<"what the machine was handed to start from does not match the way it boots">;
export type NoTap = Invalid<"a net of the machine was given no tap", { net: NetName }>;
export type BootBlockStays = Conflict<"a machine cannot lose the block it starts from", { block: BlockName }>;
