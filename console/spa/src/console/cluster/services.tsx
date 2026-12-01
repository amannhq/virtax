import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Services(_: { place: Extract<Place, { at: "services" }> }) {
  return <PageHeading title="Services" />;
}
