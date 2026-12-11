import { beforeAll, expect, test } from "bun:test";

type Kit = {
  React: typeof import("react");
  act: typeof import("react").act;
  createRoot: typeof import("react-dom/client").createRoot;
  Form: typeof import("../src/ui/form").Form;
  Fold: typeof import("../src/ui/fold").Fold;
  NumberField: typeof import("../src/ui/number-field").NumberField;
  TextField: typeof import("../src/ui/text-field").TextField;
};

let kit: Kit;

beforeAll(async () => {
  const React = await import("react");
  const { createRoot } = await import("react-dom/client");
  const { Form } = await import("../src/ui/form");
  const { Fold } = await import("../src/ui/fold");
  const { NumberField } = await import("../src/ui/number-field");
  const { TextField } = await import("../src/ui/text-field");
  kit = { React, act: React.act, createRoot, Form, Fold, NumberField, TextField };
});

const settle = (ms = 30) => kit.act(async () => new Promise((later) => setTimeout(later, ms)));

async function type(field: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await kit.act(async () => {
    setter.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function input(label: string): HTMLInputElement {
  const named = [...document.querySelectorAll("label")].find((one) => one.textContent?.trim().replace(/ \(optional\)$/, "") === label)!;
  const id = named.getAttribute("for");
  return (id ? document.getElementById(id) : named.parentElement?.querySelector("input")) as HTMLInputElement;
}

function row(title: string): HTMLButtonElement {
  return [...document.querySelectorAll("button[aria-expanded]")].find((one) => one.textContent?.startsWith(title)) as HTMLButtonElement;
}

async function shown(problem?: string): Promise<{ sent: () => number; done: () => Promise<void> }> {
  const { React, Form, Fold, NumberField, TextField } = kit;
  let sent = 0;
  function Sheet() {
    const [count, setCount] = React.useState<number | undefined>(1);
    const [name, setName] = React.useState("web");
    return (
      <Form submit="Save" does={async () => void (sent += 1)} cancel={() => {}}>
        <TextField label="Name" holds={name} set={setName} />
        <Fold title="Outer" now="outer now" problem={problem}>
          <Fold title="Inner" now="inner now">
            <NumberField label="Count" holds={count} set={setCount} least={1} />
          </Fold>
        </Fold>
      </Form>
    );
  }
  const at = document.createElement("div");
  document.body.append(at);
  const root = kit.createRoot(at);
  await kit.act(async () => root.render(<Sheet />));
  return {
    sent: () => sent,
    done: async () => {
      await kit.act(async () => root.unmount());
      at.remove();
    },
  };
}

test("a field wrong inside a fold inside a fold is named on the outer row, and Enter opens both with the keyboard in the field", async () => {
  const sheet = await shown();
  await kit.act(async () => row("Outer").click());
  await kit.act(async () => row("Inner").click());
  await type(input("Count"), "0");
  await kit.act(async () => row("Inner").click());
  await kit.act(async () => row("Outer").click());
  await settle();
  expect(row("Outer").getAttribute("aria-expanded")).toBe("false");
  expect(row("Outer").textContent).toBe("OuterCount: At least 1");
  const name = input("Name");
  name.focus();
  await kit.act(async () => name.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  await settle();
  expect(row("Outer").getAttribute("aria-expanded")).toBe("true");
  expect(row("Inner").getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement).toBe(input("Count"));
  expect(sheet.sent()).toBe(0);
  await sheet.done();
}, 30_000);

test("control's problem stands on a closed fold's row before a field's own words", async () => {
  const sheet = await shown("the machine has a block or a net of this name already");
  await settle();
  if (row("Outer").getAttribute("aria-expanded") === "true") await kit.act(async () => row("Outer").click());
  await kit.act(async () => row("Outer").click());
  await kit.act(async () => row("Inner").click());
  await type(input("Count"), "0");
  await kit.act(async () => row("Outer").click());
  await settle();
  expect(row("Outer").getAttribute("aria-expanded")).toBe("false");
  expect(row("Outer").textContent).toBe("Outerthe machine has a block or a net of this name already");
  await sheet.done();
}, 30_000);
