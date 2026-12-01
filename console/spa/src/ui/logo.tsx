import lockup from "./logo.svg?raw";
import lines from "./logo-mark.svg?raw";

export type LogoForm = "head" | "alone" | "mark";

function silent(svg: string): string {
  return svg.replace(/<svg\b[^>]*>/, (open) => open.replace(/\s(role|aria-label)="[^"]*"/g, "").replace("<svg", '<svg aria-hidden="true" focusable="false"'));
}

const drawings: Record<LogoForm, string> = { head: silent(lockup), alone: silent(lockup), mark: silent(lines) };
const heights: Record<LogoForm, number> = { head: 40, alone: 72, mark: 24 };

function margin(svg: string, height: number): number {
  const box = (svg.match(/viewBox="([^"]+)"/)?.[1] ?? "0 0 1 1").split(/\s+/).map(Number);
  const xs = [...svg.matchAll(/[ML]\s*(-?[\d.]+)[\s,]+-?[\d.]+/g)].map((point) => Number(point[1]));
  return xs.length === 0 ? 0 : ((Math.min(...xs) - (box[0] ?? 0)) / (box[3] ?? 1)) * height;
}

const shifts: Record<LogoForm, number> = { head: -margin(lockup, heights.head), alone: 0, mark: 0 };

export function Logo({ form }: { form: LogoForm }) {
  return (
    <span
      role="img"
      aria-label="virtax"
      className="inline-flex shrink-0 text-text [&>svg]:h-full [&>svg]:w-auto"
      style={{ height: heights[form], marginLeft: shifts[form] || undefined }}
      dangerouslySetInnerHTML={{ __html: drawings[form] }}
    />
  );
}

function icon(svg: string): string {
  const look = "<style>svg{color:#16181d}@media (prefers-color-scheme:dark){svg{color:#ecedef}}</style>";
  return `data:image/svg+xml,${encodeURIComponent(svg.replace(/<svg\b[^>]*>/, (open) => `${open}${look}`))}`;
}

export function showIcon() {
  const link = document.querySelector<HTMLLinkElement>("link[rel='icon']") ?? document.head.appendChild(document.createElement("link"));
  link.rel = "icon";
  link.type = "image/svg+xml";
  link.href = icon(lines);
}
