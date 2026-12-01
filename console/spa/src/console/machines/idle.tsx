import { useState } from "react";
import type { Placed, Seconds } from "@/api/types/cluster";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { NumberField } from "@/ui/number-field";
import { Sheet } from "@/ui/sheet";
import { SwitchField } from "@/ui/switch-field";
import { api } from "../console";
import { called } from "../words";

export function Idle({ machine, back }: { machine: Placed; back: () => void }) {
  const name = called(machine, machine.id);
  const [pauseAfter, setPauseAfter] = useState<Seconds | undefined>(machine.idle?.pauseAfter);
  const [hibernateAfter, setHibernateAfter] = useState<Seconds | undefined>(machine.idle?.hibernateAfter);
  const [wakeOnConnection, setWakeOnConnection] = useState(machine.idle?.wakeOnConnection ?? false);
  const [failure, setFailure] = useState<Failure | undefined>();
  const unsaved = pauseAfter !== machine.idle?.pauseAfter || hibernateAfter !== machine.idle?.hibernateAfter || wakeOnConnection !== (machine.idle?.wakeOnConnection ?? false);
  return (
    <Sheet title={`When ${name} is idle`} breadth="narrow" close={back} unsaved={unsaved}>
      <Form
        submit="Save"
        does={async () => {
          const answer = await api.machine.idle({ machine: machine.id, idle: { pauseAfter, hibernateAfter, wakeOnConnection } });
          if (failed(answer)) return setFailure(answer);
          tell({ tone: "done", says: `Saved what ${name} does when idle` });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <p className="text-body text-text">A machine is idle while no packet goes to or from any of its nets. Leave a field empty for never.</p>
        <NumberField label="Pause after" unit="seconds" holds={pauseAfter} set={setPauseAfter} least={1} optional hint="A paused machine keeps its memory where it is, and the next packet for it resumes it." />
        <NumberField label="Hibernate after" unit="seconds" holds={hibernateAfter} set={setHibernateAfter} least={1} optional hint="A hibernated machine's memory is put away in the pool and it stops using a worker." />
        <SwitchField
          label="Wake on a connection"
          on={wakeOnConnection}
          set={setWakeOnConnection}
          says="Wake the hibernated machine when a connection arrives for it through a public port or a host. A host holds the connection until the machine runs; a public port drops what arrives until then."
        />
      </Form>
    </Sheet>
  );
}
