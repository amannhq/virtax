import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Keys(_: { place: Extract<Place, { at: "keys" }> }) {
  return <PageHeading title="API keys" />;
}
