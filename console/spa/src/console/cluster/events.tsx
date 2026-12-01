import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Events(_: { place: Extract<Place, { at: "events" }> }) {
  return <PageHeading title="Events" />;
}
