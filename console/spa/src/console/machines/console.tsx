import { useCallback, useEffect, useRef, useState } from "react";
import type { Connection } from "@/api/api";
import type { Placed } from "@/api/types/cluster";
import type { Chunk } from "@/api/types/init";
import { fail } from "@/kit/failure";
import { Callout } from "@/ui/callout";
import { Terminal, type Session } from "@/ui/terminal";
import { api } from "../console";

export const settle = 1000;

export const broke = () => fail("unavailable", "the connection broke");

export function SerialConsole({ machine }: { machine: Placed }) {
  const running = machine.phase === "running";
  const [session, setSession] = useState<Session>({ state: "connecting" });
  const [round, setRound] = useState(0);
  const connection = useRef<Connection<Chunk> | undefined>(undefined);

  useEffect(() => {
    if (!running) return;
    setSession({ state: "connecting" });
    let written: Uint8Array[] = [];
    let opened = false;
    const open = api.machine.console({ machine: machine.id }).open({
      item: (item) => {
        written = [...written, item.bytes];
        opened = true;
        setSession({ state: "open", written });
      },
      end: (ending) => {
        opened = true;
        setSession({ state: "failed", failure: ending.failure ?? broke(), written });
      },
    });
    connection.current = open;
    const shown = window.setTimeout(() => {
      if (!opened) setSession({ state: "open", written });
    }, settle);
    return () => {
      window.clearTimeout(shown);
      connection.current = undefined;
      open.close();
    };
  }, [machine.id, running, round]);

  const type = useCallback((bytes: Uint8Array) => connection.current?.send({ bytes }), []);

  if (!running) {
    return (
      <Callout tone="note" title="The serial console works while the machine runs">
        {`This machine is ${machine.phase}. Start it, resume it or wake it to reach its serial port.`}
      </Callout>
    );
  }
  return (
    <div className="flex flex-col gap-m">
      <p className="text-body text-muted">
        {machine.shape.kind === "efi"
          ? "The machine's serial port: what its system writes there, and a way to type into it. For an efi machine it is the only way in beside its nets."
          : "The machine's serial port: what its kernel and init write there, and a way to type into it. It works whatever runs inside."}
      </p>
      <div>
        <Terminal session={session} type={type} again={() => setRound((now) => now + 1)} againLabel="Connect again" />
      </div>
    </div>
  );
}
