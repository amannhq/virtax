import type { PublicPort } from "@/api/types/ingress";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";

export type PortForm = "point" | "allow" | "describe";

export function portCalled(port: PublicPort): string {
  return port.name ? port.name : `${port.address}:${port.port}/${port.protocol}`;
}

export function portActions(port: PublicPort, open: (form: PortForm) => void): (Action | "line")[] {
  const name = portCalled(port);
  return [
    { label: "Point elsewhere", does: async () => open("point") },
    { label: "Choose who may connect", does: async () => open("allow") },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Release",
      emphasis: "danger",
      does: () => api.port.release({ port: port.id }),
      asks: {
        title: `Release ${name}?`,
        says: `The port goes back to its range and every connection through it is cut. Another caller may be given ${port.address}:${port.port} afterwards, so you may not get it back.`,
        confirm: "Release port",
        typed: `${port.port}`,
      },
      done: `Released ${name}`,
    },
  ];
}

export const forEachPort: ForEach<PublicPort>[] = [
  {
    label: "Release",
    emphasis: "danger",
    each: (port) => api.port.release({ port: port.id }),
    asks: (count) => ({
      title: `Release ${counted(count, "public port", "public ports")}?`,
      says: "Each port goes back to its range and every connection through it is cut. Others may be given these ports afterwards.",
      confirm: `Release ${counted(count, "port", "ports")}`,
      typed: `${count}`,
    }),
    done: (count) => `Released ${counted(count, "public port", "public ports")}`,
  },
];
