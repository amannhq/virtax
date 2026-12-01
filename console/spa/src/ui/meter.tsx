import type { CSSProperties } from "react";
import { bytes } from "@/ui/byte-count";
import { cn } from "@/ui/lib/utils";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/ui/shadcn/tooltip";
import { motion } from "@/ui/tokens";

export type Fill = { label: string; amount: number; stress: "solid" | "soft" | "plain" };

export type Alarm = "none" | "warning" | "bad";

const least = 2;

function colourOf(fill: Fill, alarm: Alarm): string {
  if (fill.stress === "solid") return alarm === "warning" ? "var(--warning)" : alarm === "bad" ? "var(--danger)" : "var(--accent)";
  if (fill.stress === "soft") return "color-mix(in srgb, var(--accent) 50%, transparent)";
  return "var(--faint)";
}

function share(of: number, fills: Fill[]): string {
  if (of <= 0) return "0%";
  const taken = fills.reduce((sum, fill) => sum + Math.max(fill.amount, 0), 0);
  const percent = Math.round((taken / of) * 100);
  return taken > 0 && percent === 0 ? "less than 1%" : `${Math.min(percent, 100)}%`;
}

function Bar({ fills, of, alarm, thin }: { fills: Fill[]; of: number; alarm: Alarm; thin: boolean }) {
  return (
    <div className={cn("flex w-full overflow-hidden rounded-round bg-sunken", thin ? "h-xs" : "h-s")}>
      {fills.map((fill) => {
        const amount = Math.max(fill.amount, 0);
        const width = of > 0 ? (amount / of) * 100 : 0;
        const style: CSSProperties = {
          width: amount > 0 ? `max(${least}px, ${Math.min(width, 100)}%)` : "0",
          background: colourOf(fill, alarm),
          transition: `width ${motion.slow}ms cubic-bezier(0.2, 0, 0, 1)`,
        };
        return <div key={fill.label} className="h-full shrink-0 border-r border-surface last:border-r-0" style={style} />;
      })}
    </div>
  );
}

function Legend({ fills, of, rest, alarm }: { fills: Fill[]; of: number; rest: string; alarm: Alarm }) {
  const left = Math.max(of - fills.reduce((sum, fill) => sum + Math.max(fill.amount, 0), 0), 0);
  return (
    <div className="flex flex-wrap items-center gap-x-l gap-y-xs text-small">
      {fills.map((fill) => (
        <span key={fill.label} className="inline-flex items-center gap-xs">
          <span aria-hidden className="size-s rounded-[2px]" style={{ background: colourOf(fill, alarm) }} />
          <span className="text-muted">{fill.label}</span>
          <span className="text-text tabular-nums">{bytes(Math.max(fill.amount, 0))}</span>
        </span>
      ))}
      <span className="inline-flex items-center gap-xs">
        <span aria-hidden className="size-s rounded-[2px] border border-line bg-sunken" />
        <span className="text-muted">{rest}</span>
        <span className="text-text tabular-nums">{bytes(left)}</span>
      </span>
    </div>
  );
}

export function Meter({
  fills,
  of,
  rest,
  alarm = "none",
  shape = "whole",
}: {
  fills: Fill[];
  of: number;
  rest: string;
  alarm?: Alarm;
  shape?: "whole" | "cell";
}) {
  const taken = share(of, fills);
  if (shape === "cell") {
    return (
      <TooltipProvider delayDuration={300}>
        <Tooltip>
          <TooltipTrigger asChild>
            <span tabIndex={0} className="inline-flex items-center gap-s rounded-s outline-none focus-visible:ring-[3px] focus-visible:ring-focus" aria-label={`${taken} taken`}>
              <span className="w-[120px]">
                <Bar fills={fills} of={of} alarm={alarm} thin />
              </span>
              <span className="w-[72px] text-small text-muted tabular-nums">{taken}</span>
            </span>
          </TooltipTrigger>
          <TooltipContent side="top">
            <Legend fills={fills} of={of} rest={rest} alarm={alarm} />
          </TooltipContent>
        </Tooltip>
      </TooltipProvider>
    );
  }
  return (
    <div className="flex w-full flex-col gap-s">
      <Bar fills={fills} of={of} alarm={alarm} thin={false} />
      <Legend fills={fills} of={of} rest={rest} alarm={alarm} />
    </div>
  );
}
