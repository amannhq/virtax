import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Certificates(_: { place: Extract<Place, { at: "certificates" }> }) {
  return <PageHeading title="Certificates" />;
}
