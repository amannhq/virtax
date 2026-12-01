import type { GuestService, HostService } from "@/api/types/services";
import { CopyText } from "@/ui/copy";
import { PageHeading } from "@/ui/page-heading";
import { DataTable, type Order } from "@/ui/table";
import { Tabs } from "@/ui/tabs";
import { api } from "../console";
import { Behind, useKept } from "../current";
import { go, replace, type Narrowed, type Place } from "../places";
import { GuestServiceSheet } from "./guest-service";
import { HostServiceSheet } from "./host-service";

type Here = Extract<Place, { at: "services" }>;
type Kind = "host" | "guest";

export function Services({ place }: { place: Here }) {
  const asked = place.narrowed?.more?.tab;
  const tab: Kind = place.open ? ("guest" in place.open ? "guest" : "host") : asked === "guest" ? "guest" : "host";
  const order: Order = place.narrowed?.sort ? { by: place.narrowed.sort, going: place.narrowed.going ?? "up" } : { by: "Name", going: "up" };
  const hosts = useKept(() => api.hostService.list({}), [], []);
  const guests = useKept(() => api.guestService.list({}), [], []);
  const kept = (next: Kind): Narrowed | undefined => (next === "guest" ? { more: { tab: "guest" } } : undefined);
  const sorted = (next: Order): Narrowed => ({ ...kept(tab), sort: next.by, going: next.going });

  return (
    <div className="flex flex-col">
      <PageHeading
        title="Services"
        says="Programs added through the cluster's configuration. Host services run on every worker; guest services run inside oci machines."
      />
      <div className="flex flex-col gap-l">
        <Tabs<Kind>
          tabs={[
            { key: "host", label: "Host services", count: hosts.state === "ready" ? hosts.value.hostServices.length : undefined },
            { key: "guest", label: "Guest services", count: guests.state === "ready" ? guests.value.guestServices.length : undefined },
          ]}
          current={tab}
          choose={(next) => replace({ at: "services", narrowed: kept(next) })}
        />
        {tab === "host" ? (
          <div className="flex flex-col">
            <Behind since={hosts.behind} />
            <DataTable<HostService>
              rows={hosts.state === "ready" ? { ...hosts, value: hosts.value.hostServices } : hosts}
              noun={["host service", "host services"]}
              id={(service) => service.name}
              columns={[
                { heading: "Name", shows: (service) => service.name, sorts: (service) => service.name, waits: "word", mono: true },
                { heading: "Address", shows: (service) => <CopyText value={service.at} />, sorts: (service) => service.at, waits: "id", mono: true },
                { heading: "Image", shows: (service) => service.image, sorts: (service) => service.image, waits: "line", mono: true },
              ]}
              order={order}
              sort={(next) => replace({ ...place, narrowed: sorted(next) })}
              open={(service) => go({ at: "services", open: { host: service.name }, narrowed: place.narrowed })}
              empty={{
                title: "No host services",
                says: "A program every worker runs beside its machines, reached at the same address everywhere. Added in the cluster's configuration.",
              }}
              again={hosts.again}
            />
          </div>
        ) : (
          <div className="flex flex-col">
            <Behind since={guests.behind} />
            <DataTable<GuestService>
              rows={guests.state === "ready" ? { ...guests, value: guests.value.guestServices } : guests}
              noun={["guest service", "guest services"]}
              id={(service) => service.name}
              columns={[
                { heading: "Name", shows: (service) => service.name, sorts: (service) => service.name, waits: "word", mono: true },
                { heading: "Image", shows: (service) => service.image, sorts: (service) => service.image, waits: "line", mono: true },
                { heading: "Told about", shows: (service) => (service.hooks.length === 0 ? "nothing" : service.hooks.join(", ")), waits: "word" },
              ]}
              order={order}
              sort={(next) => replace({ ...place, narrowed: sorted(next) })}
              open={(service) => go({ at: "services", open: { guest: service.name }, narrowed: place.narrowed })}
              empty={{
                title: "No guest services",
                says: "A program virtax runs inside an oci machine, reached through the cluster without opening a port. Added in the configuration.",
              }}
              again={guests.again}
            />
          </div>
        )}
      </div>
      {place.open && "host" in place.open && <HostServiceSheet key={place.open.host} name={place.open.host} />}
      {place.open && "guest" in place.open && <GuestServiceSheet key={place.open.guest} name={place.open.guest} />}
    </div>
  );
}
