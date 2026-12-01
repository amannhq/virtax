import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Networks(_: { place: Extract<Place, { at: "networks" }> }) {
  return <PageHeading title="Networks" />;
}
