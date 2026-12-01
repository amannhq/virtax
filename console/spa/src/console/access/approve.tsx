import { PageHeading } from "@/ui/page-heading";
import type { Place } from "../places";

export function Approve(_: { place: Extract<Place, { at: "approve" }> }) {
  return <PageHeading title="Approve a program" />;
}
