import type { Api } from "../api";
import type { ApiKey, KeyId, NoProvider, NoSuchKey, NoSuchPairing } from "../types/access";
import { always, read, until, write, type Ctx } from "./answer";
import { ahead, describe, described, id, now } from "./state";

const noProvider: NoProvider = { failure: "unavailable", reason: "the configuration names no provider to sign in with" };
const noSuchPairing: NoSuchPairing = { failure: "missing", reason: "no program is waiting with this code; it may have taken too long" };
const noSuchKey = (key: KeyId): NoSuchKey => ({ failure: "missing", reason: "no such API key", key });

function secret(): string {
  const alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
  let out = "vxk_";
  for (let index = 0; index < 40; index++) out += alphabet[Math.floor(Math.random() * alphabet.length)];
  return out;
}

function code(): string {
  const alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
  const part = (): string => Array.from({ length: 3 }, () => alphabet[Math.floor(Math.random() * alphabet.length)]).join("");
  return `${part()}-${part()}`;
}

export function accessArea(ctx: Ctx): Api["access"] {
  const consoleAt = typeof location === "undefined" ? "https://console.acme.dev" : location.origin;
  return {
    provider: () => always(ctx, (world) => (world.provider ? { issuer: world.provider } : noProvider)),
    begin: () =>
      write(ctx, (world) => {
        if (!world.provider) return noProvider;
        const attempt = id("att");
        world.attempts.add(attempt);
        return { attempt, at: `${world.provider}/o/oauth2/v2/auth?client_id=virtax-console&state=${attempt}&redirect_uri=${encodeURIComponent(`${consoleAt}/signed-in`)}` };
      }),
    finish: (request) =>
      write(ctx, (world) => {
        if (!world.attempts.delete(request.attempt)) return { failure: "missing" as const, reason: "no such sign-in is under way; it may have taken too long" as const };
        if (!request.answer.includes("code=")) return { failure: "invalid" as const, reason: "the provider's answer does not vouch for anyone" as const };
        return { token: secret(), person: world.person, until: ahead(86400 * 30) };
      }),
    pair: (request) =>
      write(ctx, (world) => {
        if (!world.provider) return noProvider;
        const pairing = { code: code(), pairing: id("pair"), since: now(), ...(request.what ? { what: request.what } : {}) };
        world.pairings.push(pairing);
        return { pairing: pairing.pairing, code: pairing.code, at: `${consoleAt}/approve?code=${pairing.code}` };
      }),
    pairing: (request) =>
      read(ctx, (world) => {
        const pairing = world.pairings.find((each) => each.code === request.code.toUpperCase() && !each.approved);
        if (!pairing) return noSuchPairing;
        return { since: pairing.since, ...(pairing.what ? { what: pairing.what } : {}) };
      }),
    approve: (request) =>
      write(ctx, (world) => {
        const pairing = world.pairings.find((each) => each.code === request.code.toUpperCase() && !each.approved);
        if (!pairing) return noSuchPairing;
        pairing.approved = world.person.id;
        return { approved: world.person.id };
      }),
    paired: (request) =>
      read(ctx, async (world) => {
        const pairing = world.pairings.find((each) => each.pairing === request.pairing && !each.answered);
        if (!pairing) return noSuchPairing;
        await until(() => (pairing.approved ? true : undefined), 500);
        pairing.answered = true;
        return { token: secret(), person: world.person, until: ahead(86400 * 30) };
      }),
    me: () => always(ctx, (world) => ({ person: world.person, with: "session" as const })),
    signOut: () => write(ctx, (world) => ({ signedOut: world.person.id })),
    createKey: (request) =>
      write(ctx, (world) => {
        const key: ApiKey = { id: id("key"), of: world.person.id, made: now(), ...described(request) };
        if (request.expires) key.expires = request.expires;
        world.keys.push(key);
        return { key, secret: secret() };
      }),
    getKey: (request) => read(ctx, (world) => world.keys.find((each) => each.id === request.key) ?? noSuchKey(request.key)),
    listKeys: (request) =>
      read(ctx, (world) => ({
        keys: world.keys.filter((key) => (!request.name || key.name === request.name) && Object.entries(request.labels ?? {}).every(([name, value]) => key.labels?.[name] === value) && (request.tags ?? []).every((tag) => key.tags?.includes(tag))),
      })),
    updateKey: (request) =>
      write(ctx, (world) => {
        const key = world.keys.find((each) => each.id === request.key);
        if (!key) return noSuchKey(request.key);
        describe(key, request);
        return key;
      }),
    revokeKey: (request) =>
      write(ctx, (world) => {
        const key = world.keys.find((each) => each.id === request.key);
        if (!key) return noSuchKey(request.key);
        world.keys = world.keys.filter((each) => each !== key);
        return { revoked: key.id };
      }),
  };
}
