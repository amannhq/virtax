import { useEffect, useRef, useState } from "react";
import { TextField } from "@/ui/text-field";

export function written(args: string[]): string {
  return args
    .map((argument) => (argument === "" || /[\s"'\\]/.test(argument) ? `"${argument.replace(/[\\"]/g, (c) => `\\${c}`)}"` : argument))
    .join(" ");
}

export function split(line: string): string[] | { wrong: string } {
  const out: string[] = [];
  let word = "";
  let started = false;
  let quote: '"' | "'" | undefined;
  for (let at = 0; at < line.length; at++) {
    const c = line[at];
    if (quote === "'") {
      if (c === "'") quote = undefined;
      else word += c;
      continue;
    }
    if (quote === '"') {
      if (c === '"') quote = undefined;
      else if (c === "\\" && at + 1 < line.length) word += line[++at];
      else word += c;
      continue;
    }
    if (c === "'" || c === '"') {
      quote = c;
      started = true;
    } else if (c === "\\" && at + 1 < line.length) {
      word += line[++at];
      started = true;
    } else if (/\s/.test(c)) {
      if (started) out.push(word);
      word = "";
      started = false;
    } else {
      word += c;
      started = true;
    }
  }
  if (quote) return { wrong: "A quote is not closed" };
  if (started) out.push(word);
  return out;
}

function doubtful(line: string): boolean {
  return /["'\\]| {2}|\t/.test(line.trim());
}

export function CommandField({
  label,
  holds,
  set,
  example,
  hint,
  optional,
  submit,
}: {
  label: string;
  holds: string[];
  set: (args: string[]) => void;
  example?: string[];
  hint?: string;
  optional?: boolean;
  submit?: () => void;
}) {
  const [line, setLine] = useState(() => written(holds));
  const last = useRef(holds);

  useEffect(() => {
    if (JSON.stringify(holds) !== JSON.stringify(last.current)) {
      last.current = holds;
      const read = split(line);
      if ("wrong" in read || JSON.stringify(read) !== JSON.stringify(holds)) setLine(written(holds));
    }
  }, [holds]);

  const read = split(line);
  return (
    <div className="flex min-w-0 flex-col gap-xs">
      <TextField
        label={label}
        holds={line}
        set={(typed) => {
          setLine(typed);
          const next = split(typed);
          if (!("wrong" in next)) {
            last.current = next;
            set(next);
          }
        }}
        example={example && example.length > 0 ? written(example) : undefined}
        hint={hint}
        problem={"wrong" in read ? read.wrong : undefined}
        optional={optional}
        submit={submit}
        mono
      />
      {!("wrong" in read) && doubtful(line) && (
        <div className="flex flex-wrap gap-xs" aria-label="How the line is read">
          {read.map((argument, at) => (
            <span key={at} className="rounded-s bg-sunken px-xs font-mono text-small text-text">
              {argument === "" ? <span className="text-faint">""</span> : argument}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
