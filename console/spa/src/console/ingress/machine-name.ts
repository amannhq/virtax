import { useSyncExternalStore } from "react";
import type { Placed } from "@/api/types/cluster";
import type { MachineId } from "@/api/types/machine";
import { failed } from "@/kit/failure";
import { api } from "../console";
import { useHeard } from "../current";
import { shortened } from "../words";

let machines: ReadonlyMap<MachineId, Placed> | undefined;
let asking = false;
let again = false;
let version = 0;
const listeners = new Set<() => void>();

function ask(): void {
  if (asking) {
    again = true;
    return;
  }
  asking = true;
  void api.machine.list({}).then(
    (answer) => {
      asking = false;
      if (!failed(answer)) {
        machines = new Map(answer.machines.map((machine) => [machine.id, machine]));
        version += 1;
        for (const listener of listeners) listener();
      }
      if (again) {
        again = false;
        ask();
      }
    },
    () => {
      asking = false;
    },
  );
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (machines === undefined) ask();
  return () => {
    listeners.delete(listener);
  };
}

export function useMachineNames(): number {
  useHeard((event) => {
    if (event.what === "machine-created" || event.what === "machine-removed" || (event.what === "changed" && event.of === "machine")) ask();
  });
  return useSyncExternalStore(subscribe, () => version);
}

export function machineCalled(id: MachineId): string {
  if (machines === undefined) {
    ask();
    return shortened(id);
  }
  const machine = machines.get(id);
  if (machine === undefined) return `${id} (removed)`;
  return machine.name ? machine.name : shortened(id);
}
