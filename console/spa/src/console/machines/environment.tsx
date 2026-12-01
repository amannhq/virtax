import { useState } from "react";
import type { Placed } from "@/api/types/cluster";
import type { Environment } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { Sheet } from "@/ui/sheet";
import { api } from "../console";
import { called } from "../words";
import { EnvironmentFields } from "./environment-fields";

function environmentOf(machine: Placed): Environment {
  const inside = machine.inside ?? {};
  return {
    ...(inside.env !== undefined ? { env: inside.env } : {}),
    ...(inside.envFrom !== undefined ? { envFrom: inside.envFrom } : {}),
    ...(inside.files !== undefined ? { files: inside.files } : {}),
  };
}

export function EnvironmentForm({ machine, back }: { machine: Placed; back: () => void }) {
  const name = called(machine, machine.id);
  const [own] = useState(() => environmentOf(machine));
  const [environment, setEnvironment] = useState<Environment>(own);
  const [failure, setFailure] = useState<Failure | undefined>();
  return (
    <Sheet title={`Variables and secret files of ${name}`} breadth="narrow" close={back} unsaved={JSON.stringify(environment) !== JSON.stringify(own)}>
      <Form
        submit="Save"
        does={async () => {
          const answer = await api.inside.environment({ machine: machine.id, ...environment });
          if (failed(answer)) return setFailure(answer);
          tell({ tone: "done", says: `Saved the variables and secret files of ${name}` });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <p className="text-body text-text">
          These take the place of what the machine has now. In a running machine they reach what is started afterwards: a command run inside, and the machine's own command when it starts again. What already runs keeps what it was given.
        </p>
        <EnvironmentFields holds={environment} set={setEnvironment} />
      </Form>
    </Sheet>
  );
}
