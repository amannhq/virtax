import type { Disk, Run } from "@/api/types/model";
import { CommandField, written } from "@/ui/command-field";
import { SelectField } from "@/ui/select-field";
import { TextField } from "@/ui/text-field";

type Ending = NonNullable<Run["whenItEnds"]>;
type Says = Disk["says"];

export function commandNow(run: Run, image: Says): string {
  if (run.command !== undefined || run.args !== undefined) {
    const line = written([...(run.command ?? image?.command ?? []), ...(run.args ?? image?.args ?? [])]);
    return line === "" ? "Nothing" : line;
  }
  if (!image) return "From the image";
  const line = written([...image.command, ...image.args]);
  return line === "" ? "From the image" : `From the image: ${line}`;
}

export function CommandFields({ run, set, image }: { run: Run; set: (next: Run) => void; image: Says }) {
  return (
    <div className="flex flex-col gap-l">
      <CommandField
        label="Command"
        holds={run.command ?? []}
        set={(command) => set({ ...run, command: command.length > 0 ? command : undefined })}
        example={image?.command}
        hint="In place of what the image runs first, its entrypoint."
        optional
      />
      <CommandField
        label="Arguments"
        holds={run.args ?? []}
        set={(args) => set({ ...run, args: args.length > 0 ? args : undefined })}
        example={image?.args}
        hint="In place of the image's own arguments."
        optional
      />
    </div>
  );
}

const endings: Record<Ending, string> = {
  stop: "stops when the command ends",
  restart: "starts it again",
  "restart-on-failure": "starts it again if it failed",
};

export function runNow(run: Run, image: Says): string {
  const user = run.user ?? image?.user;
  const signal = run.stopSignal ?? image?.stopSignal;
  return [user && `Runs as ${user}`, signal && `stops on ${signal}`, endings[run.whenItEnds ?? "stop"]].filter(Boolean).join(", ");
}

export function RunFields({ run, set, image }: { run: Run; set: (next: Run) => void; image: Says }) {
  return (
    <div className="flex flex-col gap-l">
      <div className="grid grid-cols-3 gap-m">
        <TextField label="Working directory" holds={run.workdir ?? ""} set={(workdir) => set({ ...run, workdir: workdir || undefined })} example={image?.workdir ?? "/app"} optional mono />
        <TextField label="User" holds={run.user ?? ""} set={(user) => set({ ...run, user: user || undefined })} example={image?.user ?? "root"} optional mono />
        <TextField label="Stop signal" holds={run.stopSignal ?? ""} set={(stopSignal) => set({ ...run, stopSignal: stopSignal || undefined })} example={image?.stopSignal ?? "TERM"} optional mono />
      </div>
      <SelectField<Ending>
        label="When the command ends"
        shape="segments"
        options={[
          { value: "stop", label: "Stop the machine" },
          { value: "restart", label: "Start it again" },
          { value: "restart-on-failure", label: "Start it again if it failed" },
        ]}
        chosen={run.whenItEnds ?? "stop"}
        choose={(whenItEnds) => set({ ...run, whenItEnds })}
      />
    </div>
  );
}
