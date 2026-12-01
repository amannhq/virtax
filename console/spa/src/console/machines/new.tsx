import { useEffect, useState } from "react";
import type { NodeName } from "@/api/types/cluster";
import type { DiskId, PointId } from "@/api/types/model";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { NumberField } from "@/ui/number-field";
import { Fold } from "@/ui/fold";
import { SelectField } from "@/ui/select-field";
import { Sheet } from "@/ui/sheet";
import { SizeField } from "@/ui/size-field";
import { StatusMark } from "@/ui/status";
import { api } from "../console";
import { LabelsFold, NameField } from "../describe";
import { close, go } from "../places";
import { shortened } from "../words";
import { bytes } from "@/ui/byte-count";
import { blankFrom, linedUpFor, make, preferredNetwork, sizes, useFreeDisks, useNetworks, useWorkers, type Draft, type Size, type Step } from "./draft";
import { EnvironmentFields } from "./environment-fields";
import { DiskFields, disksNow, FirstNetwork, NetFields, netsNow } from "./new-devices";
import { CommandFields, commandNow, RunFields, runNow } from "./new-run";
import { StartFrom } from "./new-start";
import { ServicesField, useGuestServices } from "./services-field";

export function NewMachine({ from }: { from?: { point: PointId } | { disk: DiskId } }) {
  const [start, setStart] = useState<Draft>(() => blankFrom(from));
  const [draft, set] = useState<Draft>(start);
  const [steps, setSteps] = useState<Step[]>([]);
  const [failure, setFailure] = useState<Failure | undefined>();
  const disks = useFreeDisks();
  const workers = useWorkers();
  const networks = useNetworks();
  const services = useGuestServices();
  const boot = draft.boot;
  const image = boot.by === "disk" ? disks.find((disk) => disk.id === boot.disk)?.says : undefined;
  const fromPoint = from && "point" in from ? from.point : undefined;

  useEffect(() => {
    if (fromPoint === undefined) return;
    let here = true;
    void api.point.get({ point: fromPoint }).then((point) => {
      if (!here || failed(point)) return;
      const linedUp = linedUpFor(point);
      setStart((now) => ({ ...now, linedUp }));
      set((now) => (now.point === fromPoint && now.linedUp.length === 0 ? { ...now, linedUp } : now));
    });
    return () => {
      here = false;
    };
  }, [fromPoint]);

  const preferred = preferredNetwork(networks)?.id;
  useEffect(() => {
    if (preferred === undefined || fromPoint !== undefined) return;
    const withNet = (now: Draft): Draft =>
      now.devices.some((device) => device.kind === "net") ? now : { ...now, devices: [...now.devices, { kind: "net", name: "eth0", network: preferred, egress: true }] };
    setStart((now) => withNet(now));
    set((now) => (JSON.stringify(now.devices) === JSON.stringify(start.devices) ? withNet(now) : now));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [preferred, fromPoint]);

  const sized = draft.origin !== "point";
  const oci = draft.origin === "oci";
  const size: Size | undefined = draft.custom ? undefined : sizes.find((one) => one.cpus === draft.cpus && one.memory === draft.memory);
  const ready: true | string =
    draft.origin === "point" && draft.point === undefined
      ? "Choose a point"
      : draft.boot.by === "image" && draft.boot.image === ""
        ? "Name an image"
        : draft.boot.by === "url" && draft.boot.url === ""
          ? "Give the address of a disk image"
          : draft.boot.by === "disk" && draft.boot.disk === undefined
            ? "Choose a boot disk"
            : sized && (draft.cpus === undefined || draft.memory === undefined)
              ? "Set the processors and memory"
              : true;
  const environment = draft.environment;
  const counted = (count: number, one: string, many: string) => (count > 0 ? `${count} ${count === 1 ? one : many}` : undefined);
  const variablesNow =
    [counted(Object.keys(environment.env ?? {}).length, "variable", "variables"), counted((environment.envFrom ?? []).length, "secret store", "secret stores"), counted((environment.files ?? []).length, "secret file", "secret files")]
      .filter(Boolean)
      .join(", ") || "None";
  const advancedNow = [
    oci ? runNow(draft.run, image) : undefined,
    sized && (draft.most?.cpus !== undefined || draft.most?.memory !== undefined)
      ? `can grow to ${[draft.most?.cpus !== undefined ? `${draft.most.cpus} ${draft.most.cpus === 1 ? "CPU" : "CPUs"}` : undefined, draft.most?.memory !== undefined ? bytes(draft.most.memory) : undefined].filter(Boolean).join(" and ")}`
      : undefined,
    draft.on ? `on ${draft.on}` : "any worker",
  ]
    .filter(Boolean)
    .join(", ");
  const sentence = (line: string) => line.charAt(0).toUpperCase() + line.slice(1);
  const devicesStart = JSON.stringify(start.devices);
  const sizeLabel = (one: Size) => `${one.cpus} ${one.cpus === 1 ? "CPU" : "CPUs"} · ${bytes(one.memory)}`;

  return (
    <Sheet title="New machine" breadth="wide" close={close} unsaved={JSON.stringify(draft) !== JSON.stringify(start)}>
      <Form
        submit="Create machine"
        does={async () => {
          setFailure(undefined);
          const made = await make(draft, setSteps);
          if (failed(made)) {
            setFailure(made);
            return;
          }
          tell({ tone: "done", says: `Created ${draft.described.name || shortened(made.machine)}` });
          go({ at: "machines", open: made.machine });
        }}
        cancel={close}
        failure={failure}
        ready={ready}
      >
        <div className="flex flex-col gap-l">
          <StartFrom draft={draft} set={set} />
          <NameField described={draft.described} set={(described) => set({ ...draft, described })} />
          {sized && (
            <div className="flex flex-col gap-s">
              <SelectField<Size | "custom">
                label="Size"
                shape="segments"
                options={[...sizes.map((one) => ({ value: one, label: sizeLabel(one) })), { value: "custom" as const, label: "Custom" }]}
                chosen={size ?? "custom"}
                choose={(next) => next && set(next === "custom" ? { ...draft, custom: true } : { ...draft, custom: false, cpus: next.cpus, memory: next.memory })}
              />
              {size === undefined && (
                <div className="grid grid-cols-2 items-start gap-m">
                  <NumberField label="Processors" unit="processors" holds={draft.cpus} set={(cpus) => set({ ...draft, cpus })} least={1} />
                  <SizeField label="Memory" holds={draft.memory} set={(memory) => set({ ...draft, memory })} />
                </div>
              )}
            </div>
          )}
          {sized && <FirstNetwork draft={draft} set={set} />}
        </div>
        <div className="flex flex-col">
          {oci && (
            <Fold title="Command" now={commandNow(draft.run, image)} changed={draft.run.command !== undefined || draft.run.args !== undefined}>
              <CommandFields run={draft.run} set={(run) => set({ ...draft, run })} image={image} />
            </Fold>
          )}
          {oci && (
            <Fold title="Variables" now={variablesNow} changed={variablesNow !== "None"}>
              <EnvironmentFields holds={draft.environment} set={(environment) => set({ ...draft, environment })} />
            </Fold>
          )}
          <Fold
            title="Disks"
            now={disksNow(draft)}
            changed={draft.devices.some((device) => device.kind === "block") || draft.boot.by === "same" || draft.linedUp.some((device) => device.kind === "block" && device.use === "same")}
          >
            <DiskFields draft={draft} set={set} />
          </Fold>
          <Fold title="Networking" now={netsNow(draft, networks)} changed={JSON.stringify(draft.devices.filter((device) => device.kind === "net")) !== JSON.stringify(JSON.parse(devicesStart).filter((device: { kind: string }) => device.kind === "net"))}>
            <NetFields draft={draft} set={set} />
          </Fold>
          {oci && services.length > 0 && (
            <Fold title="Guest services" now={draft.services.length === 0 ? "None" : draft.services.map((uses) => uses.service).join(", ")} changed={draft.services.length > 0}>
              <ServicesField holds={draft.services} set={(next) => set({ ...draft, services: next })} />
            </Fold>
          )}
          <Fold
            title="Advanced"
            now={sentence(advancedNow)}
            changed={
              draft.run.workdir !== undefined ||
              draft.run.user !== undefined ||
              draft.run.stopSignal !== undefined ||
              draft.run.whenItEnds !== undefined ||
              draft.most?.cpus !== undefined ||
              draft.most?.memory !== undefined ||
              draft.on !== undefined
            }
          >
            <div className="flex flex-col gap-l">
              {oci && <RunFields run={draft.run} set={(run) => set({ ...draft, run })} image={image} />}
              {sized && (
                <div className="grid grid-cols-2 items-start gap-m">
                  <NumberField
                    label="Can grow to"
                    unit="processors"
                    holds={draft.most?.cpus}
                    set={(cpus) => set({ ...draft, most: { ...draft.most, cpus } })}
                    least={1}
                    hint="The most it can be resized to while it runs."
                    optional
                  />
                  <SizeField label="And to" holds={draft.most?.memory} set={(memory) => set({ ...draft, most: { ...draft.most, memory } })} optional />
                </div>
              )}
              <SelectField<NodeName>
                label="Worker"
                shape="menu"
                none="Any worker"
                options={workers.map((worker) => ({ value: worker, label: worker }))}
                chosen={draft.on}
                choose={(on) => set({ ...draft, on })}
              />
            </div>
          </Fold>
          <div className="border-b border-line">
            <LabelsFold described={draft.described} set={(described) => set({ ...draft, described })} />
          </div>
        </div>
        {steps.length > 0 && (
          <ul className="grid grid-cols-[max-content_1fr] items-center gap-s">
            {steps.map((step) => (
              <li key={step.says} className="col-span-2 grid grid-cols-subgrid items-center">
                <StatusMark tone={step.state === "done" ? "good" : step.state === "failed" ? "bad" : step.state === "doing" ? "busy" : "resting"} label={step.state === "waiting" ? "to do" : step.state} />
                <span className="text-body text-text">{step.says}</span>
              </li>
            ))}
          </ul>
        )}
      </Form>
    </Sheet>
  );
}
