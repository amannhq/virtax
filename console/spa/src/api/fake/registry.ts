import type { Api } from "../api";
import type { CredentialId, NoSuchCredential, RegistryCredential } from "../types/model";
import { read, write, type Ctx } from "./answer";
import { secretMissing } from "./disk";
import { changed, describe, described, id, matches, now } from "./state";

export function noSuchCredential(credential: CredentialId): NoSuchCredential {
  return { failure: "missing", reason: "no such registry credential", credential };
}

export function registryCredentialArea(ctx: Ctx): Api["registryCredential"] {
  return {
    create: (request) =>
      write(ctx, (world) => {
        if (typeof request.password !== "string") {
          const missing = secretMissing(world, request.password);
          if (missing) return missing;
        }
        const credential: RegistryCredential = {
          id: id("rcr"),
          registry: request.registry,
          username: request.username,
          ...(typeof request.password === "string" ? {} : { secret: request.password }),
          ...described(request),
          made: now(),
        };
        world.credentials.push(credential);
        changed(world, "credential", credential.id);
        return credential;
      }),
    get: (request) => read(ctx, (world) => world.credentials.find((each) => each.id === request.credential) ?? noSuchCredential(request.credential)),
    list: (request) =>
      read(ctx, (world) => ({ credentials: world.credentials.filter((each) => matches(each, request) && (request.registry === undefined || each.registry === request.registry)) })),
    update: (request) =>
      write(ctx, (world) => {
        const credential = world.credentials.find((each) => each.id === request.credential);
        if (!credential) return noSuchCredential(request.credential);
        if (request.password !== undefined && typeof request.password !== "string") {
          const missing = secretMissing(world, request.password);
          if (missing) return missing;
        }
        if (request.username !== undefined) credential.username = request.username;
        if (request.password !== undefined) {
          if (typeof request.password === "string") delete credential.secret;
          else credential.secret = request.password;
        }
        describe(credential, request);
        changed(world, "credential", credential.id);
        return credential;
      }),
    remove: (request) =>
      write(ctx, (world) => {
        const at = world.credentials.findIndex((each) => each.id === request.credential);
        if (at < 0) return noSuchCredential(request.credential);
        world.credentials.splice(at, 1);
        changed(world, "credential", request.credential, true);
        return { removed: request.credential };
      }),
  };
}
