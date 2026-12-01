import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Ports(_: { place: Extract<Place, { at: "ports" }> }) {
  return <PageHeading title="Public ports" />;
}
