import type { Conflict, Invalid, Missing, Rfc3339 } from "./failures";
import type { Described, Made, SecretRef } from "./model";
import type { HostName } from "./names";

export type IssuerName = string;
export type CertificateId = string;
export type Pem = string;

export type Ca = {
  name: IssuerName;
  kind: "ca";
  certificate: Pem;
  key: Pem;
  days?: number;
};

export type Acme = {
  name: IssuerName;
  kind: "acme";
  directory: string;
  email?: string;
  account?: { keyId: string; key: Pem };
  challenges?: Challenge[];
  challenge?: Challenge;
};

export type Challenge = "http-01" | "dns-01";

export function proves(issuer: Pick<Acme, "challenges" | "challenge">): "http" | "dns" | "both" {
  const challenges = issuer.challenges ?? (issuer.challenge ? [issuer.challenge] : []);
  const http = challenges.includes("http-01");
  const dns = challenges.includes("dns-01");
  return http && dns ? "both" : http ? "http" : "dns";
}

export type Issuer = Ca | Acme;

export type IssuerSeen = Omit<Ca, "key"> | (Omit<Acme, "account"> & { account?: { keyId: string } });

export type Certificate = {
  id: CertificateId;
  hostnames: HostName[];
  source: { kind: "secrets"; certificate: SecretRef; key: SecretRef } | { kind: "issuer"; issuer: IssuerName };
  state: "pending" | "issued" | "failed" | "expired";
  why?: string;
  expires?: Rfc3339;
} & Described & Made;

export type NoSuchIssuer = Missing<"the configuration has no such issuer", { issuer: IssuerName }>;
export type NoSuchCertificate = Missing<"no such certificate", { certificate: CertificateId }>;
export type NoIssuer = Invalid<"no certificate and no issuer were given, and the configuration names no default issuer">;
export type OutsideZones = Invalid<"an issuer that proves over DNS can only get names in the cluster's zones", { hostname: HostName }>;
export type NotCovered = Invalid<"the certificate does not cover the host's name in DNS", { certificate: CertificateId; hostname: HostName }>;
export type CannotProveWildcard = Invalid<"an ACME issuer proving over HTTP cannot get a certificate for a wildcard", { hostname: HostName }>;
export type NotACertificate = Invalid<"the secrets do not hold a certificate and the key that goes with it", { certificate: SecretRef; key: SecretRef }>;
export type NotIssued = Invalid<"only a certificate from an issuer can be got anew", { certificate: CertificateId }>;
export type CertificateInUse = Conflict<"hosts still show the certificate", { certificate: CertificateId }>;
