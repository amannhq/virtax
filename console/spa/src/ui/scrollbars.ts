import { motion, scrollbar } from "@/ui/tokens";

type Axis = "y" | "x";

type Bar = { way: HTMLDivElement; thumb: HTMLDivElement };

type Kept = {
  element: HTMLElement;
  bars: Record<Axis, Bar>;
  over: boolean;
  held: Axis | undefined;
  until: number;
  shown: boolean;
};

const kept = new Map<HTMLElement, Kept>();
let layer: HTMLDivElement | undefined;
let ticking = false;

function scrolls(element: Element): element is HTMLElement {
  if (!(element instanceof HTMLElement)) return false;
  const style = getComputedStyle(element);
  const y = /(auto|scroll)/.test(style.overflowY) && element.scrollHeight > element.clientHeight + 1;
  const x = /(auto|scroll)/.test(style.overflowX) && element.scrollWidth > element.clientWidth + 1;
  return y || x;
}

function colourOf(element: HTMLElement): { rest: string; held: string } {
  return element.closest("[data-terminal]")
    ? { rest: "color-mix(in srgb, var(--muted) 50%, transparent)", held: "var(--muted)" }
    : { rest: "var(--line-strong)", held: "var(--faint)" };
}

function headOf(element: HTMLElement): number {
  const head = element.querySelector(":scope thead, :scope > .grid > table > thead");
  return head instanceof HTMLElement && getComputedStyle(head).position === "sticky" ? head.getBoundingClientRect().height : 0;
}

function bar(axis: Axis, owner: () => Kept | undefined): Bar {
  const way = document.createElement("div");
  way.dataset.scrollWay = axis;
  way.style.cssText = "position:fixed;pointer-events:auto;";
  const thumb = document.createElement("div");
  thumb.style.cssText = `position:absolute;border-radius:9999px;transition:width ${motion.quick}ms, height ${motion.quick}ms, background-color ${motion.quick}ms;`;
  way.appendChild(thumb);
  thumb.addEventListener("pointerenter", () => {
    thumb.dataset.under = "";
    place();
  });
  thumb.addEventListener("pointerleave", () => {
    delete thumb.dataset.under;
    place();
  });
  thumb.addEventListener("pointerdown", (event) => {
    const one = owner();
    if (!one) return;
    event.preventDefault();
    event.stopPropagation();
    thumb.setPointerCapture(event.pointerId);
    one.held = axis;
    const start = axis === "y" ? event.clientY : event.clientX;
    const from = axis === "y" ? one.element.scrollTop : one.element.scrollLeft;
    const move = (moving: PointerEvent) => {
      const { span, length } = measure(one, axis);
      const room = axis === "y" ? one.element.scrollHeight - one.element.clientHeight : one.element.scrollWidth - one.element.clientWidth;
      const ratio = span - length > 0 ? room / (span - length) : 0;
      const by = ((axis === "y" ? moving.clientY : moving.clientX) - start) * ratio;
      if (axis === "y") one.element.scrollTop = from + by;
      else one.element.scrollLeft = from + by;
    };
    const up = () => {
      one.held = undefined;
      one.until = performance.now() + motion.hold;
      thumb.removeEventListener("pointermove", move);
      thumb.removeEventListener("pointerup", up);
      thumb.removeEventListener("pointercancel", up);
      wake();
    };
    thumb.addEventListener("pointermove", move);
    thumb.addEventListener("pointerup", up);
    thumb.addEventListener("pointercancel", up);
  });
  way.addEventListener("pointerdown", (event) => {
    const one = owner();
    if (!one || event.target !== way) return;
    event.preventDefault();
    const rect = thumb.getBoundingClientRect();
    const toward = axis === "y" ? (event.clientY < rect.top ? -1 : 1) : event.clientX < rect.left ? -1 : 1;
    one.element.scrollBy(axis === "y" ? { top: toward * one.element.clientHeight * 0.9, behavior: "smooth" } : { left: toward * one.element.clientWidth * 0.9, behavior: "smooth" });
  });
  way.addEventListener("pointerenter", () => {
    const one = owner();
    if (one) one.over = true;
  });
  return { way, thumb };
}

function measure(one: Kept, axis: Axis): { span: number; length: number; offset: number } {
  const element = one.element;
  const inset = scrollbar.inset;
  if (axis === "y") {
    const head = headOf(element);
    const span = element.clientHeight - head - 2 * inset;
    const length = Math.max(scrollbar.least, (span * element.clientHeight) / element.scrollHeight);
    const room = element.scrollHeight - element.clientHeight;
    const offset = room > 0 ? (element.scrollTop / room) * (span - length) : 0;
    return { span, length, offset };
  }
  const span = element.clientWidth - 2 * inset;
  const length = Math.max(scrollbar.least, (span * element.clientWidth) / element.scrollWidth);
  const room = element.scrollWidth - element.clientWidth;
  const offset = room > 0 ? (element.scrollLeft / room) * (span - length) : 0;
  return { span, length, offset };
}

function place(): void {
  const now = performance.now();
  let any = false;
  for (const one of kept.values()) {
    const element = one.element;
    const alive = element.isConnected;
    const showing = alive && (one.over || one.held !== undefined || now < one.until);
    if (!alive) {
      one.bars.y.way.remove();
      one.bars.x.way.remove();
      kept.delete(element);
      continue;
    }
    const rect = element.getBoundingClientRect();
    const colours = colourOf(element);
    for (const axis of ["y", "x"] as const) {
      const { way, thumb } = one.bars[axis];
      const room = axis === "y" ? element.scrollHeight - element.clientHeight : element.scrollWidth - element.clientWidth;
      const style = getComputedStyle(element);
      const can = room > 1 && /(auto|scroll)/.test(axis === "y" ? style.overflowY : style.overflowX);
      const visible = showing && can && rect.width > 0 && rect.height > 0;
      way.style.opacity = visible ? "1" : "0";
      way.style.transition = `opacity ${motion.base}ms`;
      way.style.pointerEvents = visible ? "auto" : "none";
      if (!can) continue;
      const big = thumb.dataset.under !== undefined || one.held === axis;
      const thickness = big ? scrollbar.held : scrollbar.thin;
      const { span, length, offset } = measure(one, axis);
      thumb.style.background = big ? colours.held : colours.rest;
      if (axis === "y") {
        const head = headOf(element);
        way.style.left = `${rect.left + element.clientLeft + element.clientWidth - scrollbar.held - scrollbar.inset}px`;
        way.style.top = `${rect.top + element.clientTop + head + scrollbar.inset}px`;
        way.style.width = `${scrollbar.held}px`;
        way.style.height = `${span}px`;
        thumb.style.right = "0";
        thumb.style.width = `${thickness}px`;
        thumb.style.top = `${offset}px`;
        thumb.style.height = `${length}px`;
      } else {
        way.style.left = `${rect.left + element.clientLeft + scrollbar.inset}px`;
        way.style.top = `${rect.top + element.clientTop + element.clientHeight - scrollbar.held - scrollbar.inset}px`;
        way.style.width = `${span}px`;
        way.style.height = `${scrollbar.held}px`;
        thumb.style.bottom = "0";
        thumb.style.height = `${thickness}px`;
        thumb.style.left = `${offset}px`;
        thumb.style.width = `${length}px`;
      }
    }
    one.shown = showing;
    if (showing) any = true;
  }
  if (any) wake();
}

function wake(): void {
  if (ticking) return;
  ticking = true;
  requestAnimationFrame(() => {
    ticking = false;
    place();
  });
}

function keep(element: HTMLElement): Kept {
  const found = kept.get(element);
  if (found) return found;
  layer ??= Object.assign(document.body.appendChild(document.createElement("div")), {});
  layer.dataset.scrollbars = "";
  layer.style.cssText = "position:fixed;inset:0;pointer-events:none;z-index:70;";
  let one: Kept | undefined;
  const owner = () => one;
  const bars = { y: bar("y", owner), x: bar("x", owner) };
  layer.appendChild(bars.y.way);
  layer.appendChild(bars.x.way);
  one = { element, bars, over: false, held: undefined, until: 0, shown: false };
  kept.set(element, one);
  element.addEventListener("pointerleave", (event) => {
    const into = event.relatedTarget;
    if (into instanceof Node && (bars.y.way.contains(into) || bars.x.way.contains(into))) return;
    if (one) {
      one.over = false;
      one.until = Math.max(one.until, performance.now());
    }
    wake();
  });
  for (const way of [bars.y.way, bars.x.way]) {
    way.addEventListener("pointerleave", (event) => {
      const into = event.relatedTarget;
      if (into instanceof Node && element.contains(into)) return;
      if (one) one.over = false;
      wake();
    });
  }
  return one;
}

export function installScrollbars(): void {
  document.addEventListener(
    "pointerover",
    (event) => {
      for (let at = event.target instanceof Element ? event.target : null; at && at !== document.body; at = at.parentElement) {
        if (at.closest("[data-scrollbars]")) return;
        if (scrolls(at)) keep(at).over = true;
      }
      wake();
    },
    { passive: true },
  );
  document.addEventListener(
    "scroll",
    (event) => {
      const element = event.target;
      if (!(element instanceof HTMLElement) || !scrolls(element)) return;
      keep(element).until = performance.now() + motion.hold;
      wake();
    },
    { capture: true, passive: true },
  );
  window.addEventListener("resize", wake, { passive: true });
}
