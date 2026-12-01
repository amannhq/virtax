import { useState } from "react";
import type { RegistryCredential, SecretRef } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { SelectField } from "@/ui/select-field";
import { Sheet } from "@/ui/sheet";
import { TextField } from "@/ui/text-field";
import { api } from "../console";
import { SecretField } from "../secret-field";
import { titled } from "./words";

type Password = "same" | "typed" | "secret";

export function ChangeSignIn({ credential, close }: { credential: RegistryCredential; close: () => void }) {
  const [username, setUsername] = useState(credential.username);
  const [password, setPassword] = useState<Password>("same");
  const [typed, setTyped] = useState("");
  const [secret, setSecret] = useState<SecretRef | undefined>(credential.secret);
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  const unsaved = username !== credential.username || password !== "same";

  return (
    <Sheet title={`User name and password of ${titled(credential)}`} breadth="narrow" unsaved={unsaved} close={close}>
      <Form
        submit="Save"
        ready={
          username === ""
            ? "Type the user name"
            : password === "typed" && typed === ""
              ? "Type the password"
              : password === "secret" && secret === undefined
                ? "Choose the secret"
                : username === credential.username && password === "same"
                  ? "Change the user name or the password first"
                  : true
        }
        does={async () => {
          const answer = await api.registryCredential.update({
            credential: credential.id,
            username,
            password: password === "same" ? undefined : password === "typed" ? typed : (secret as SecretRef),
          });
          if (failed(answer)) {
            setFailure(answer);
            return;
          }
          tell({ tone: "done", says: `Saved the registry credentials ${titled(answer)}` });
          close();
        }}
        cancel={close}
        failure={failure}
      >
        <p className="text-body text-text">{`These credentials are for ${credential.registry}. The registry cannot be changed. To use another registry, save new credentials.`}</p>
        <div className="flex flex-col gap-l">
          <TextField label="User name" holds={username} set={setUsername} mono />
          <SelectField<Password>
            label="Password"
            shape="segments"
            options={[
              { value: "same", label: "Keep it" },
              { value: "typed", label: "Type a new one" },
              { value: "secret", label: "From a secret" },
            ]}
            chosen={password}
            choose={(next) => next && setPassword(next)}
            hint="Images fetched from now on are fetched with what is saved here."
          />
          {password === "typed" && <TextField label="New password" holds={typed} set={setTyped} hidden mono hint="Stored encrypted. It is not shown again, here or anywhere else." />}
          {password === "secret" && <SecretField label="Password" holds={secret} set={setSecret} hint="The secret's value is used as the password each time an image is fetched." />}
        </div>
      </Form>
    </Sheet>
  );
}
