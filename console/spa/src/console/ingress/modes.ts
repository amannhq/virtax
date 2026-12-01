import type { Mode } from "@/api/types/names";

export const modes: Record<"http" | "tls" | "pass", { label: string; says: string }> = {
  http: { label: "HTTP", says: "The cluster ends TLS with the host's certificate and sends each HTTP request on to the machine, with the caller's address in X-Forwarded-For. Plain HTTP on port 80 is sent on to HTTPS." },
  tls: { label: "TLS", says: "The cluster ends TLS with the host's certificate and sends what is inside on to the machine as plain TCP." },
  pass: { label: "Pass TLS through", says: "The cluster reads only the name the caller asks for and sends the whole connection on; the machine ends TLS itself, with a certificate of its own." },
};

export function modeOf(mode: Mode): "http" | "tls" | "pass" {
  return mode;
}
