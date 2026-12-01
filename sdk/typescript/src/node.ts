import type { Bytes, Cancel, NodeName } from "./common.js";
import type { Machine } from "./machine.js";

export type NodeKind = "control" | "ingress" | "worker";
export type Membership = "serving" | "draining" | "drained";

export type Health = "alive" | "dead";

export interface Usage {
  readonly load: number;
  readonly cpu: number;
  readonly memory: Bytes;
  readonly memoryTotal?: Bytes;
  readonly machines?: number;
  readonly at?: Date;
}

export interface Node {
  readonly kind: NodeKind;
  readonly name: NodeName;
  readonly at: string;
  readonly membership?: Membership;
  readonly leading?: boolean;
  readonly usage?: Usage;
  readonly health?: Health;
  readonly placement?: "included" | "excluded";
  readonly addresses?: readonly string[];
  /** The build of virtax the node runs, once it has said. */
  readonly build?: string;
}

export interface Version {
  /** The build the control node that answered runs. */
  readonly build: string;
  /** The nodes that run another build, if any. */
  readonly differing: readonly NodeName[];
}

export interface Nodes {
  list(options?: { kind?: NodeKind; membership?: Membership }): Promise<Node[]>;
  get(node: NodeName): Promise<Node>;
  machines(node: NodeName): Promise<Machine[]>;

  join(node: { kind: Exclude<NodeKind, "control">; name: NodeName; at: string }): Promise<Node>;
  drain(node: NodeName, options?: { wait?: boolean } & Cancel): Promise<Node>;
  undrain(node: NodeName): Promise<Node>;
  exclude(node: NodeName): Promise<Node>;
  include(node: NodeName): Promise<Node>;
  leave(node: NodeName): Promise<void>;
}

export interface Cluster {
  leadership(options?: Cancel): AsyncIterable<Node>;
  leader(): Promise<Node>;
  /** The build the cluster runs, and the nodes that run another one. */
  version(): Promise<Version>;
}
