import type { Missing } from "./failures";
import type { Hook } from "./init";
import type { ImageName } from "./images";
import type { MachineAddress } from "./machine";
import type { SecretRef } from "./model";

export type ServiceName = string;

export type Json = string | number | boolean | null | Json[] | { [key: string]: Json };

export type HostService = {
  name: ServiceName;
  at: MachineAddress;
  image: ImageName;
  command?: string[];
  args?: string[];
  config?: Json;
  variables?: Record<string, string | SecretRef>;
};

export type NoSuchHostService = Missing<"the configuration has no such host service", { service: ServiceName }>;
export type NoSuchGuestService = Missing<"the configuration has no such guest service", { service: ServiceName }>;
export type NoSuchCaller = Missing<"no machine on this worker has this address", { address: MachineAddress }>;

export type GuestService = {
  name: ServiceName;
  image: ImageName;
  command: string[];
  hooks: Hook[];
  keeps?: string;
};
