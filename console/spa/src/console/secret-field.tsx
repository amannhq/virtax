import type { SecretName, SecretRef, SecretStore, StoreId } from "@/api/types/model";
import { SelectField } from "@/ui/select-field";
import { Skeleton } from "@/ui/skeleton";
import { api } from "./console";
import { useKept } from "./current";

export function SecretField({ label, holds, set, hint }: { label: string; holds: SecretRef | undefined; set: (ref: SecretRef | undefined) => void; hint?: string }) {
  const stores = useKept(() => api.secret.listStores({}), [{ changed: "store" }], []);
  if (stores.state !== "ready") return <Skeleton shape="button" />;
  const all: SecretStore[] = stores.value.stores;
  const store = all.find((one) => one.id === holds?.store);
  return (
    <div className="grid grid-cols-2 gap-s">
      <SelectField<StoreId>
        label={`${label}: store`}
        shape="menu"
        options={all.map((one) => ({ value: one.id, label: one.name ?? one.id }))}
        chosen={holds?.store}
        choose={(next) => {
          if (next === undefined) return set(undefined);
          const chosen = all.find((one) => one.id === next);
          set(holds && chosen?.secrets.includes(holds.name) ? { store: next, name: holds.name } : { store: next, name: "" });
        }}
        hint={hint}
      />
      <SelectField<SecretName>
        label={`${label}: secret`}
        shape="menu"
        options={(store?.secrets ?? []).map((name) => ({ value: name, label: name }))}
        chosen={holds?.name || undefined}
        choose={(name) => set(store && name ? { store: store.id, name } : undefined)}
      />
    </div>
  );
}
