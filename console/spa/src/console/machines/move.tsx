import { useState } from "react";
import type { NodeName, Placed } from "@/api/types/cluster";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { SelectField } from "@/ui/select-field";
import { Sheet } from "@/ui/sheet";
import { api } from "../console";
import { called } from "../words";
import { useWorkers } from "./draft";

export function Move({ machine, back }: { machine: Placed; back: () => void }) {
  const name = called(machine, machine.id);
  const [to, setTo] = useState<NodeName | undefined>();
  const workers = useWorkers().filter((worker) => worker !== machine.on);
  const [failure, setFailure] = useState<Failure | undefined>();
  return (
    <Sheet title={`Move ${name}`} breadth="narrow" close={back}>
      <Form
        submit="Move machine"
        does={async () => {
          const answer = await api.machine.move({ machine: machine.id, to });
          if (failed(answer)) return setFailure(answer);
          tell({ tone: "done", says: `Moving ${name}` });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <p className="text-body text-text">{`The machine moves to another worker without stopping: what runs inside goes on, its addresses stay, and its connections to the outside keep leaving through ${machine.on ?? "the worker it was on"} for a while before they are cut.`}</p>
        <SelectField<NodeName>
          label="To"
          shape="menu"
          none="The worker the cluster picks"
          options={workers.map((worker) => ({ value: worker, label: worker }))}
          chosen={to}
          choose={setTo}
        />
      </Form>
    </Sheet>
  );
}
