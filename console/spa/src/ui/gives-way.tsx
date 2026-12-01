import type { ReactNode } from "react";
import type { Failure } from "@/kit/failure";
import { cn } from "@/ui/lib/utils";
import { useLoading, type Loading, type Phase } from "@/ui/loading";
import { motion } from "@/ui/tokens";

export const fadeLength = { animationDuration: `${motion.base}ms` };

export const fadesOut = "pointer-events-none animate-out fade-out-0 fill-mode-forwards ease-leave";
export const fadesIn = "animate-in fade-in-0 fill-mode-backwards ease-settle";

export function GivesWay({ phase, waiting, children, className }: { phase: Phase; waiting: ReactNode; children: ReactNode; className?: string }) {
  return (
    <div className={cn("grid", className)}>
      {phase !== "over" && (
        <div aria-hidden className={cn("min-w-0 [grid-area:1/1]", phase === "quiet" && "invisible", phase === "leaving" && fadesOut)} style={phase === "leaving" ? fadeLength : undefined}>
          {waiting}
        </div>
      )}
      {(phase === "leaving" || phase === "over") && (
        <div className={cn("min-w-0 [grid-area:1/1]", phase === "leaving" && fadesIn)} style={phase === "leaving" ? fadeLength : undefined}>
          {children}
        </div>
      )}
    </div>
  );
}

export function Awaits<T>({
  loading,
  waiting,
  failed,
  children,
}: {
  loading: Loading<T>;
  waiting: ReactNode;
  failed?: (failure: Failure) => ReactNode;
  children: (value: T) => ReactNode;
}) {
  const { phase } = useLoading(loading);
  return (
    <GivesWay phase={phase} waiting={waiting}>
      {loading.state === "ready" ? children(loading.value) : loading.state === "failed" && failed ? failed(loading.failure) : waiting}
    </GivesWay>
  );
}
