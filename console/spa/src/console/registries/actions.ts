import type { RegistryCredential } from "@/api/types/model";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { counted } from "../words";
import { titled } from "./words";

export type CredentialForm = "sign-in" | "describe";

export function credentialActions(credential: RegistryCredential, open: (form: CredentialForm) => void): (Action | "line")[] {
  const name = titled(credential);
  return [
    { label: "Change user name or password", does: async () => open("sign-in") },
    { label: "Edit name, labels and tags", does: async () => open("describe") },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.registryCredential.remove({ credential: credential.id }),
      asks: {
        title: `Remove the registry credentials ${name}?`,
        says: "The saved password is deleted for good. Disks already made with these credentials keep their contents. New images from this registry are fetched without signing in unless you pick other credentials.",
        confirm: "Remove credentials",
      },
      done: `Removed the registry credentials ${name}`,
    },
  ];
}

export const forEachCredential: ForEach<RegistryCredential>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (credential) => api.registryCredential.remove({ credential: credential.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "set of registry credentials", "sets of registry credentials")}?`,
      says: "Their saved passwords are deleted for good. Disks already made with them keep their contents.",
      confirm: "Remove credentials",
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "set of registry credentials", "sets of registry credentials")}`,
  },
];
