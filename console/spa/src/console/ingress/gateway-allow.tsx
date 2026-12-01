import { useState } from "react";
import type { Gateway } from "@/api/types/gateways";
import type { AddressBlock } from "@/api/types/ingress";
import { failed, type Failure } from "@/kit/failure";
import { Form } from "@/ui/form";
import { tell } from "@/ui/notice";
import { Section } from "@/ui/section";
import { Sheet } from "@/ui/sheet";
import { api } from "../console";
import { BlocksField, blocksOf } from "./blocks-field";
import { gatewayCalled } from "./gateway-actions";
import { sameBlocks } from "./port-allow";

export function GatewayAllow({ gateway, done }: { gateway: Gateway; done: () => void }) {
  const [blocks, setBlocks] = useState<AddressBlock[]>(gateway.from ?? []);
  const [failure, setFailure] = useState<Failure | undefined>(undefined);
  return (
    <Sheet title={`Who may connect to ${gatewayCalled(gateway)}`} unsaved={!sameBlocks(blocks, gateway.from)} close={done}>
      <Form
        submit="Save"
        does={async () => {
          const answer = await api.gateway.allow({ gateway: gateway.id, from: blocksOf(blocks) });
          if (failed(answer)) {
            setFailure(answer);
            return;
          }
          tell({ tone: "done", says: `Saved who may connect to ${gatewayCalled(gateway)}` });
          done();
        }}
        cancel={done}
        failure={failure}
      >
        <Section title="Who may connect" says="A client from anywhere else is not answered at all, and a session from one that is no longer allowed is ended.">
          <BlocksField holds={blocks} set={setBlocks} />
        </Section>
      </Form>
    </Sheet>
  );
}
