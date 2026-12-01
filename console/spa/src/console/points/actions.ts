import type { Point } from "@/api/types/model";
import type { Action, ForEach } from "@/ui/action";
import { api } from "../console";
import { go } from "../places";
import { called, counted } from "../words";

export function pointActions(point: Point, describe: () => void): (Action | "line")[] {
  const name = called(point, point.id);
  return [
    { label: "New machine from this point", does: async () => go({ at: "machines", open: { new: { point: point.id } } }) },
    { label: "Edit name, labels and tags", does: async () => describe() },
    "line",
    {
      label: "Remove",
      emphasis: "danger",
      does: () => api.point.remove({ point: point.id }),
      asks: {
        title: `Remove the point ${name}?`,
        says: "The point is gone for good, and its frozen disks with it: nothing can be made from it again. Machines and disks already made from it keep what they share with it.",
        confirm: "Remove point",
        typed: name,
      },
      done: `Removed the point ${name}`,
    },
  ];
}

export const forEachPoint: ForEach<Point>[] = [
  {
    label: "Remove",
    emphasis: "danger",
    each: (point) => api.point.remove({ point: point.id }),
    asks: (count) => ({
      title: `Remove ${counted(count, "point", "points")}?`,
      says: "The points are gone for good, and their frozen disks with them. Machines and disks already made from them keep what they share with them.",
      confirm: `Remove ${counted(count, "point", "points")}`,
      typed: `${count}`,
    }),
    done: (count) => `Removed ${counted(count, "point", "points")}`,
  },
];
