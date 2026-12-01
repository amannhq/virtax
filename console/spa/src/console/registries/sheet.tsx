import { useEffect, useState } from "react";
import type { CredentialId, RegistryCredential } from "@/api/types/model";
import { Button } from "@/ui/button";
import { Callout } from "@/ui/callout";
import { CopyText } from "@/ui/copy";
import { Details } from "@/ui/details";
import { Labels } from "@/ui/labels";
import { ActionMenu } from "@/ui/menu";
import { Moment } from "@/ui/moment";
import { Problem } from "@/ui/problem";
import { Sheet } from "@/ui/sheet";
import { api } from "../console";
import { Behind, useKept } from "../current";
import { about } from "../about";
import { Describe } from "../describe";
import { close, go } from "../places";
import { credentialActions, type CredentialForm } from "./actions";
import { ChangeSignIn } from "./change";
import { titled } from "./words";

let starting: { id: CredentialId; form: CredentialForm } | undefined;

export function openWith(id: CredentialId, form: CredentialForm): void {
  starting = { id, form };
}

export function CredentialSheet({ id }: { id: CredentialId }) {
  const credential = useKept(() => api.registryCredential.get({ credential: id }), about.credential, [id]);
  const [doing, setDoing] = useState<CredentialForm | undefined>(() => (starting?.id === id ? starting.form : undefined));

  useEffect(() => {
    starting = undefined;
  }, []);

  const open = (form: CredentialForm) => setDoing(form);
  const shut = () => setDoing(undefined);

  if (credential.state === "failed") {
    return (
      <Sheet title="Registry credentials" id={<CopyText value={id} />} close={close}>
        <Callout tone="problem" title="These registry credentials could not be shown">
          <Problem of={credential.failure} />
        </Callout>
      </Sheet>
    );
  }
  const shown: RegistryCredential | undefined = credential.state === "ready" ? credential.value : undefined;

  return (
    <Sheet
      title={shown ? titled(shown) : "Registry credentials"}
      id={<CopyText value={id} />}
      labels={shown && <Labels labels={shown.labels} tags={shown.tags} fit="all" />}
      actions={shown && <ActionMenu actions={credentialActions(shown, open)} />}
      close={close}
    >
      <Behind since={credential.behind} />
      <Details<RegistryCredential>
        of={shown}
        fields={{
          Registry: (one) => <CopyText value={one.registry} />,
          "User name": (one) => <CopyText value={one.username} />,
          Password: (one) => {
            const from = one.secret;
            return from ? (
              <Button emphasis="quiet" does={() => go({ at: "secrets", open: from.store })}>
                {`Read from the secret ${from.name}`}
              </Button>
            ) : (
              "Kept with these credentials, never shown"
            );
          },
          Made: (one) => <Moment at={new Date(one.made)} form="ago" />,
        }}
      />
      {shown && doing === "sign-in" && <ChangeSignIn credential={shown} close={shut} />}
      {shown && doing === "describe" && (
        <Describe thing={shown} title={`Name, labels and tags of ${titled(shown)}`} update={(as) => api.registryCredential.update({ credential: id, ...as })} close={shut} />
      )}
    </Sheet>
  );
}
