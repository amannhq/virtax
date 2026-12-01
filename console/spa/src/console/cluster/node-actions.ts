import type { Member } from "@/api/types/cluster";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";

const onlyWorkers = "Only a worker can be drained, undrained, excluded or included; an ingress node only serves or leaves";

export function nodeActions(member: Member): (Action | "line")[] {
  const node = member.name;
  const worker = member.kind === "worker" ? member : undefined;
  return [
    {
      label: "Exclude",
      does: () => api.cluster.exclude({ node }),
      done: `Excluded ${node}: no new machines are placed on it`,
      off: !worker ? onlyWorkers : worker.placement === "excluded" ? "It is already excluded" : undefined,
    },
    {
      label: "Include",
      does: () => api.cluster.include({ node }),
      done: `Included ${node}: new machines may be placed on it again`,
      off: !worker ? onlyWorkers : worker.placement === "included" ? "It is already included" : undefined,
    },
    "line",
    {
      label: "Drain",
      emphasis: "danger",
      does: () => api.cluster.drain({ node }),
      asks: {
        title: `Drain ${node}?`,
        says: "The worker takes no new machines and moves its machines to other workers without stopping them. Undrain does not bring them back.",
        confirm: "Drain worker",
      },
      done: `${node} is draining`,
      off: !worker ? onlyWorkers : worker.membership !== "serving" ? "It is already draining or drained" : undefined,
    },
    {
      label: "Undrain",
      does: () => api.cluster.undrain({ node }),
      done: `${node} serves again and takes new machines`,
      off: !worker ? onlyWorkers : worker.membership === "serving" ? "It is serving already" : undefined,
    },
    {
      label: "Leave the cluster",
      emphasis: "danger",
      does: () => api.cluster.leave({ node }),
      asks: {
        title: `Take ${node} out of the cluster?`,
        says:
          member.kind === "ingress"
            ? "The ingress node leaves at once. Its connections are cut, and its outside addresses are held by no node until another names them."
            : "The worker stops being a member. It has no machines left, so nothing stops; to come back it has to join again.",
        confirm: "Take out of the cluster",
        typed: `${node}`,
      },
      done: `${node} left the cluster`,
      off: worker && worker.membership !== "drained" ? "Drain the worker first: only a drained worker can leave" : undefined,
    },
  ];
}

export const forEachNode: ForEach<Member>[] = [
  {
    label: "Exclude",
    each: (member) => api.cluster.exclude({ node: member.name }),
    takes: (member) => member.kind === "worker" && member.placement === "included",
    done: (count) => `Excluded ${counted(count, "worker", "workers")}`,
  },
  {
    label: "Include",
    each: (member) => api.cluster.include({ node: member.name }),
    takes: (member) => member.kind === "worker" && member.placement === "excluded",
    done: (count) => `Included ${counted(count, "worker", "workers")}`,
  },
  {
    label: "Drain",
    emphasis: "danger",
    each: (member) => api.cluster.drain({ node: member.name }),
    takes: (member) => member.kind === "worker" && member.membership === "serving",
    asks: (count) => ({
      title: `Drain ${counted(count, "worker", "workers")}?`,
      says: "Each worker moves its machines to the other workers without stopping them. Make sure those have room.",
      confirm: `Drain ${counted(count, "worker", "workers")}`,
    }),
    done: (count) => `${counted(count, "worker is", "workers are")} draining`,
  },
  {
    label: "Undrain",
    each: (member) => api.cluster.undrain({ node: member.name }),
    takes: (member) => member.kind === "worker" && member.membership !== "serving",
    done: (count) => `${counted(count, "worker serves", "workers serve")} again`,
  },
];
