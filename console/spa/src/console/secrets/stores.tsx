import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Stores(_: { place: Extract<Place, { at: "secrets" }> }) {
  return <PageHeading title="Secrets" />;
}
