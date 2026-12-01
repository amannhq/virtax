import type { Api } from "../api";
import type { NoSuchStore, SecretName, SecretRef, SecretStore, StoreId } from "../types/model";
import { read, write, type Ctx } from "./answer";
import { changed, describe, described, id, matches, now, type World } from "./state";

const noSuchStore = (store: StoreId): NoSuchStore => ({ failure: "missing", reason: "no such secret store", store });

export function referred(world: World, ref: SecretRef): boolean {
  const same = (other: SecretRef): boolean => other.store === ref.store && other.name === ref.name;
  for (const machine of world.machines) {
    const inside = machine.inside;
    if (!inside) continue;
    if (Object.values(inside.env ?? {}).some((value) => typeof value !== "string" && same(value))) return true;
    if ((inside.files ?? []).some((file) => same(file.secret))) return true;
    if ((inside.envFrom ?? []).includes(ref.store)) return true;
  }
  for (const certificate of world.certificates) {
    if (certificate.source.kind === "secrets" && (same(certificate.source.certificate) || same(certificate.source.key))) return true;
  }
  for (const credential of world.credentials) {
    if (credential.secret && same(credential.secret)) return true;
  }
  for (const service of world.hostServices) {
    if (Object.values(service.variables ?? {}).some((value) => typeof value !== "string" && same(value))) return true;
  }
  return false;
}

function keep(world: World, store: SecretStore, secrets: Record<SecretName, Uint8Array>): void {
  const values = world.values.get(store.id) ?? new Map<SecretName, Uint8Array>();
  for (const [name, value] of Object.entries(secrets)) values.set(name, value);
  world.values.set(store.id, values);
  store.secrets = [...values.keys()].sort();
}

export function secretArea(ctx: Ctx): Api["secret"] {
  return {
    createStore: (request) =>
      write(ctx, (world) => {
        const store: SecretStore = { id: id("sto"), secrets: [], ...described(request), made: now() };
        keep(world, store, request.secrets ?? {});
        world.stores.push(store);
        changed(world, "store", store.id);
        return store;
      }),
    getStore: (request) => read(ctx, (world) => world.stores.find((each) => each.id === request.store) ?? noSuchStore(request.store)),
    listStores: (request) => read(ctx, (world) => ({ stores: world.stores.filter((each) => matches(each, request)) })),
    updateStore: (request) =>
      write(ctx, (world) => {
        const store = world.stores.find((each) => each.id === request.store);
        if (!store) return noSuchStore(request.store);
        describe(store, request);
        changed(world, "store", store.id);
        return store;
      }),
    set: (request) =>
      write(ctx, (world) => {
        const store = world.stores.find((each) => each.id === request.secret.store);
        if (!store) return noSuchStore(request.secret.store);
        keep(world, store, { [request.secret.name]: request.value });
        changed(world, "store", store.id);
        return store;
      }),
    setAll: (request) =>
      write(ctx, (world) => {
        const store = world.stores.find((each) => each.id === request.store);
        if (!store) return noSuchStore(request.store);
        for (const name of store.secrets) {
          if (name in request.secrets) continue;
          const ref = { store: store.id, name };
          if (referred(world, ref)) return { failure: "conflict" as const, reason: "something still refers to the secret" as const, secret: ref };
        }
        world.values.set(store.id, new Map());
        keep(world, store, request.secrets);
        changed(world, "store", store.id);
        return store;
      }),
    remove: (request) =>
      write(ctx, (world) => {
        const store = world.stores.find((each) => each.id === request.secret.store);
        if (!store || !store.secrets.includes(request.secret.name)) return { failure: "missing" as const, reason: "no such secret" as const, secret: request.secret };
        if (referred(world, request.secret)) return { failure: "conflict" as const, reason: "something still refers to the secret" as const, secret: request.secret };
        world.values.get(store.id)?.delete(request.secret.name);
        store.secrets = store.secrets.filter((name) => name !== request.secret.name);
        changed(world, "store", store.id);
        return store;
      }),
    removeStore: (request) =>
      write(ctx, (world) => {
        const store = world.stores.find((each) => each.id === request.store);
        if (!store) return noSuchStore(request.store);
        if (store.secrets.some((name) => referred(world, { store: store.id, name })) || world.machines.some((machine) => machine.inside?.envFrom?.includes(store.id))) {
          return { failure: "conflict" as const, reason: "something still refers to a secret in the store" as const, store: store.id };
        }
        world.stores = world.stores.filter((each) => each !== store);
        world.values.delete(store.id);
        changed(world, "store", store.id, true);
        return { removed: store.id };
      }),
  };
}
