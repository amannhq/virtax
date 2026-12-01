import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Machines(_: { place: Extract<Place, { at: "machines" }> }) {
  return <PageHeading title="Machines" />;
}
