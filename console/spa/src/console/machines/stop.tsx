import { useState } from "react";
import type { Placed, Seconds } from "@/api/types/cluster";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { NumberField } from "@/ui/number-field";
import { Section } from "@/ui/section";
import { Sheet } from "@/ui/sheet";
import { SwitchField } from "@/ui/switch-field";
import { api } from "../console";
import { called } from "../words";

export function Stop({ machine, back }: { machine: Placed; back: () => void }) {
  const name = called(machine, machine.id);
  const [grace, setGrace] = useState<Seconds | undefined>(10);
  const [force, setForce] = useState(false);
  const [failure, setFailure] = useState<Failure | undefined>();
  const how = machine.shape.kind === "oci" ? "Init asks its command to end" : "Its system is asked to shut down";
  return (
    <Sheet title={`Stop ${name}`} breadth="narrow" close={back}>
      <Form
        submit="Stop machine"
        does={async () => {
          const answer = await api.machine.stop({ machine: machine.id, force, grace });
          if (failed(answer)) return setFailure(answer);
          tell({ tone: "done", says: `Stopping ${name}` });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <Section title="What happens">
          <p className="text-body text-text">{`${how}, and it is ended when the time below runs out. Memory is lost; disks are kept.`}</p>
        </Section>
        <SwitchField label="End it at once" on={force} set={setForce} says="Like pulling the plug: nothing inside can shut down, and unwritten data is lost." />
        {!force && <NumberField label="Time to shut down" unit="seconds" holds={grace} set={setGrace} least={0} hint="Defaults to 10 seconds." />}
      </Form>
    </Sheet>
  );
}
