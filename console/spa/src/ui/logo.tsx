export type LogoForm = "head" | "alone";

const drawings = import.meta.glob<string>("./logo.svg", { query: "?raw", import: "default", eager: true });
export const drawing: string | undefined = drawings["./logo.svg"];

const heights: Record<LogoForm, string> = { head: "h-xl", alone: "h-[40px]" };

export function Logo({ form }: { form: LogoForm }) {
  if (drawing === undefined)
    return (
      <span role="img" aria-label="virtax" className={`inline-flex items-center font-mono font-strong text-text ${form === "alone" ? "text-title" : "text-large"} ${heights[form]}`}>
        virtax
      </span>
    );
  return (
    <span
      role="img"
      aria-label="virtax"
      className={`inline-flex text-text [&>svg]:h-full [&>svg]:w-auto ${heights[form]}`}
      dangerouslySetInnerHTML={{ __html: drawing }}
    />
  );
}

function icon(svg: string): string {
  const look = "<style>svg{color:#16181d}@media (prefers-color-scheme:dark){svg{color:#ecedef}}</style>";
  const shown = svg.replace(/<svg\b[^>]*>/, (open) => `${open}${look}`);
  return `data:image/svg+xml,${encodeURIComponent(shown)}`;
}

export function showIcon() {
  if (drawing === undefined) return;
  const link = document.querySelector<HTMLLinkElement>("link[rel='icon']") ?? document.head.appendChild(document.createElement("link"));
  link.rel = "icon";
  link.type = "image/svg+xml";
  link.href = icon(drawing);
}
