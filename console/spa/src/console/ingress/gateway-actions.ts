import type { Gateway } from "@/api/types/gateways";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";

export type GatewayForm = "point" | "allow" | "authorize" | "describe";

export function gatewayCalled(gateway: Gateway): string {
  return gateway.name ? gateway.name : `${gateway.address}:${gateway.port}`;
}

export function gatewayActions(gateway: Gateway, open: (form: GatewayForm) => void): (Action | "line")[] {
  const name = gatewayCalled(gateway);
  return [
    { label: "Add a key", does: async () => open("authorize") },
    { label: "Point at another machine", does: async () => open("point") },
    { label: "Choose who may connect", does: async () => open("allow") },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Point at nothing",
      emphasis: "danger",
      does: () => api.gateway.point({ gateway: gateway.id }),
      asks: {
        title: `Point ${name} at nothing?`,
        says: "Every sign-in is refused from now on, and the sessions open in the machine are ended. The gateway keeps its port, its host key and its keys, so it can be pointed at a machine again.",
        confirm: "Point at nothing",
      },
      done: `${name} points at nothing`,
      off: gateway.to === undefined ? "It points at nothing already" : undefined,
    },
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.gateway.remove({ gateway: gateway.id }),
      asks: {
        title: `Remove ${name}?`,
        says: `The gateway is gone with its host key and its keys, its sessions are ended, and ${gateway.address}:${gateway.port} goes back to its range. A new gateway gets a new host key, which clients that knew this one will not trust.`,
        confirm: "Remove gateway",
        typed: `${gateway.port}`,
      },
      done: `Removed ${name}`,
    },
  ];
}

export const forEachGateway: ForEach<Gateway>[] = [
  {
    label: "Point at nothing",
    emphasis: "danger",
    each: (gateway) => api.gateway.point({ gateway: gateway.id }),
    takes: (gateway) => gateway.to !== undefined,
    asks: (count) => ({
      title: `Point ${counted(count, "gateway", "gateways")} at nothing?`,
      says: "Every sign-in at them is refused from now on, and their open sessions are ended. They keep their ports, host keys and keys.",
      confirm: `Point ${counted(count, "gateway", "gateways")} at nothing`,
    }),
    done: (count) => `${counted(count, "gateway points", "gateways point")} at nothing`,
  },
  {
    label: "Remove",
    emphasis: "danger",
    each: (gateway) => api.gateway.remove({ gateway: gateway.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "gateway", "gateways")}?`,
      says: "Each gateway is gone with its host key and its keys, its sessions are ended, and its port goes back to its range.",
      confirm: `Remove ${counted(count, "gateway", "gateways")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "gateway", "gateways")}`,
  },
];
