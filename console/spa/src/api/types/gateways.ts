import type { NodeName } from "./cluster";
import type { Conflict, Invalid, Missing } from "./failures";
import type { AddressBlock, OutsideAddress, PortNumber, RangeName } from "./ingress";
import type { MachineId } from "./machine";
import type { Described, Made } from "./model";

export type GatewayId = string;
export type SshKeyId = string;
export type PublicKey = string;
export type Fingerprint = string;

export type SshKey = {
  id: SshKeyId;
  key: PublicKey;
  fingerprint: Fingerprint;
  users?: string[];
} & Described & Made;

export type Gateway = {
  id: GatewayId;
  range: RangeName;
  address: OutsideAddress;
  port: PortNumber;
  held: NodeName;
  to?: MachineId;
  from?: AddressBlock[];
  hostKey: { key: PublicKey; fingerprint: Fingerprint };
  keys: SshKey[];
} & Described & Made;

export type NoSuchGateway = Missing<"no such gateway", { gateway: GatewayId }>;
export type NoSuchKey = Missing<"the gateway has no such key", { key: SshKeyId }>;
export type NotAKey = Invalid<"this is not a public key in OpenSSH's form">;
export type KeyTwice = Conflict<"the gateway has this key already", { key: SshKeyId }>;
