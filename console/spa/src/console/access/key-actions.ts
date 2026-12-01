import type { ApiKey } from "@/api/types/access";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { nudge } from "../current";
import { called, counted } from "../words";

export async function revoked(key: ApiKey): Promise<unknown> {
  const answer = await api.access.revokeKey({ key: key.id });
  nudge();
  return answer;
}

export function keyActions(key: ApiKey): (Action | "line")[] {
  const name = called(key, key.id);
  return [
    {
      label: "Revoke",
      emphasis: "danger",
      does: () => revoked(key),
      asks: {
        title: `Revoke the key ${name}?`,
        says: "Every program that calls with it is refused from this moment on. A revoked key never works again; make a new one if a program still needs one.",
        confirm: "Revoke key",
      },
      done: `Revoked ${name}`,
    },
  ];
}

export const forEachKey: ForEach<ApiKey>[] = [
  {
    label: "Revoke",
    emphasis: "danger",
    each: revoked,
    asks: (count) => ({
      title: `Revoke ${counted(count, "key", "keys")}?`,
      says: "Every program that calls with them is refused from this moment on. A revoked key never works again.",
      confirm: `Revoke ${counted(count, "key", "keys")}`,
    }),
    done: (count) => `Revoked ${counted(count, "key", "keys")}`,
  },
];
