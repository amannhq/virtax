import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { flushSync } from "react-dom";
import type { Failure } from "@/kit/failure";
import { Button } from "@/ui/button";
import { Problem } from "@/ui/problem";
import { acted } from "./action";

const Sent = createContext<Failure | undefined>(undefined);

export type Wrong = { label: string; says: string };
type Entry = { at: HTMLElement; wrong: Wrong; open?: () => void };
type Tell = (id: string, at: HTMLElement | null, wrong: Wrong | undefined, open?: () => void) => void;
const Fields = createContext<Tell | undefined>(undefined);

/** What a Fold gives the fields it holds: where to tell what they say is wrong, and how to open it, and every fold around it, to show them. */
export const InFold = createContext<{ tell: Tell; open: () => void } | undefined>(undefined);

/** The fields under a form or a fold that say what is typed in them is wrong, and the first of them from the top. */
export function useWrongFields(): { first: Entry | undefined; tell: Tell } {
  const [fields, setFields] = useState<ReadonlyMap<string, Entry>>(new Map());
  const tell = useCallback<Tell>((id, at, wrong, open) => {
    setFields((now) => {
      if (!now.has(id) && (!at || !wrong)) return now;
      const next = new Map(now);
      if (at && wrong) next.set(id, { at, wrong, open });
      else next.delete(id);
      return next;
    });
  }, []);
  const first = [...fields.values()].sort((one, other) => (one.at.compareDocumentPosition(other.at) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))[0];
  return { first, tell };
}

/** A number or size field tells the form and the fold it is in what it says is wrong with what is typed, so that the form is never sent while it does and a closed fold shows it; the span it gives back marks where the field stands, just before it. */
export function useWrongInForm(label: string, says: string | undefined): RefObject<HTMLSpanElement | null> {
  const tell = useContext(Fields);
  const fold = useContext(InFold);
  const id = useId();
  const at = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const wrong = says === undefined ? undefined : { label, says };
    tell?.(id, at.current, wrong, fold?.open);
    fold?.tell(id, at.current, wrong);
  }, [tell, fold, id, label, says]);
  useLayoutEffect(
    () => () => {
      tell?.(id, null, undefined);
      fold?.tell(id, null, undefined);
    },
    [tell, fold, id],
  );
  return at;
}

export function useFormProblem(label: string): string | undefined {
  const failure = useContext(Sent);
  if (!failure) return undefined;
  const named = failure["field"];
  return typeof named === "string" && named.toLowerCase() === label.toLowerCase() ? failure.reason : undefined;
}

export function Form({
  submit,
  does,
  cancel,
  failure,
  ready = true,
  children,
}: {
  submit: string;
  does: () => Promise<void>;
  cancel: () => void;
  failure?: Failure;
  ready?: true | string;
  children: ReactNode;
}) {
  const [sending, setSending] = useState(false);
  const top = useRef<HTMLDivElement>(null);
  const { first, tell } = useWrongFields();
  const wrong = first?.wrong;

  const toTheWrongField = () => {
    if (!first) return;
    if (first.open) flushSync(first.open);
    first.at.nextElementSibling?.querySelector<HTMLElement>("input, textarea")?.focus();
  };

  useEffect(() => {
    if (failure) top.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [failure]);

  const send = async () => {
    if (sending || ready !== true || wrong) return;
    setSending(true);
    try {
      await does();
      acted();
    } finally {
      setSending(false);
    }
  };

  return (
    <Fields.Provider value={tell}>
    <Sent.Provider value={failure}>
      <form
        noValidate
        className="flex min-h-full flex-col"
        onSubmit={(event) => {
          event.preventDefault();
          void send();
        }}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || event.nativeEvent.isComposing || event.defaultPrevented) return;
          const target = event.target as HTMLElement;
          const oneLine = target instanceof HTMLInputElement && target.type !== "checkbox" && target.type !== "radio";
          if (event.metaKey || event.ctrlKey || oneLine) {
            event.preventDefault();
            if (wrong) toTheWrongField();
            else void send();
          }
        }}
      >
        <fieldset disabled={sending} className="flex min-w-0 flex-1 flex-col gap-xl">
          {failure && (
            <div ref={top} className="scroll-mt-xl rounded-m bg-danger-soft p-m">
              <Problem of={failure} />
            </div>
          )}
          {children}
        </fieldset>
        <div className="sticky -bottom-xl z-sticky mt-xl -mb-xl flex items-center justify-end gap-s border-t border-line bg-[var(--behind,var(--surface))] py-l">
          <Button emphasis="plain" does={cancel}>
            Cancel
          </Button>
          <Button emphasis="primary" does={send} busy={sending} off={wrong ? `${wrong.label}: ${wrong.says}` : ready === true ? false : ready}>
            {submit}
          </Button>
        </div>
      </form>
    </Sent.Provider>
    </Fields.Provider>
  );
}
