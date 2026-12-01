import type { Api } from "./api";

export const streaming: { readonly [Area in keyof Api]?: readonly (keyof Api[Area] & string)[] } = {
  cluster: ["leadership", "events"],
  machine: ["console"],
  inside: ["exec", "logs"],
  fs: ["read", "list"],
};
