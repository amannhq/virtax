import type { ReactNode } from "react";
import { GivesWay } from "./gives-way";
import { Item, Line, Lines } from "./item";
import { useWaited } from "./loading";
import { Skeleton } from "./skeleton";

export function Details<Of>({ of, fields }: { of: Of | undefined; fields: { readonly [name: string]: (item: Of) => ReactNode } }) {
  const phase = useWaited(of === undefined);
  const waiting = (
    <Lines>
      {Object.keys(fields).map((name) => (
        <Line key={name} name={name}>
          <Skeleton shape="word" />
        </Line>
      ))}
    </Lines>
  );
  return (
    <GivesWay phase={phase} waiting={waiting}>
      {of !== undefined && <Item of={of} fields={fields} />}
    </GivesWay>
  );
}
