import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Issuers(_: { place: Extract<Place, { at: "issuers" }> }) {
  return <PageHeading title="Issuers" />;
}
