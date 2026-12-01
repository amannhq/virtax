import { nothing, type Narrowing } from "@/ui/filter";
import type { Order } from "@/ui/table";
import { replace, type Narrowed, type Place } from "../places";

export type Listed = {
  narrowing: Narrowing;
  narrow: (next: Narrowing) => void;
  order: Order;
  sort: (next: Order) => void;
  only: (key: string) => string | undefined;
  keep: (key: string, value: string | undefined) => void;
};

function within(place: Place, narrowed: Narrowed): Place {
  const kept = Object.fromEntries(Object.entries(narrowed).filter(([, value]) => value !== undefined && !(typeof value === "object" && Object.keys(value).length === 0)));
  return { ...place, narrowed: Object.keys(kept).length > 0 ? kept : undefined };
}

export function listed(place: Place, first: Order): Listed {
  const now: Narrowed = place.narrowed ?? {};
  return {
    narrowing: { words: now.words ?? "", labels: now.labels ?? {}, tags: now.tags ?? [] },
    narrow: (next) =>
      replace(
        within(place, {
          ...now,
          words: next.words || undefined,
          labels: next.labels,
          tags: next.tags.length > 0 ? next.tags : undefined,
          more: next === nothing ? undefined : now.more,
        }),
      ),
    order: now.sort ? { by: now.sort, going: now.going ?? "up" } : first,
    sort: (next) => replace(within(place, { ...now, sort: next.by, going: next.going })),
    only: (key) => now.more?.[key],
    keep: (key, value) => {
      const more = { ...(now.more ?? {}) };
      if (value === undefined) delete more[key];
      else more[key] = value;
      replace(within(place, { ...now, more }));
    },
  };
}
