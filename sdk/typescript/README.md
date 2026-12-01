# @virtax/sdk

The TypeScript client of virtax's control API, for Node 22+ and Bun.

## Install

The package is not published yet. Build it from a commit of this repository and install the tarball:

```sh
git clone git@github.com:boxd-sh/virtax.git && cd virtax && git checkout <commit>
cd sdk/typescript && bun install && npm pack --pack-destination /tmp
cd /your/project && npm install /tmp/virtax-sdk-0.1.0.tgz
```

`npm pack` builds the package first (`prepack`). The tarball holds the compiled code, its type declarations, the TypeScript sources and the protos it reads, and it declares its own dependencies. Nothing is looked up in this repository afterwards.

## Use

```ts
import { connect } from "@virtax/sdk";

const client = await connect({ endpoint: "https://api.virtax.example.com", apiKey: process.env.VIRTAX_API_KEY });
const machines = await client.machine.list();
```

`endpoint` is either the cluster's own name or address (plaintext on port 7400; the client follows the leader) or `https://` and the name the API has outside the cluster (TLS on 443).

## Test against a fake control plane

`@virtax/sdk/testing` holds the fake control plane the SDK's own tests use. It answers at the wire, so a test exercises the real client:

```ts
import { connect } from "@virtax/sdk";
import { control } from "@virtax/sdk/testing";

const cluster = await control();
const client = await connect({ endpoint: "api.virtax.example" });
// ... use client; cluster.state holds what the fake knows
await cluster.close();
```

While a fake runs, every client in the same process reaches it whatever endpoint it is given.

The fake keeps what it is told in memory and answers as the control API does. Two options let a test say what happens inside a machine:

```ts
const cluster = await control({
  exec: async (exec, files) => {
    if (exec.command[0] === "initdb") {
      files.set("/data/PG_VERSION", { type: "ENTRY_TYPE_FILE", bytes: new TextEncoder().encode("17\n") });
      return { output: "initialized\n", code: 0 };
    }
    return { errors: `${exec.command[0]}: not found\n`, code: 127 };
  },
  handlers: { "Network.List": () => ({ networks: [] }) },
});
```

- `exec` answers every `machine.exec`: it is given the command, its environment, user, directory and everything sent on its input, and the machine's files, which are the files `machine.fs` reads and writes. It answers with output, errors and an exit code or a signal.
- `handlers` replaces any call of the control API by its service and method, such as `"Fs.Read"` or `"Machine.Start"`, with a function that takes the gRPC call and answers its wire message.
- `cluster.files(machine)` is that machine's files, to set up before a test or look at after it.

