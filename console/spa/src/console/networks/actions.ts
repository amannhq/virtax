import type { Network } from "@/api/types/model";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { called, counted } from "../words";

export function networkActions(network: Network, describe: () => void): (Action | "line")[] {
  const name = called(network, network.id);
  return [
    { label: "Edit name, labels and tags", does: async () => describe() },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.network.remove({ network: network.id }),
      asks: {
        title: `Remove the network ${name}?`,
        says: "The network is gone for good. It can be removed only when no machine has a net on it; unplug those nets first.",
        confirm: "Remove network",
      },
      done: `Removed the network ${name}`,
    },
  ];
}

export const forEachNetwork: ForEach<Network>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (network) => api.network.remove({ network: network.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "network", "networks")}?`,
      says: "The networks are gone for good. A network that a machine still has a net on is not removed, and the notice says which.",
      confirm: `Remove ${counted(count, "network", "networks")}`,
    }),
    done: (count) => `Removed ${counted(count, "network", "networks")}`,
  },
];
