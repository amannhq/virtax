import type { Forbidden, Invalid, Missing, Rfc3339, Unavailable } from "./failures";
import type { Described } from "./model";

export type Provider = {
  issuer: string;
  client: string;
  secret?: string;
  console: string;
};

export type PersonId = string;
export type Person = { id: PersonId; email: string; name?: string };

export type SessionToken = string;
export type Session = { token: SessionToken; person: Person; until: Rfc3339 };

export type AttemptId = string;
export type PairingId = string;

export type KeyId = string;
export type KeySecret = string;
export type ApiKey = {
  id: KeyId;
  of: PersonId;
  made: Rfc3339;
  expires?: Rfc3339;
  used?: Rfc3339;
} & Described;

export type Caller = { person: PersonId; with: "session" | KeyId };

export type Unproven = Forbidden<"the call does not prove who is calling">;
export type NeedsPerson = Forbidden<"only a person who is signed in can do this, not an API key">;
export type Refused = Invalid<"the provider's answer does not vouch for anyone">;
export type NoProvider = Unavailable<"the configuration names no provider to sign in with">;
export type NoSuchAttempt = Missing<"no such sign-in is under way; it may have taken too long">;
export type NoSuchPairing = Missing<"no program is waiting with this code; it may have taken too long">;
export type NoSuchKey = Missing<"no such API key", { key: KeyId }>;
