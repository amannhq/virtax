import { useSyncExternalStore } from "react";
import type { Event } from "@/api/types/control";
import type { Placed } from "@/api/types/cluster";
import type { MachineId } from "@/api/types/machine";
import { failed, type Failure } from "@/kit/failure";
import { api } from "../console";
import { hear, whenReconnected } from "../current";
import { shortened } from "../words";

export type NameSource = {
  list: () => Promise<{ machines: Placed[] } | Failure>;
  get: (id: MachineId) => Promise<Placed | Failure>;
  hear: (heard: (event: Event) => void) => () => void;
  reconnected: (then: () => void) => () => void;
};

export type MachineNames = {
  subscribe: (listener: () => void) => () => void;
  version: () => number;
  called: (id: MachineId) => string;
  calledOrRemoved: (id: MachineId) => string;
};

function heardAboutMachines(event: Event): boolean {
  return event.what === "machine-created" || event.what === "machine-removed" || (event.what === "changed" && event.of === "machine");
}

export function machineNames(source: NameSource): MachineNames {
  let listed: ReadonlyMap<MachineId, Placed> | undefined;
  const fetched = new Map<MachineId, { machine: Placed; listsBefore: number }>();
  const looked = new Set<MachineId>();
  const removed = new Set<MachineId>();
  let listsStarted = 0;
  let asking = false;
  let again = false;
  let version = 0;
  const listeners = new Set<() => void>();
  let stopHearing: (() => void) | undefined;

  const changed = () => {
    version += 1;
    for (const listener of listeners) listener();
  };

  const ask = (joins: boolean) => {
    if (asking) {
      if (!joins) again = true;
      return;
    }
    asking = true;
    const mine = ++listsStarted;
    const settle = () => {
      asking = false;
      if (again) {
        again = false;
        ask(false);
      }
    };
    void source.list().then(
      (answer) => {
        if (!failed(answer)) {
          listed = new Map(answer.machines.map((machine) => [machine.id, machine]));
          for (const [id, one] of fetched) if (mine > one.listsBefore) fetched.delete(id);
          changed();
        }
        settle();
      },
      () => settle(),
    );
  };

  const look = (id: MachineId) => {
    if (looked.has(id)) return;
    looked.add(id);
    void source.get(id).then(
      (answer) => {
        if (!failed(answer)) fetched.set(id, { machine: answer, listsBefore: listsStarted });
        else if (answer.failure === "missing") removed.add(id);
        else return;
        changed();
      },
      () => undefined,
    );
  };

  const known = (id: MachineId): Placed | undefined => listed?.get(id) ?? fetched.get(id)?.machine;

  const heard = (event: Event) => {
    if (!heardAboutMachines(event)) return;
    if (event.what === "machine-removed") {
      fetched.delete(event.machine);
      looked.delete(event.machine);
    }
    ask(false);
  };

  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    if (stopHearing === undefined) {
      const stopEvents = source.hear(heard);
      const stopReconnects = source.reconnected(() => ask(false));
      stopHearing = () => {
        stopEvents();
        stopReconnects();
      };
    }
    ask(true);
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0 && stopHearing !== undefined) {
        stopHearing();
        stopHearing = undefined;
      }
    };
  };

  const name = (id: MachineId): string | undefined => {
    const machine = known(id);
    if (machine !== undefined) return machine.name ? machine.name : shortened(id);
    if (listed === undefined) ask(true);
    else look(id);
    return undefined;
  };

  return {
    subscribe,
    version: () => version,
    called: (id) => name(id) ?? shortened(id),
    calledOrRemoved: (id) => name(id) ?? (removed.has(id) ? `${shortened(id)} removed` : shortened(id)),
  };
}

const names = machineNames({
  list: () => api.machine.list({}),
  get: (machine) => api.machine.get({ machine }),
  hear,
  reconnected: whenReconnected,
});

export function useMachineNames(): number {
  return useSyncExternalStore(names.subscribe, names.version);
}

export function machineCalled(id: MachineId): string {
  return names.called(id);
}

export function machineCalledOrRemoved(id: MachineId): string {
  return names.calledOrRemoved(id);
}
