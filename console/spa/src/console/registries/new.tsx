import { useState } from "react";
import type { Described, RegistryCredential, RegistryName, SecretRef } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { Section } from "@/ui/section";
import { SelectField } from "@/ui/select-field";
import { Sheet } from "@/ui/sheet";
import { TextField } from "@/ui/text-field";
import { api } from "../console";
import { Describing } from "../describe";
import { SecretField } from "../secret-field";
import { titled } from "./words";

export type Password = "typed" | "secret";

export function NewCredential({ registry, made, close }: { registry?: RegistryName; made: (credential: RegistryCredential) => void; close: () => void }) {
  const [host, setHost] = useState(registry ?? "");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState<Password>("typed");
  const [typed, setTyped] = useState("");
  const [secret, setSecret] = useState<SecretRef | undefined>(undefined);
  const [described, setDescribed] = useState<Described>({});
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  const unsaved =
    host !== (registry ?? "") ||
    username !== "" ||
    password !== "typed" ||
    typed !== "" ||
    secret !== undefined ||
    (described.name ?? "") !== "" ||
    Object.keys(described.labels ?? {}).length > 0 ||
    (described.tags ?? []).length > 0;

  return (
    <Sheet title="New registry credentials" breadth="narrow" unsaved={unsaved} close={close}>
      <Form
        submit="Save credentials"
        ready={host === "" ? "Type the registry" : username === "" ? "Type the user name" : (password === "typed" ? typed === "" : secret === undefined) ? "Give the password" : true}
        does={async () => {
          const answer = await api.registryCredential.create({ registry: host, username, password: password === "typed" ? typed : (secret as SecretRef), ...described });
          if (failed(answer)) {
            setFailure(answer);
            return;
          }
          tell({ tone: "done", says: `Saved the registry credentials ${titled(answer)}` });
          made(answer);
        }}
        cancel={close}
        failure={failure}
      >
        <Section title="Sign-in" says="Save them once, then pick them wherever a disk is made from a private image in this registry. They are only sent to this registry.">
          <div className="flex flex-col gap-l">
            <TextField label="Registry" holds={host} set={setHost} example="ghcr.io" mono hint="As the names of its images begin. Docker Hub is docker.io." />
            <TextField label="User name" holds={username} set={setUsername} mono />
            <SelectField<Password>
              label="Password"
              shape="segments"
              options={[
                { value: "typed", label: "Type it here" },
                { value: "secret", label: "From a secret" },
              ]}
              chosen={password}
              choose={(next) => next && setPassword(next)}
            />
            {password === "typed" ? (
              <TextField
                label="Password"
                holds={typed}
                set={setTyped}
                hidden
                mono
                hint="Stored encrypted and never shown again, here or anywhere else. You can use an access token if the registry issues them."
              />
            ) : (
              <SecretField label="Password" holds={secret} set={setSecret} hint="The secret's value is used as the password each time an image is fetched, and is never shown." />
            )}
          </div>
        </Section>
        <Describing described={described} set={setDescribed} />
      </Form>
    </Sheet>
  );
}
