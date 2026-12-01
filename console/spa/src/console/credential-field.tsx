import { useState } from "react";
import type { CredentialId, RegistryCredential } from "@/api/types/model";
import { Button } from "@/ui/button";
import { SelectField } from "@/ui/select-field";
import { Skeleton } from "@/ui/skeleton";
import { about } from "./about";
import { api } from "./console";
import { useKept } from "./current";
import { NewCredential } from "./registries/new";
import { registryOf, signsIn } from "./registries/words";


export function CredentialField({
  image,
  shown,
  show,
  chosen,
  choose,
}: {
  image: string;
  shown: boolean;
  show: (shown: boolean) => void;
  chosen: CredentialId | undefined;
  choose: (next: CredentialId | undefined) => void;
}) {
  const credentials = useKept(() => api.registryCredential.list({}), about.credential, []);
  const [adding, setAdding] = useState(false);
  const registry = registryOf(image);

  if (!shown) {
    return (
      <div>
        <Button emphasis="quiet" size="small" does={() => show(true)}>
          Use registry credentials
        </Button>
      </div>
    );
  }
  if (credentials.state !== "ready") return <Skeleton shape="button" />;
  const offered = [...credentials.value.credentials].sort(
    (a, b) =>
      Number(b.registry === registry) - Number(a.registry === registry) || a.registry.localeCompare(b.registry) || a.username.localeCompare(b.username),
  );

  return (
    <div className="flex flex-col gap-s">
      {offered.length === 0 ? (
        <p className="text-body text-text">No registry credentials are saved yet.</p>
      ) : (
        <SelectField<CredentialId>
          label="Registry credentials"
          shape="menu"
          options={offered.map((one: RegistryCredential) => ({
            value: one.id,
            label: one.name ?? signsIn(one),
            says: one.name ? signsIn(one) : undefined,
            off: registry !== undefined && one.registry !== registry ? `For ${one.registry}, not for this image's registry` : undefined,
          }))}
          chosen={chosen}
          choose={choose}
          hint="Used to sign in when the image is fetched. They are only sent to their own registry."
        />
      )}
      <div className="flex flex-wrap items-center gap-s">
        <Button emphasis="quiet" size="small" does={() => setAdding(true)}>
          New registry credentials
        </Button>
        <Button
          emphasis="quiet"
          size="small"
          does={() => {
            choose(undefined);
            show(false);
          }}
        >
          Fetch without signing in
        </Button>
      </div>
      {adding && (
        <NewCredential
          registry={registry}
          made={(one) => {
            choose(one.id);
            setAdding(false);
          }}
          close={() => setAdding(false)}
        />
      )}
    </div>
  );
}
