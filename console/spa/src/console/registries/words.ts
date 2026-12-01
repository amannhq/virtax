import type { RegistryCredential, RegistryName } from "@/api/types/model";

export function signsIn(credential: RegistryCredential): string {
  return `${credential.username} at ${credential.registry}`;
}

export function titled(credential: RegistryCredential): string {
  return credential.name ? credential.name : signsIn(credential);
}

export function registryOf(image: string): RegistryName | undefined {
  const name = image.trim();
  if (name === "") return undefined;
  const slash = name.indexOf("/");
  if (slash < 0) return "docker.io";
  const first = name.slice(0, slash);
  return first.includes(".") || first.includes(":") || first === "localhost" ? first : "docker.io";
}
