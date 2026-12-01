import type { Host } from "@/api/types/names";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";

export type HostForm = "point" | "certify" | "allow" | "describe";

export function hostActions(host: Host, open: (form: HostForm) => void): (Action | "line")[] {
  const name = host.hostname;
  const on = host.proxyProtocol === true;
  return [
    { label: "Point elsewhere", does: async () => open("point") },
    { label: "Change certificate", does: async () => open("certify"), off: host.mode === "pass" ? "A host that passes TLS through has no certificate" : undefined },
    { label: "Choose who may connect", does: async () => open("allow") },
    on
      ? {
          label: "Stop sending the PROXY header",
          does: () => api.host.proxyProtocol({ host: host.id, on: false }),
          done: `New connections to the machine behind ${name} no longer start with the PROXY header`,
        }
      : {
          label: "Send the PROXY header",
          does: () => api.host.proxyProtocol({ host: host.id, on: true }),
          asks: {
            title: `Send the PROXY header for ${name}?`,
            says: "Each new connection to the machine starts with the header of the PROXY protocol, version 2, which carries the caller's address. A machine that does not expect the header cannot read those connections. Connections already open stay as they are.",
            confirm: "Send the header",
          },
          done: `New connections to the machine behind ${name} start with the PROXY header`,
        },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.host.remove({ host: host.id }),
      asks: {
        title: `Remove ${name}?`,
        says: "The host is gone, with the records the cluster kept for its name and the certificate that was issued for it alone. Every connection through it is cut, and the name no longer reaches the machine.",
        confirm: "Remove host",
        typed: name,
      },
      done: `Removed ${name}`,
    },
  ];
}

export const forEachHost: ForEach<Host>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (host) => api.host.remove({ host: host.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "host", "hosts")}?`,
      says: "Each host is gone, with its records and the certificate issued for it alone. Every connection through them is cut.",
      confirm: `Remove ${counted(count, "host", "hosts")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "host", "hosts")}`,
  },
];
