import type { SecretName, SecretStore } from "@/api/types/model";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { called, counted } from "../words";

export type StoreForm = "set" | { set: SecretName } | "replace" | "describe";

export function storeActions(store: SecretStore, open: (form: StoreForm) => void): (Action | "line")[] {
  const name = called(store, store.id);
  return [
    { label: "Add a secret", does: async () => open("set") },
    { label: "Replace all secrets", does: async () => open("replace") },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.secret.removeStore({ store: store.id }),
      asks: {
        title: `Remove the secret store ${name}?`,
        says: "The store and its secrets are gone for good. It is removed only when nothing refers to its secrets.",
        confirm: "Remove store",
        typed: name,
      },
      done: `Removed the secret store ${name}`,
    },
  ];
}

export function secretActions(store: SecretStore, secret: SecretName, open: (form: StoreForm) => void): (Action | "line")[] {
  return [
    { label: "Set a new value", does: async () => open({ set: secret }) },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.secret.remove({ secret: { store: store.id, name: secret } }),
      asks: {
        title: `Remove the secret ${secret}?`,
        says: "Its value is gone for good. It is removed only when nothing refers to it.",
        confirm: "Remove secret",
        typed: secret,
      },
      done: `Removed the secret ${secret}`,
    },
  ];
}

export function forEachSecret(store: SecretStore): ForEach<SecretName>[] {
  return [
    {
      label: "Remove",
      emphasis: "danger",
      each: (secret) => api.secret.remove({ secret: { store: store.id, name: secret } }),
      asks: (count) => ({
        title: `Remove ${counted(count, "secret", "secrets")}?`,
        says: "Their values are gone for good. A secret that something still refers to is not removed.",
        confirm: `Remove ${counted(count, "secret", "secrets")}`,
        typed: `${count}`,
      }),
      done: (count) => `Removed ${counted(count, "secret", "secrets")}`,
    },
  ];
}

export const forEachStore: ForEach<SecretStore>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (store) => api.secret.removeStore({ store: store.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "secret store", "secret stores")}?`,
      says: "The stores and their secrets are gone for good. A store with a secret that something refers to is not removed.",
      confirm: `Remove ${counted(count, "store", "stores")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "secret store", "secret stores")}`,
  },
];
