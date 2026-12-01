import { useState } from "react";
import type { RegistryCredential } from "@/api/types/model";
import { Button } from "@/ui/button";
import { CopyText } from "@/ui/copy";
import type { Narrowing } from "@/ui/filter";
import { Labels } from "@/ui/labels";
import { Moment } from "@/ui/moment";
import { PageHeading } from "@/ui/page-heading";
import { DataTable, type Order } from "@/ui/table";
import { api } from "../console";
import { Behind, useKept } from "../current";
import { about } from "../about";
import { close, go, replace, type Place } from "../places";
import { seen } from "../words";
import { credentialActions, forEachCredential, type CredentialForm } from "./actions";
import { NewCredential } from "./new";
import { CredentialSheet, openWith } from "./sheet";

export function Credentials({ place }: { place: Extract<Place, { at: "credentials" }> }) {
  const narrowed = place.narrowed ?? {};
  const narrowing: Narrowing = { words: narrowed.words ?? "", labels: narrowed.labels ?? {}, tags: narrowed.tags ?? [] };
  const order: Order = narrowed.sort ? { by: narrowed.sort, going: narrowed.going ?? "up" } : { by: "Registry", going: "up" };
  const [selected, setSelected] = useState<RegistryCredential[]>([]);
  const labels = Object.keys(narrowing.labels).length > 0 ? narrowing.labels : undefined;
  const tags = narrowing.tags.length > 0 ? narrowing.tags : undefined;

  const credentials = useKept(() => api.registryCredential.list({ labels, tags }), about.credential, [JSON.stringify(labels), JSON.stringify(tags)]);
  const all = credentials.state === "ready" ? credentials.value.credentials : [];

  const toSheet = (one: RegistryCredential) => go({ at: "credentials", open: one.id, narrowed: place.narrowed });
  const open = (one: RegistryCredential, form: CredentialForm) => {
    openWith(one.id, form);
    toSheet(one);
  };
  const toNew = () => go({ at: "credentials", open: "new", narrowed: place.narrowed });

  return (
    <div className="flex flex-col">
      <PageHeading
        title="Registry credentials"
        count={credentials.state === "ready" ? all.length : undefined}
        says="Sign-ins for registries that hold private images. Save them once, then pick them when you make a machine or a disk from an image in that registry."
        actions={
          <Button emphasis="primary" does={toNew}>
            New registry credentials
          </Button>
        }
      />
      <Behind since={credentials.behind} />
      <DataTable<RegistryCredential>
        rows={credentials.state === "ready" ? { state: "ready", value: all } : credentials}
        noun={["set of registry credentials", "sets of registry credentials"]}
        id={(one) => one.id}
        columns={[
          { heading: "Registry", shows: (one) => one.registry, sorts: (one) => one.registry, waits: "word", mono: true },
          { heading: "User name", shows: (one) => one.username, sorts: (one) => one.username, waits: "word", mono: true },
          { heading: "Name", shows: (one) => one.name, sorts: (one) => one.name ?? "", waits: "word" },
          { heading: "Password", shows: (one) => (one.secret ? "From a secret" : "Kept here"), waits: "word" },
          { heading: "Id", shows: (one) => <CopyText value={one.id} shorten />, waits: "id", mono: true },
          { heading: "Made", shows: (one) => <Moment at={new Date(one.made)} form="ago" />, sorts: (one) => new Date(one.made), waits: "word" },
          { heading: "Labels", shows: (one) => <Labels labels={one.labels} tags={one.tags} />, waits: "chips" },
        ]}
        order={order}
        sort={(next) => replace({ ...place, narrowed: { ...place.narrowed, sort: next.by, going: next.going } })}
        open={toSheet}
        actions={(one) => credentialActions(one, (form) => open(one, form))}
        each={forEachCredential}
        selected={selected}
        select={setSelected}
        narrowing={narrowing}
        narrow={(next) =>
          replace({
            ...place,
            narrowed: { ...place.narrowed, words: next.words || undefined, labels: Object.keys(next.labels).length > 0 ? next.labels : undefined, tags: next.tags.length > 0 ? next.tags : undefined },
          })
        }
        seen={seen(all)}
        empty={{
          title: "No registry credentials yet",
          says: "Fetching a private image needs a sign-in to its registry. Save the registry's user name and password here once. They are stored encrypted, never shown again, and only sent to that registry.",
          first: { label: "New registry credentials", does: toNew },
        }}
        again={credentials.again}
      />
      {place.open === "new" ? <NewCredential made={(one) => go({ at: "credentials", open: one.id, narrowed: place.narrowed })} close={close} /> : place.open && <CredentialSheet id={place.open} />}
    </div>
  );
}
