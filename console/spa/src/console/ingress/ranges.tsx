import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Ranges(_: { place: Extract<Place, { at: "ranges" }> }) {
  return <PageHeading title="Ranges" />;
}
