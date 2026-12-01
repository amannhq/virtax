import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Nodes(_: { place: Extract<Place, { at: "nodes" }> }) {
  return <PageHeading title="Nodes" />;
}
