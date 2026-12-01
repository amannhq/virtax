import { useEffect, useRef, useState } from "react";
import type { Failure } from "@/kit/failure";
import { motion } from "@/ui/tokens";

export type Loading<T> =
  | { state: "waiting" }
  | { state: "failed"; failure: Failure }
  | { state: "ready"; value: T; again?: boolean };

export type Phase = "quiet" | "waiting" | "leaving" | "over";

const frames = 2 * 16;

function lessMotion(): boolean {
  return typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function useWaited(waiting: boolean): Phase {
  const [phase, setPhase] = useState<Phase>(waiting ? "quiet" : "over");
  const since = useRef(0);

  useEffect(() => {
    if (waiting) {
      if (phase === "waiting") return;
      if (phase === "leaving") {
        since.current = performance.now();
        setPhase("waiting");
        return;
      }
      setPhase("quiet");
      const timer = setTimeout(() => {
        since.current = performance.now();
        setPhase("waiting");
      }, motion.wait);
      return () => clearTimeout(timer);
    }
    if (phase === "quiet") {
      setPhase("over");
      return;
    }
    if (phase === "waiting") {
      const left = Math.max(motion.hold - (performance.now() - since.current), 0);
      const timer = setTimeout(() => setPhase(lessMotion() ? "over" : "leaving"), left);
      return () => clearTimeout(timer);
    }
    if (phase === "leaving") {
      const timer = setTimeout(() => setPhase("over"), motion.base + frames);
      return () => clearTimeout(timer);
    }
  }, [waiting, phase]);

  if (waiting && phase === "over") return "quiet";
  if (waiting && phase === "leaving") return "waiting";
  if (!waiting && phase === "quiet") return "over";
  return phase;
}

export function useLoading<T>(loading: Loading<T>): { face: Loading<T> | undefined; leaving: boolean; phase: Phase } {
  const phase = useWaited(loading.state === "waiting");
  const face = phase === "quiet" ? undefined : phase === "waiting" ? ({ state: "waiting" } as const) : loading;
  return { face, leaving: phase === "leaving", phase };
}
