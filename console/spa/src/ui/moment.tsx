import { useSyncExternalStore } from "react";
import { Hint } from "./button";

export type Form = "ago" | "date" | "clock";

const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function two(value: number): string {
  return String(value).padStart(2, "0");
}

function day(at: Date, withYear: boolean): string {
  return withYear ? `${at.getDate()} ${months[at.getMonth()]} ${at.getFullYear()}` : `${at.getDate()} ${months[at.getMonth()]}`;
}

const zoned = new Intl.DateTimeFormat("en-GB", { timeZoneName: "short" });

export function ago(at: Date, now: number): string {
  const seconds = Math.round((at.getTime() - now) / 1000);
  const span = Math.abs(seconds);
  if (span < 5) return "just now";
  const units: [number, (count: number) => string][] = [
    [86400, (count) => (count === 1 ? "1 day" : `${count} days`)],
    [3600, (count) => `${count} h`],
    [60, (count) => `${count} min`],
    [1, (count) => `${count} s`],
  ];
  const [size, word] = units.find(([size]) => span >= size) ?? units[3];
  const said = word(Math.floor(span / size));
  return seconds < 0 ? `${said} ago` : `in ${said}`;
}

export function written(at: Date, form: Form, now: number): string {
  if (form === "ago") return ago(at, now);
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  if (form === "date") return `${day(at, true)} ${time}`;
  const today = new Date(now);
  const clock = `${time}:${two(at.getSeconds())}`;
  if (at.toDateString() === today.toDateString()) return clock;
  return `${day(at, at.getFullYear() !== today.getFullYear())} ${clock}`;
}

export function exactly(at: Date): string {
  const zone = zoned.formatToParts(at).find((part) => part.type === "timeZoneName")?.value ?? "";
  return `${day(at, true)} ${two(at.getHours())}:${two(at.getMinutes())}:${two(at.getSeconds())} ${zone}`.trim();
}

type Clock = { now: number; listeners: Set<() => void>; timer?: number; subscribe: (listener: () => void) => () => void };

const clocks = new Map<number, Clock>();

function clockOf(every: number): Clock {
  const known = clocks.get(every);
  if (known !== undefined) return known;
  const clock: Clock = {
    now: Date.now(),
    listeners: new Set(),
    subscribe: (listener) => {
      clock.listeners.add(listener);
      if (clock.timer === undefined) {
        clock.now = Date.now();
        clock.timer = window.setInterval(() => {
          clock.now = Date.now();
          for (const each of clock.listeners) each();
        }, every);
      }
      return () => {
        clock.listeners.delete(listener);
        if (clock.listeners.size > 0 || clock.timer === undefined) return;
        window.clearInterval(clock.timer);
        clock.timer = undefined;
      };
    },
  };
  clocks.set(every, clock);
  return clock;
}

const never = () => () => {};

function useNow(at: Date | undefined, ticking: boolean): number {
  const span = at === undefined ? 0 : Math.abs(at.getTime() - Date.now());
  const every = span < 60_000 ? 1000 : span < 3_600_000 ? 15_000 : 60_000;
  const live = ticking && at !== undefined;
  useSyncExternalStore(live ? clockOf(every).subscribe : never, () => (live ? clockOf(every).now : 0));
  return Date.now();
}

function Exactly({ at }: { at: Date }) {
  return <>{exactly(at)}</>;
}

export function Moment({ at, form }: { at: Date | undefined; form: Form }) {
  const now = useNow(at, form === "ago");
  if (!at) return <span className="text-faint">—</span>;
  return (
    <Hint says={<Exactly at={at} />}>
      <time dateTime={at.toISOString()} className="whitespace-nowrap tabular-nums">
        {written(at, form, now)}
      </time>
    </Hint>
  );
}
