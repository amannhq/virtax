import type { DnsRecord, Zone } from "@/api/types/names";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";

export type ZoneForm = { record: DnsRecord | "new" } | "describe";

export function zoneActions(zone: Zone, open: (form: ZoneForm) => void): (Action | "line")[] {
  return [
    { label: "Add a record", does: async () => open({ record: "new" }) },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.zone.remove({ zone: zone.id }),
      asks: {
        title: `Remove the zone ${zone.domain}?`,
        says: "The cluster stops answering DNS for the zone, and every record you put in it is lost. A zone that hosts or certificates still use cannot be removed.",
        confirm: "Remove zone",
        typed: zone.domain,
      },
      done: `Removed the zone ${zone.domain}`,
    },
  ];
}

export function recordActions(zone: Zone, record: DnsRecord, open: (form: ZoneForm) => void): (Action | "line")[] {
  const mine = record.by === "caller" ? undefined : "The cluster made this record, and only the cluster changes it";
  return [
    { label: "Change", does: async () => open({ record }), off: mine },
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.zone.unset({ zone: zone.id, name: record.name, kind: record.kind }),
      asks: {
        title: `Remove the ${record.kind.toUpperCase()} record of ${record.name}?`,
        says: "The zone no longer answers with it. Resolvers that asked before may keep the old answer until its time to live runs out.",
        confirm: "Remove record",
      },
      done: `Removed the ${record.kind.toUpperCase()} record of ${record.name}`,
      off: mine,
    },
  ];
}

export function forEachRecord(zone: Zone): ForEach<DnsRecord>[] {
  return [
    {
      label: "Remove",
      emphasis: "danger",
      each: (record) => api.zone.unset({ zone: zone.id, name: record.name, kind: record.kind }),
      takes: (record) => record.by === "caller",
      asks: (count) => ({
        title: `Remove ${counted(count, "record", "records")}?`,
        says: "The zone no longer answers with them. Records the cluster made are left alone.",
        confirm: `Remove ${counted(count, "record", "records")}`,
      }),
      done: (count) => `Removed ${counted(count, "record", "records")}`,
    },
  ];
}

export const forEachZone: ForEach<Zone>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (zone) => api.zone.remove({ zone: zone.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "zone", "zones")}?`,
      says: "The cluster stops answering DNS for them, and every record you put in them is lost. Zones that hosts or certificates still use are not removed.",
      confirm: `Remove ${counted(count, "zone", "zones")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "zone", "zones")}`,
  },
];
