import { useState } from "react";
import type { ImageName } from "@/api/types/images";
import type { CredentialId, Described, Disk, DiskId } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { Section } from "@/ui/section";
import { SelectField } from "@/ui/select-field";
import { Sheet } from "@/ui/sheet";
import { SizeField } from "@/ui/size-field";
import { TextField } from "@/ui/text-field";
import { api } from "../console";
import { settled, useKept } from "../current";
import { about } from "../about";
import { Describing } from "../describe";
import { close, go, here } from "../places";
import { CredentialField } from "../credential-field";
import { called } from "../words";

type Origin = "empty" | "image" | "url" | "copy";

const gib = 1024 ** 3;

export function NewDisk({ from, made, close: leave = close }: { from?: { copy: DiskId }; made?: (disk: Disk) => void; close?: () => void }) {
  const [origin, setOrigin] = useState<Origin>(from ? "copy" : "empty");
  const [size, setSize] = useState<number | undefined>(10 * gib);
  const [image, setImage] = useState("");
  const [signIn, setSignIn] = useState(false);
  const [credential, setCredential] = useState<CredentialId | undefined>(undefined);
  const [url, setUrl] = useState("");
  const [original, setOriginal] = useState<DiskId | undefined>(from?.copy);
  const [described, setDescribed] = useState<Described>({});
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  const disks = useKept(() => api.disk.list({}), about.disk, []);
  const copyable: Disk[] = disks.state === "ready" ? disks.value.disks.filter((disk) => disk.ready) : [];

  const unsaved =
    origin !== (from ? "copy" : "empty") ||
    size !== 10 * gib ||
    image !== "" ||
    signIn ||
    credential !== undefined ||
    url !== "" ||
    original !== from?.copy ||
    Boolean(described.name) ||
    Object.keys(described.labels ?? {}).length > 0 ||
    (described.tags ?? []).length > 0;

  const ready: true | string =
    origin === "empty"
      ? size === undefined
        ? "Type a size"
        : true
      : origin === "image"
        ? image === ""
          ? "Type an image"
          : true
        : origin === "url"
          ? url === ""
            ? "Type an address"
            : true
          : original === undefined
            ? "Choose a disk to copy"
            : true;

  async function create(): Promise<void> {
    const answer =
      origin === "empty"
        ? await api.disk.create({ size: size ?? 0, ...described })
        : origin === "image"
          ? await api.disk.fromImage({
              image: image as ImageName,
              credentials: credential,
              ...described,
            })
          : origin === "url"
            ? await api.disk.fromUrl({ url, ...described })
            : await api.disk.copy({ disk: original as DiskId, ...described });
    if (failed(answer)) {
      setFailure(answer);
      return;
    }
    tell({ tone: "done", says: `Created the disk ${called(answer, answer.id)}` });
    if (made) made(answer);
    else go({ at: "disks", open: answer.id, narrowed: here().narrowed });
    settled(() => api.disk.ready({ disk: answer.id }));
  }

  return (
    <Sheet title="New disk" breadth="narrow" unsaved={unsaved} close={leave}>
      <Form submit="Create disk" does={create} cancel={leave} failure={failure} ready={ready}>
        <Section title="What it holds">
          <SelectField<Origin>
            label="Start from"
            shape="cards"
            options={[
              { value: "empty", label: "Empty", says: "An empty ext4 file system of the size you choose." },
              { value: "image", label: "An OCI image", says: "The files of a container image, for an oci machine to boot from. The disk also keeps the command the image specifies." },
              { value: "url", label: "A disk image at an address", says: "A raw disk image, copied byte for byte, such as a system that boots through firmware." },
              { value: "copy", label: "A copy of a disk", says: "Everything another disk holds at this moment. No data is copied: both disks share it until one of them is written to." },
            ]}
            chosen={origin}
            choose={(next) => next !== undefined && setOrigin(next)}
          />
        </Section>
        {origin === "empty" && (
          <Section title="Size">
            <SizeField label="Size" holds={size} set={setSize} hint="It can be grown later, never shrunk." />
          </Section>
        )}
        {origin === "image" && (
          <Section title="Image" says="The image is downloaded and converted once, however many disks are made from it. The disk is ready when that has finished.">
            <div className="flex flex-col gap-l">
              <TextField label="Image" holds={image} set={setImage} example="docker.io/library/nginx:1.27" mono hint="In the usual registry format." />
              <CredentialField image={image} shown={signIn} show={setSignIn} chosen={credential} choose={setCredential} />
            </div>
          </Section>
        )}
        {origin === "url" && (
          <Section title="Address" says="The disk is ready once the whole image has been downloaded.">
            <TextField label="Address" holds={url} set={setUrl} example="https://example.com/images/debian-12.raw" mono />
          </Section>
        )}
        {origin === "copy" && (
          <Section
            title="Disk to copy"
            says="The copy holds what the disk holds at this moment, even while a machine is writing to it, as after a power cut. To record a machine's disks and memory at the same moment, capture a point instead."
          >
            <SelectField<DiskId>
              label="Disk"
              shape="menu"
              options={copyable.map((disk) => ({ value: disk.id, label: called(disk, disk.id), says: disk.frozen ? "frozen" : undefined }))}
              chosen={original}
              choose={setOriginal}
            />
          </Section>
        )}
        <Describing described={described} set={setDescribed} />
      </Form>
    </Sheet>
  );
}
