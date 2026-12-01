import { useState, type ReactNode } from "react";
import { AddButton, Button, RemoveButton } from "@/ui/button";
import { Under } from "@/ui/list-field";
import { FieldLabel, Inline, TextField } from "@/ui/text-field";

export type Lay = "line" | "stacked";

export function PairsField<Value>({
  label,
  holds,
  set,
  named,
  value,
  blank,
  add,
  hint,
  problem,
  optional,
  lay = "line",
  beside,
  paste,
}: {
  label: string;
  holds: [string, Value][];
  set: (pairs: [string, Value][]) => void;
  named: string;
  value: (now: Value, set: (next: Value) => void) => ReactNode;
  blank: Value;
  add: string;
  hint?: string;
  problem?: string;
  optional?: boolean;
  lay?: Lay;
  beside?: (now: Value, set: (next: Value) => void) => ReactNode;
  paste?: (line: string) => [string, Value] | undefined;
}) {
  const [pasting, setPasting] = useState(false);
  const [pasted, setPasted] = useState("");
  const [left, setLeft] = useState<number | undefined>(undefined);
  const addPasted = () => {
    if (!paste) return;
    const lines = pasted.split(/\r?\n/).filter((line) => line.trim() !== "" && !line.trim().startsWith("#"));
    const pairs = lines.map(paste);
    const made = pairs.filter((pair): pair is [string, Value] => pair !== undefined);
    const next = [...holds.filter(([name]) => name !== "")];
    for (const [name, value] of made) {
      const at = next.findIndex(([held]) => held === name);
      if (at >= 0) next[at] = [name, value];
      else next.push([name, value]);
    }
    set(next);
    setLeft(lines.length - made.length);
    setPasted("");
    setPasting(false);
  };
  const key = (name: string, at: number) => (
    <TextField
      label={named}
      holds={name}
      mono
      set={(typed) => set(holds.map((pair, here) => (here === at ? [typed, pair[1]] : pair)))}
      onPaste={(event) => {
        const pasted = event.clipboardData.getData("text");
        const lines = pasted.split(/\r?\n/).filter((line) => line.includes("="));
        if (lines.length === 0) return;
        event.preventDefault();
        const pairs = lines.map((line): [string, Value] => {
          const cut = line.indexOf("=");
          return [line.slice(0, cut).trim(), typeof blank === "string" ? (line.slice(cut + 1) as Value) : blank];
        });
        const into = name === "" ? pairs : [holds[at] as [string, Value], ...pairs];
        set([...holds.slice(0, at), ...into, ...holds.slice(at + 1)]);
      }}
    />
  );
  const change = (at: number) => (next: Value) => set(holds.map((pair, here) => (here === at ? [pair[0], next] : pair)));
  const remove = (at: number) => (
    <RemoveButton does={() => set(holds.filter((_, here) => here !== at))} />
  );

  return (
    <div className="flex min-w-0 flex-col gap-xs">
      <FieldLabel label={label} optional={optional} />
      {lay === "line" ? (
        <Inline.Provider value={true}>
          <div className="flex flex-col gap-xs">
            {holds.map(([name, now], at) => (
              <div key={at} className="flex min-w-0 items-center gap-xs">
                <div className="w-1/3 min-w-0 shrink-0">{key(name, at)}</div>
                <div className="min-w-0 flex-1">{value(now, change(at))}</div>
                {remove(at)}
              </div>
            ))}
          </div>
        </Inline.Provider>
      ) : (
        holds.length > 0 && (
          <div className="flex flex-col gap-m">
            {holds.map(([name, now], at) => (
              <div key={at} className="flex min-w-0 flex-col gap-s">
                <div className="flex min-w-0 flex-wrap items-end gap-x-s gap-y-s">
                  <div className="w-1/2 min-w-[160px] grow-0">{key(name, at)}</div>
                  {beside && <div className="shrink-0">{beside(now, change(at))}</div>}
                  <div className="ml-auto flex h-control shrink-0 items-center">{remove(at)}</div>
                </div>
                <div className="min-w-0">{value(now, change(at))}</div>
              </div>
            ))}
          </div>
        )
      )}
      {pasting ? (
        <div className="flex flex-col gap-s">
          <TextField label="One to a line" holds={pasted} set={setPasted} example="KEY=value" lines="many" mono />
          <div className="flex items-center gap-s">
            <Button
              emphasis="plain"
              size="small"
              does={() => {
                setPasting(false);
                setPasted("");
              }}
            >
              Cancel
            </Button>
            <Button emphasis="plain" size="small" does={addPasted}>
              Add
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-s">
          <AddButton does={() => set([...holds, ["", blank]])}>{add}</AddButton>
          {paste && (
            <Button
              emphasis="plain"
              size="small"
              does={() => {
                setLeft(undefined);
                setPasting(true);
              }}
            >
              Paste several
            </Button>
          )}
        </div>
      )}
      {left !== undefined && left > 0 && <p className="text-small text-faint">{left === 1 ? "1 line was not KEY=value and was left out." : `${left} lines were not KEY=value and were left out.`}</p>}
      <Under problem={problem} hint={hint} />
    </div>
  );
}
