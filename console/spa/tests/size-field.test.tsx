import { beforeAll, expect, test } from "bun:test";

type Kit = {
  React: typeof import("react");
  act: typeof import("react").act;
  createRoot: typeof import("react-dom/client").createRoot;
  SizeField: typeof import("../src/ui/size-field").SizeField;
};

let kit: Kit;

beforeAll(async () => {
  const React = await import("react");
  const { createRoot } = await import("react-dom/client");
  const { SizeField } = await import("../src/ui/size-field");
  kit = { React, act: React.act, createRoot, SizeField };
});

async function type(field: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await kit.act(async () => {
    setter.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

test("a size field is empty when what it holds becomes undefined, and keeps what was typed wrong", async () => {
  const { React, act, createRoot, SizeField } = kit;
  const handed: (number | undefined)[] = [];
  let setHolds: (next: number | undefined) => void = () => {};
  function Holder() {
    const [holds, set] = React.useState<number | undefined>(2 * 1024 ** 3);
    setHolds = set;
    return <SizeField label="Size" holds={holds} set={(next) => (handed.push(next), set(next))} />;
  }
  const at = document.createElement("div");
  document.body.append(at);
  const root = createRoot(at);
  await act(async () => root.render(<Holder />));
  const field = at.querySelector("input") as HTMLInputElement;
  expect(field.value).toBe("2");

  await act(async () => setHolds(undefined));
  expect(field.value).toBe("");

  await act(async () => setHolds(3 * 1024 ** 3));
  expect(field.value).toBe("3");

  await type(field, "lots");
  expect(handed.at(-1)).toBeUndefined();
  expect(field.value).toBe("lots");

  await act(async () => setHolds(512 * 1024 ** 2));
  expect(field.value).toBe("512");
  await act(async () => setHolds(undefined));
  expect(field.value).toBe("");

  await act(async () => root.unmount());
  at.remove();
}, 30_000);
