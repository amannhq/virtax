import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Disks(_: { place: Extract<Place, { at: "disks" }> }) {
  return <PageHeading title="Disks" />;
}
