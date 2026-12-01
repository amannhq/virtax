import { useState } from "react";
import type { BlockName, NetName } from "@/api/types/machine";
import type { BlockDevice, Device, DiskId, Egress, NetDevice, Network, NetworkId } from "@/api/types/model";
import { AddButton, RemoveButton } from "@/ui/button";
import { ListField } from "@/ui/list-field";
import { SelectField } from "@/ui/select-field";
import { TextField } from "@/ui/text-field";
import { NewDisk } from "../disks/new";
import { NewNetwork } from "../networks/new";
import { called } from "../words";
import { useFreeDisks, useNetworks, type Draft, type LinedUp } from "./draft";
import { EgressField } from "./egress-field";
import { namesHint } from "./names";

type Change = { draft: Draft; set: (next: Draft) => void };

const nets = (devices: Device[]): NetDevice[] => devices.filter((device): device is NetDevice => device.kind === "net");
const blocks = (devices: Device[]): BlockDevice[] => devices.filter((device): device is BlockDevice => device.kind === "block");

function sends(egress: Egress | undefined): string {
  if (egress === undefined || egress === true) return "may send anywhere";
  if (egress === false) return "may send nothing";
  return `may send by ${egress.length} ${egress.length === 1 ? "rule" : "rules"}`;
}

function useMakingNetwork(): [boolean, (on: boolean) => void] {
  return useState(false);
}

export function FirstNetwork({ draft, set }: Change) {
  const networks = useNetworks();
  const [making, setMaking] = useMakingNetwork();
  const first = nets(draft.devices)[0];
  const choose = (network: NetworkId | undefined) => {
    const others = draft.devices.filter((device) => device !== first);
    if (network === undefined) return set({ ...draft, devices: others });
    const net: NetDevice = first ? { ...first, network } : { kind: "net", name: "eth0" as NetName, network, egress: true };
    const at = first ? draft.devices.indexOf(first) : draft.devices.length;
    const devices = [...draft.devices];
    if (first) devices[at] = net;
    else devices.push(net);
    set({ ...draft, devices });
  };
  return (
    <>
      <SelectField<NetworkId>
        label="Network"
        shape="menu"
        none="No network"
        options={networks.map((network) => ({ value: network.id, label: called(network, network.id) }))}
        chosen={first?.network}
        choose={choose}
        make={{ label: "New network", does: () => setMaking(true) }}
        hint={first ? `${first.name} gets an address on it. Everything else about nets is under Networking.` : "Without a network it reaches nothing, and nothing reaches it."}
      />
      {making && (
        <NewNetwork
          made={(network) => {
            setMaking(false);
            choose(network.id);
          }}
          close={() => setMaking(false)}
        />
      )}
    </>
  );
}

export function disksNow(draft: Draft): string {
  const own = blocks(draft.devices).map((block) => (block.mountAt ? `${block.name} at ${block.mountAt}` : block.name));
  const pointBlocks = draft.origin === "point" ? draft.linedUp.filter((device): device is Extract<LinedUp, { kind: "block" }> => device.kind === "block") : [];
  const fromPoint: string[] = [];
  if (draft.origin === "point") {
    const all = [draft.boot.by === "same" ? "same" : "copy", ...pointBlocks.map((block) => block.use)];
    const copies = all.filter((use) => use === "copy").length;
    const same = all.length - copies;
    fromPoint.push(same === 0 ? "Copies of the point's disks" : copies === 0 ? "The disks the point was taken of" : `${copies} ${copies === 1 ? "copy" : "copies"}, ${same} the ${same === 1 ? "disk" : "disks"} the point was taken of`);
  }
  const line = own.length === 0 ? "Boot disk only" : `Boot disk and ${own.join(", ")}`;
  return [...fromPoint, line].join("; ");
}

function sameOrCopy(label: string, chosen: "copy" | "same", choose: (use: "copy" | "same") => void, hint?: string) {
  return (
    <SelectField<"copy" | "same">
      label={label}
      shape="segments"
      options={[
        { value: "copy", label: "A copy of the point's" },
        { value: "same", label: "The disk it was taken of" },
      ]}
      chosen={chosen}
      choose={(use) => use && choose(use)}
      hint={hint}
    />
  );
}

export function DiskFields({ draft, set }: Change) {
  const disks = useFreeDisks();
  const [making, setMaking] = useState<BlockDevice | undefined>(undefined);
  const own = blocks(draft.devices);
  const lined = (at: number, next: LinedUp) => set({ ...draft, linedUp: draft.linedUp.map((device, here) => (here === at ? next : device)) });
  const change = (block: BlockDevice, next: BlockDevice) => set({ ...draft, devices: draft.devices.map((device) => (device === block ? next : device)) });
  return (
    <div className="flex flex-col gap-l">
      {draft.origin === "point" && (
        <div className="flex flex-col gap-l">
          {sameOrCopy(
            "Boot disk",
            draft.boot.by === "same" ? "same" : "copy",
            (use) => set({ ...draft, boot: use === "same" ? { by: "same" } : { by: "copy" } }),
            "A copy shares the point's contents and copies no data. The disk itself can be used only when nothing has written to it since.",
          )}
          {draft.linedUp.map((device, at) => device.kind === "block" && <div key={device.name}>{sameOrCopy(`Disk ${device.name}`, device.use, (use) => lined(at, { ...device, use }))}</div>)}
        </div>
      )}
      {own.map((block, at) => (
        <div key={at} className="flex flex-wrap items-end gap-s">
          <div className="w-[140px]">
            <TextField label="Name" holds={block.name} set={(name) => change(block, { ...block, name: name as BlockName })} mono />
          </div>
          <div className="min-w-[200px] flex-1">
            <SelectField<DiskId>
              label="Disk"
              shape="menu"
              options={disks.map((disk) => ({ value: disk.id, label: called(disk, disk.id) }))}
              chosen={block.disk === "" ? undefined : block.disk}
              choose={(disk) => disk && change(block, { ...block, disk })}
              make={{ label: "New disk", does: () => setMaking(block) }}
            />
          </div>
          {draft.origin === "oci" && (
            <div className="w-[180px]">
              <TextField label="Mount at" holds={block.mountAt ?? ""} set={(mountAt) => change(block, { ...block, mountAt: mountAt || undefined })} example="/data" optional mono />
            </div>
          )}
          <div className="flex h-control items-center">
            <RemoveButton does={() => set({ ...draft, devices: draft.devices.filter((device) => device !== block) })} />
          </div>
        </div>
      ))}
      <div>
        <AddButton does={() => set({ ...draft, devices: [...draft.devices, { kind: "block", name: `data${own.length + 1}` as BlockName, disk: "" as DiskId }] })}>Add a disk</AddButton>
      </div>
      {making && (
        <NewDisk
          made={(disk) => {
            change(making, { ...making, disk: disk.id });
            setMaking(undefined);
          }}
          close={() => setMaking(undefined)}
        />
      )}
    </div>
  );
}

export function netsNow(draft: Draft, networks: Network[]): string {
  const name = (id: NetworkId) => {
    const network = networks.find((one) => one.id === id);
    return network ? called(network, id) : id;
  };
  const all = [
    ...(draft.origin === "point" ? draft.linedUp.filter((device): device is Extract<LinedUp, { kind: "net" }> => device.kind === "net") : []),
    ...nets(draft.devices),
  ];
  if (all.length === 0) return "No net, so nothing reaches it";
  if (all.length === 1) {
    const net = all[0];
    return `${net.name} on ${name(net.network)}${net.address ? ` at ${net.address}` : ""}, ${sends(net.egress)}`;
  }
  return all.map((net) => `${net.name} on ${name(net.network)}`).join(", ");
}

export function NetFields({ draft, set }: Change) {
  const networks = useNetworks();
  const [making, setMaking] = useState<((network: NetworkId) => void) | undefined>(undefined);
  const own = nets(draft.devices);
  const lined = (at: number, next: LinedUp) => set({ ...draft, linedUp: draft.linedUp.map((device, here) => (here === at ? next : device)) });
  const change = (net: NetDevice, next: NetDevice) => set({ ...draft, devices: draft.devices.map((device) => (device === net ? next : device)) });
  const offered = networks.map((network) => ({ value: network.id, label: called(network, network.id) }));
  const makeThen = (then: (network: NetworkId) => void) => ({ label: "New network", does: () => setMaking(() => then) });
  return (
    <div className="flex flex-col gap-l">
      {draft.linedUp.map(
        (device, at) =>
          device.kind === "net" && (
            <div key={device.name} className="grid grid-cols-2 gap-m">
              <SelectField<NetworkId> label={`${device.name}: network`} shape="menu" options={offered} chosen={device.network} choose={(network) => network && lined(at, { ...device, network })} make={makeThen((network) => lined(at, { ...device, network }))} />
              <TextField label={`${device.name}: address`} holds={device.address ?? ""} set={(address) => lined(at, { ...device, address: address || undefined })} example="Picked for you" optional mono />
            </div>
          ),
      )}
      {own.map((net, at) => (
        <div key={at} className="flex flex-col gap-m">
          <div className="flex flex-wrap items-end gap-s">
            <div className="w-[140px]">
              <TextField label="Name" holds={net.name} set={(name) => change(net, { ...net, name: name as NetName })} mono />
            </div>
            <div className="min-w-[200px] flex-1">
              <SelectField<NetworkId> label="Network" shape="menu" options={offered} chosen={net.network} choose={(network) => network && change(net, { ...net, network })} make={makeThen((network) => change(net, { ...net, network }))} />
            </div>
            <div className="w-[180px]">
              <TextField label="Address" holds={net.address ?? ""} set={(address) => change(net, { ...net, address: address || undefined })} example="Picked for you" optional mono />
            </div>
            <div className="flex h-control items-center">
              <RemoveButton does={() => set({ ...draft, devices: draft.devices.filter((device) => device !== net) })} />
            </div>
          </div>
          <EgressField holds={net.egress} set={(egress) => change(net, { ...net, egress })} />
          <ListField
            label="Names on its network"
            holds={net.names ?? []}
            set={(names) => change(net, { ...net, names: names.length > 0 ? names : undefined })}
            add="Add a name"
            example="db"
            hint={namesHint}
            optional
            mono
          />
        </div>
      ))}
      <div>
        <AddButton
          does={() => {
            const network = own[0]?.network ?? networks[0]?.id;
            if (network === undefined) return;
            set({ ...draft, devices: [...draft.devices, { kind: "net", name: `eth${own.length}` as NetName, network, egress: true }] });
          }}
        >
          Add a net
        </AddButton>
      </div>
      {making && (
        <NewNetwork
          made={(network) => {
            making(network.id);
            setMaking(undefined);
          }}
          close={() => setMaking(undefined)}
        />
      )}
    </div>
  );
}
