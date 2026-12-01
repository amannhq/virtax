import type { Described } from "@/api/types/model";
import { limits } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Fold } from "@/ui/fold";
import { Form } from "@/ui/form";
import { LabelsField } from "@/ui/labels-field";
import { tell } from "@/ui/notice";
import { Section } from "@/ui/section";
import { Sheet } from "@/ui/sheet";
import { TextField } from "@/ui/text-field";
import { useState } from "react";

export function Describing({ described, set }: { described: Described; set: (next: Described) => void }) {
  return (
    <Section title="Name, labels and tags" says="These help people tell things apart and find them again; virtax gives them no meaning.">
      <div className="flex flex-col gap-l">
        <TextField
          label="Name"
          holds={described.name ?? ""}
          set={(name) => set({ ...described, name })}
          hint={`At most ${limits.name} characters. Names do not have to be unique; only the id identifies an item.`}
          optional
        />
        <LabelsField labels={described.labels ?? {}} tags={described.tags ?? []} set={(next) => set({ ...described, ...next })} limits={limits} />
      </div>
    </Section>
  );
}

function same(a: Described, b: Described): boolean {
  return JSON.stringify([a.name ?? "", a.labels ?? {}, a.tags ?? []]) === JSON.stringify([b.name ?? "", b.labels ?? {}, b.tags ?? []]);
}

export function Describe({ thing, title, update, close }: { thing: Described; title: string; update: (as: Described) => Promise<unknown>; close?: () => void }) {
  const back = close ?? (() => history.back());
  const [editing, setEditing] = useState<Described>({ name: thing.name, labels: { ...(thing.labels ?? {}) }, tags: [...(thing.tags ?? [])] });
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  return (
    <Sheet title={title} breadth="narrow" unsaved={!same(editing, thing)} close={back}>
      <Form
        submit="Save"
        does={async () => {
          const answer = await update(editing);
          if (failed(answer)) {
            setFailure(answer);
            return;
          }
          tell({ tone: "done", says: "Saved" });
          back();
        }}
        cancel={back}
        failure={failure}
      >
        <Describing described={editing} set={setEditing} />
      </Form>
    </Sheet>
  );
}

export function NameField({ described, set }: { described: Described; set: (next: Described) => void }) {
  return <TextField label="Name" holds={described.name ?? ""} set={(name) => set({ ...described, name })} hint="Names need not be unique. The id tells things apart." optional />;
}

export function labelsNow(described: Described): string {
  const labels = Object.keys(described.labels ?? {}).length;
  const tags = (described.tags ?? []).length;
  if (labels === 0 && tags === 0) return "None";
  return [labels > 0 && `${labels} ${labels === 1 ? "label" : "labels"}`, tags > 0 && `${tags} ${tags === 1 ? "tag" : "tags"}`].filter(Boolean).join(", ");
}

export function LabelsFold({ described, set }: { described: Described; set: (next: Described) => void }) {
  return (
    <Fold title="Labels and tags" now={labelsNow(described)} changed={Object.keys(described.labels ?? {}).length > 0 || (described.tags ?? []).length > 0}>
      <LabelsField labels={described.labels ?? {}} tags={described.tags ?? []} set={(next) => set({ ...described, ...next })} limits={limits} />
    </Fold>
  );
}
