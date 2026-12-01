import { useEffect, useRef, useState } from "react";
import type { PersonId } from "@/api/types/access";
import { failed, type Failure } from "@/kit/failure";
import { act } from "@/ui/action";
import { Button } from "@/ui/button";
import { Callout } from "@/ui/callout";
import { Details } from "@/ui/details";
import type { Loading } from "@/ui/loading";
import { Moment } from "@/ui/moment";
import { PageHeading } from "@/ui/page-heading";
import { Problem } from "@/ui/problem";
import { Awaits } from "@/ui/gives-way";
import { Skeleton } from "@/ui/skeleton";
import { TextField } from "@/ui/text-field";
import { api } from "../console";
import { useKept } from "../current";
import type { Place } from "../places";

type Waiting = { what?: string; since: Date };

const again = "Check the code against what the program shows, or start again in the program: a code works for a short while only.";

export function Approve({ place }: { place: Extract<Place, { at: "approve" }> }) {
  const [code, setCode] = useState(place.code ?? "");
  const [answered, setAnswered] = useState<{ approved: PersonId } | Failure | undefined>(undefined);
  const [waiting, setWaiting] = useState<Loading<Waiting> | undefined>(undefined);
  const me = useKept(() => api.access.me({}), [], []);
  const first = useRef(true);
  const who = me.state === "ready" ? `${me.value.person.name ?? me.value.person.email}` : "you";

  useEffect(() => {
    if (code === "") {
      setWaiting(undefined);
      return;
    }
    let gone = false;
    setWaiting({ state: "waiting" });
    const timer = setTimeout(
      () => {
        first.current = false;
        void api.access.pairing({ code }).then((answer) => {
          if (gone) return;
          setWaiting(failed(answer) ? { state: "failed", failure: answer } : { state: "ready", value: { what: answer.what, since: new Date(answer.since) } });
        });
      },
      first.current ? 0 : 500,
    );
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [code]);

  return (
    <div className="flex max-w-form flex-col">
      <PageHeading
        title="Approve a program"
        says="A program without a browser of its own, such as vx on another computer, signs in by showing a code and this page's address. Type the code it shows to sign it in as you."
      />
      <div className="flex flex-col gap-l">
        <Awaits loading={me} waiting={<Skeleton shape="line" />} failed={() => <p className="text-body text-text">{`You are signed in as ${who}. The program will be signed in as ${who} too.`}</p>}>
          {() => <p className="text-body text-text">{`You are signed in as ${who}. The program will be signed in as ${who} too.`}</p>}
        </Awaits>
        <TextField
          label="Code"
          holds={code}
          set={(typed) => {
            setCode(typed);
            setAnswered(undefined);
          }}
          example="ABCD-EFGH"
          hint="The code the program shows. It works for a short while only."
          mono
        />
        {waiting?.state === "waiting" && <Skeleton shape="line" />}
        {waiting?.state === "ready" && !answered && (
          <Callout tone="note" title="Waiting with this code">
            <div className="flex flex-col gap-s">
              <Details<Waiting>
                of={waiting.value}
                fields={{
                  "What is asking": (one) => one.what ?? "The program did not say what it is",
                  "Waiting since": (one) => <Moment at={one.since} form="ago" />,
                }}
              />
              <p>If this is not a program you started yourself just now, do not approve it.</p>
            </div>
          </Callout>
        )}
        {waiting?.state === "failed" && !answered && (
          <Callout tone="problem" title="Nothing is waiting with this code">
            <div className="flex flex-col gap-s">
              <Problem of={waiting.failure} />
              <p>{again}</p>
            </div>
          </Callout>
        )}
        <div>
          <Button
            emphasis="primary"
            off={code === "" ? "Type the code first" : waiting?.state !== "ready" && "Nothing is waiting with this code"}
            does={() =>
              act({
                label: "Approve",
                does: async () => {
                  const answer = await api.access.approve({ code });
                  setAnswered(answer);
                  return answer;
                },
                asks: {
                  title: waiting?.state === "ready" && waiting.value.what ? `Sign in ${waiting.value.what}?` : `Sign in the program showing ${code}?`,
                  says: `Approve only a code you see on a program you started yourself. The program will be able to do everything ${who} can, until its session ends; it cannot be signed out from the console.`,
                  confirm: "Approve",
                },
                done: `Approved the program showing ${code}`,
              })
            }
          >
            Approve
          </Button>
        </div>
        {answered && !failed(answered) && (
          <Callout tone="note" title="Approved">
            {`The program showing ${code} is now signed in as ${who}. You can go back to it; this page can be closed.`}
          </Callout>
        )}
        {answered && failed(answered) && (
          <Callout tone="problem" title="That code did not work">
            <div className="flex flex-col gap-s">
              <Problem of={answered} />
              <p>{again}</p>
            </div>
          </Callout>
        )}
      </div>
    </div>
  );
}
