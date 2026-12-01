import type { Mode } from "@/api/types/names";

export const modes: Record<"http" | "tls" | "pass", { label: string; says: string }> = {
  http: { label: "HTTP", says: "The cluster ends TLS and sends each request on, with the caller's address in X-Forwarded-For. HTTP on port 80 goes to HTTPS." },
  tls: { label: "TLS", says: "The cluster ends TLS with the host's certificate and sends what is inside on to the machine as plain TCP." },
  pass: { label: "Pass TLS through", says: "The cluster reads only the name asked for and sends the connection on. The machine ends TLS with its own certificate." },
};

export function modeOf(mode: Mode): "http" | "tls" | "pass" {
  return mode;
}
