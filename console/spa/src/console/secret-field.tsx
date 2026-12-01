import type { SecretName, SecretRef, SecretStore, StoreId } from "@/api/types/model";
import { Under } from "@/ui/list-field";
import { SelectField } from "@/ui/select-field";
import { Awaits } from "@/ui/gives-way";
import { Skeleton } from "@/ui/skeleton";
import { api } from "./console";
import { useKept } from "./current";
import { about } from "./about";

type Props = { label: string; holds: SecretRef | undefined; set: (ref: SecretRef | undefined) => void; hint?: string };

export function SecretField(props: Props) {
  const stores = useKept(() => api.secret.listStores({}), about.store, []);
  return (
    <Awaits loading={stores} waiting={<Skeleton shape="button" />}>
      {(value) => <Stores {...props} all={value.stores} />}
    </Awaits>
  );
}

function Stores({ label, holds, set, hint, all }: Props & { all: SecretStore[] }) {
  const store = all.find((one) => one.id === holds?.store);
  return (
    <div role="group" aria-label={label} className="flex min-w-0 flex-col gap-xs">
      <span className="text-small text-muted">{label}</span>
      <div className="grid grid-cols-2 gap-s">
        <SelectField<StoreId>
          label="Store"
          shape="menu"
          options={all.map((one) => ({ value: one.id, label: one.name ?? one.id }))}
          chosen={holds?.store}
          choose={(next) => {
            if (next === undefined) return set(undefined);
            const chosen = all.find((one) => one.id === next);
            set(holds && chosen?.secrets.includes(holds.name) ? { store: next, name: holds.name } : { store: next, name: "" });
          }}
        />
        <SelectField<SecretName>
          label="Secret"
          shape="menu"
          options={(store?.secrets ?? []).map((name) => ({ value: name, label: name }))}
          chosen={holds?.name || undefined}
          choose={(name) => set(store && name ? { store: store.id, name } : undefined)}
        />
      </div>
      <Under hint={hint} />
    </div>
  );
}
