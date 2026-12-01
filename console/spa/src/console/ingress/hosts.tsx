import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Hosts(_: { place: Extract<Place, { at: "hosts" }> }) {
  return <PageHeading title="Hosts" />;
}
