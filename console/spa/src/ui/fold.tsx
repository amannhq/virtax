import { useCallback, useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { InFold, useWrongFields } from "@/ui/form";
import { cn } from "@/ui/lib/utils";
import { motion } from "@/ui/tokens";

export function Fold({ title, now, changed = false, problem, children }: { title: string; now: string; changed?: boolean; problem?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const inside = useRef<HTMLDivElement>(null);
  const id = useId();
  const turnedByPerson = useRef(false);
  const around = useContext(InFold);
  const { first, tell } = useWrongFields();
  const wrong = first?.wrong;
  const show = useCallback(() => {
    around?.open();
    setOpen(true);
  }, [around]);
  const held = useMemo(
    () => ({
      tell: ((id, at, said, opens) => {
        tell(id, at, said, opens);
        around?.tell(id, at, said);
      }) as typeof tell,
      open: show,
    }),
    [tell, around, show],
  );
  const says = problem ?? (wrong ? `${wrong.label}: ${wrong.says}` : undefined);

  useEffect(() => {
    if (problem) setOpen(true);
  }, [problem]);

  useEffect(() => {
    if (!open || !turnedByPerson.current) return;
    turnedByPerson.current = false;
    const first = inside.current?.querySelector<HTMLElement>("input, textarea, button, [role=combobox], [tabindex]:not([tabindex='-1'])");
    first?.focus({ preventScroll: true });
  }, [open]);

  return (
    <div data-fold className="flex flex-col border-t border-line">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => {
          turnedByPerson.current = true;
          setOpen((now) => !now);
        }}
        className="group/fold flex h-row w-full min-w-0 items-center gap-s rounded-s px-xs text-left outline-none transition-colors duration-quick hover:bg-hover focus-visible:ring-[3px] focus-visible:ring-focus"
      >
        <ChevronRight aria-hidden className={cn("size-4 shrink-0 text-muted transition-transform", open && "rotate-90")} style={{ transitionDuration: `${motion.base}ms` }} />
        <span className="shrink-0 text-body font-medium text-text">{title}</span>
        {!open && (
          <span className={cn("ml-auto flex min-w-0 items-center gap-xs text-body", says ? "text-danger" : changed ? "text-text" : "text-muted")}>
            {changed && !says && <span aria-hidden className="size-[6px] shrink-0 rounded-round bg-accent" />}
            <span className="truncate">{says ?? now}</span>
          </span>
        )}
      </button>
      <div id={id} ref={inside} hidden={!open} className={cn("pt-s pb-l pl-l", open && "animate-in fade-in-0")} style={{ animationDuration: `${motion.base}ms` }}>
        <InFold.Provider value={held}>{children}</InFold.Provider>
      </div>
    </div>
  );
}
