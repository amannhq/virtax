import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Zones(_: { place: Extract<Place, { at: "zones" }> }) {
  return <PageHeading title="Zones" />;
}
