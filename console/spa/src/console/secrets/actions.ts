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
        says: "The store and every secret in it are gone for good; their values cannot be got back from anywhere. A store is removed only when nothing refers to any of its secrets.",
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
        says: "Its value is gone for good. A secret is removed only when nothing refers to it: no machine's variables or files, no certificate and no registry credentials.",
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
        says: "Their values are gone for good. A secret that something still refers to is not removed, and stays selected with what refers to it.",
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
      says: "The stores and every secret in them are gone for good. A store with a secret that something refers to is not removed, and the notice says which.",
      confirm: `Remove ${counted(count, "store", "stores")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "secret store", "secret stores")}`,
  },
];
