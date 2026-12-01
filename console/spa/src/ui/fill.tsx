import { createContext, useContext, useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";

type Root = { add: (table: HTMLElement) => () => void };

const FillRoot = createContext<Root | null>(null);

function rootOf(top: RefObject<HTMLElement | null>): Root {
  const tables = new Set<HTMLElement>();
  let marked: HTMLElement[] = [];
  let pending = false;
  const soon = () => {
    if (pending) return;
    pending = true;
    queueMicrotask(() => {
      pending = false;
      settle();
    });
  };
  const settle = () => {
    for (const element of marked) element.removeAttribute("data-fills");
    marked = [];
    const root = top.current;
    if (!root) return;
    const alone = [...tables].filter((table) => {
      const section = table.closest("section");
      return root.contains(table) && !(section && root.contains(section));
    });
    if (alone.length !== 1) return;
    for (let element: HTMLElement | null = alone[0]; element && element !== root; element = element.parentElement) {
      element.setAttribute("data-fills", "");
      marked.push(element);
    }
  };
  return {
    add(table) {
      tables.add(table);
      soon();
      return () => {
        tables.delete(table);
        soon();
      };
    },
  };
}

export function Fills({ top, children }: { top: RefObject<HTMLElement | null>; children: ReactNode }) {
  const root = useRef<Root | null>(null);
  root.current ??= rootOf(top);
  return <FillRoot.Provider value={root.current}>{children}</FillRoot.Provider>;
}

export function useFills(table: RefObject<HTMLElement | null>): void {
  const root = useContext(FillRoot);
  useLayoutEffect(() => {
    if (!root || !table.current) return;
    return root.add(table.current);
  }, [root, table]);
}
