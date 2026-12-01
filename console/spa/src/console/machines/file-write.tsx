import { useRef, useState } from "react";
import type { Placed } from "@/api/types/cluster";
import type { Chunk } from "@/api/types/init";
import { failed, type Failure } from "@/kit/failure";
import { Button } from "@/ui/button";
import { ByteCount } from "@/ui/byte-count";
import { Callout } from "@/ui/callout";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { Sheet } from "@/ui/sheet";
import { TextField } from "@/ui/text-field";
import { api } from "../console";
import { octal } from "./file-mkdir";
import { bytes, joined, readable } from "./file-words";
import { useHome } from "./files";

async function* chunks(file: File, sent: (count: number) => void): AsyncIterable<Chunk> {
  const reader = file.stream().getReader();
  let count = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    count += value.length;
    sent(count);
    yield { bytes: value };
  }
}

export function WriteFile({ machine, where, back }: { machine: Placed; where?: string; back: () => void }) {
  const home = useHome(machine, where);
  const here = home.state === "ready" ? home.value : (where ?? ".");
  const [chosen, setChosen] = useState<File | undefined>(undefined);
  const [name, setName] = useState("");
  const [mode, setMode] = useState("");
  const [sent, setSent] = useState<number | undefined>(undefined);
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  const picker = useRef<HTMLInputElement>(null);

  return (
    <Sheet title={`Write a file in ${here}`} breadth="narrow" unsaved={chosen !== undefined} close={back}>
      <Form
        submit="Write file"
        ready={chosen === undefined ? "Choose a file" : name === "" ? "Type a name" : true}
        does={async () => {
          if (chosen === undefined) return;
          const read = mode === "" ? undefined : octal(mode, "Permissions");
          if (failed(read)) return setFailure(read);
          setSent(0);
          const answer = await api.fs.write({ machine: machine.id, path: bytes(joined(here, name)), mode: read, size: chosen.size, bytes: chunks(chosen, setSent) });
          setSent(undefined);
          if (failed(answer)) return setFailure(readable(answer));
          tell({ tone: "done", says: `Wrote ${name} in ${here}` });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <div>
          <input
            ref={picker}
            type="file"
            hidden
            onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (!file) return;
              setChosen(file);
              setName(file.name);
            }}
          />
          <Button does={() => picker.current?.click()}>{chosen ? `${chosen.name}, chosen` : "Choose a file"}</Button>
        </div>
        <TextField label="Name in the machine" holds={name} set={setName} hint="A path with slashes makes every directory missing on the way." mono />
        <TextField label="Permissions" holds={mode} set={setMode} example="0644" hint="In octal. A file that is there keeps its own unless you say; a new one gets 0644." optional mono />
        <Callout tone="note" title="It replaces a file that is there">
          The new contents appear all at once: anything reading the file sees the old one or the new one, never half. A write that is cut short leaves the file as it was.
        </Callout>
        {sent !== undefined && chosen && (
          <p className="text-body text-muted tabular-nums">
            <ByteCount of={sent} /> of <ByteCount of={chosen.size} />
          </p>
        )}
      </Form>
    </Sheet>
  );
}
