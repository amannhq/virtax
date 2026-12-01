import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Gateways(_: { place: Extract<Place, { at: "gateways" }> }) {
  return <PageHeading title="SSH gateways" />;
}
