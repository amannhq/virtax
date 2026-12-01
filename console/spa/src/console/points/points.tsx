import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Points(_: { place: Extract<Place, { at: "points" }> }) {
  return <PageHeading title="Points" />;
}
