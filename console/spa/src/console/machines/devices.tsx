import type { Placed } from "@/api/types/cluster";
import { bootBlock, type BlockDevice, type Egress, type NetDevice } from "@/api/types/model";
import { Button } from "@/ui/button";
import { CopyText } from "@/ui/copy";
import { Section } from "@/ui/section";
import { DataTable, type Column } from "@/ui/table";
import { api } from "../console";
import { go } from "../places";
import { called } from "../words";
import { doing } from "./actions";

export function egressWords(egress: Egress | undefined): string {
  if (egress === undefined || egress === true) return "Everything";
  if (egress === false) return "Nothing";
  return `${egress.length} ${egress.length === 1 ? "rule" : "rules"}`;
}

const blockId = (block: BlockDevice) => block.name;
const netId = (net: NetDevice) => net.name;
const asTheMachineHasThem = () => {};

function Quiet({ words, does }: { words: string; does: () => void }) {
  return (
    <span className="-ml-m inline-flex">
      <Button emphasis="quiet" size="small" does={does}>
        {words}
      </Button>
    </span>
  );
}

export function Devices({ machine }: { machine: Placed }) {
  const name = called(machine, machine.id);
  const blocks = machine.shape.devices.filter((device): device is BlockDevice => device.kind === "block").sort((a, b) => Number(b.name === bootBlock) - Number(a.name === bootBlock));
  const nets = machine.shape.devices.filter((device): device is NetDevice => device.kind === "net");
  const oci = machine.shape.kind === "oci";
  const plug = () => doing(machine.id, "plug", "devices");

  const blockColumns: Column<BlockDevice>[] = [
    { heading: "Name", shows: (block) => (block.name === bootBlock ? `${block.name} (it starts from this one)` : block.name), waits: "word", mono: true },
    { heading: "Disk", shows: (block) => <Quiet words={block.disk} does={() => go({ at: "disks", open: block.disk })} />, waits: "id", mono: true },
    ...(oci ? [{ heading: "Mounted at", shows: (block: BlockDevice) => block.mountAt ?? (block.name === bootBlock ? "/" : "Not mounted"), waits: "word" as const, mono: true }] : []),
  ];

  const netColumns: Column<NetDevice>[] = [
    { heading: "Name", shows: (net) => net.name, waits: "word", mono: true },
    { heading: "Network", shows: (net) => <Quiet words={net.network} does={() => go({ at: "networks", open: net.network })} />, waits: "id", mono: true },
    { heading: "Address", shows: (net) => net.address && <CopyText value={net.address} />, waits: "id", mono: true },
    { heading: "May send out", shows: (net) => egressWords(net.egress), waits: "word" },
    { heading: "Names", shows: (net) => (net.names ?? []).join(", "), waits: "word", mono: true },
  ];

  return (
    <div className="flex flex-col">
      <Section
        title="Disks"
        says="Each disk the machine has, by the name it has in the machine. A disk is a thing of its own and outlives the machine."
        actions={
          <Button size="small" does={plug}>
            Plug in a disk or a net
          </Button>
        }
      >
        <DataTable<BlockDevice>
          rows={{ state: "ready", value: blocks }}
          noun={["disk", "disks"]}
          id={blockId}
          order={{ by: "Name", going: "up" }}
          sort={asTheMachineHasThem}
          columns={blockColumns}
          actions={(block) => [
            {
              label: "Unplug",
              emphasis: "danger",
              does: () => api.machine.unplug({ machine: machine.id, name: block.name }),
              asks: {
                title: `Unplug ${block.name} from ${name}?`,
                says: "A running machine sees the disk go at once, so anything inside still using it fails. The disk itself stays, with what was written to it.",
                confirm: "Unplug disk",
              },
              done: `Unplugged ${block.name} from ${name}`,
              off: block.name === bootBlock ? "A machine cannot lose the disk it starts from" : undefined,
            },
          ]}
          empty={{ title: "No disks", says: "Every machine has at least the disk it starts from." }}
          again={asTheMachineHasThem}
        />
      </Section>
      <Section title="Nets" says="Each network card the machine has: the network it is on, its address, what it may send to the outside, and the names other machines on its network find it by.">
        <DataTable<NetDevice>
          rows={{ state: "ready", value: nets }}
          noun={["net", "nets"]}
          id={netId}
          order={{ by: "Name", going: "up" }}
          sort={asTheMachineHasThem}
          columns={netColumns}
          actions={(net) => [
            { label: "Change what it may send out", does: async () => doing(machine.id, { egress: net.name }, "devices") },
            { label: "Change its names", does: async () => doing(machine.id, { names: net.name }, "devices") },
            "line",
            {
              label: "Unplug",
              emphasis: "danger",
              does: () => api.machine.unplug({ machine: machine.id, name: net.name }),
              asks: {
                title: `Unplug ${net.name} from ${name}?`,
                says: "A running machine sees the network card go at once, with every connection on it. Its address is free again, and the public ports and hosts that point at this net reach nothing.",
                confirm: "Unplug net",
              },
              done: `Unplugged ${net.name} from ${name}`,
            },
          ]}
          empty={{ title: "No nets", says: "The machine has no network card: nothing reaches it over a network, and it reaches nothing. Plug in a net to put it on a network.", first: { label: "Plug in a net", does: plug } }}
          again={asTheMachineHasThem}
        />
      </Section>
    </div>
  );
}
