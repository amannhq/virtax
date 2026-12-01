import type { Missing } from "./failures";

export type ImageName = string;
export type NoSuchImage = Missing<"no such image", { image: ImageName }>;
