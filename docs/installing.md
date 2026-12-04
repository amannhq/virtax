# Installing

A release of virtax is published as files in a bucket: `vx` and `virtax-install` for your computer, the server programs and the guest files for the nodes, and the two SDKs. The official releases are at `https://storage.googleapis.com/virtax-releases`. `releases/latest` names the newest version, and `releases/<version>/` holds that version's files with their `SHA256SUMS` and a `manifest.json`.

## vx

```sh
curl -fsSL https://storage.googleapis.com/virtax-releases/install-vx.sh | sh
```

The script downloads `vx` for your system (Linux or macOS), checks it against the release's checksums, and puts it in `~/.local/bin`. It takes these variables:

| Variable | What it does |
|---|---|
| `VIRTAX_VERSION` | install this version, such as `0.1.1`, in place of the newest |
| `VIRTAX_INSTALL_DIR` | install into this directory in place of `~/.local/bin` |
| `VIRTAX_BASE_URL` | download from another bucket |

`vx version` says which release a `vx` is and the commit it was built from. [vx and the SDK](vx-and-sdk.md) says how to sign in, and how to install the SDKs.

## A cluster

`virtax-install` sets up a cluster from your computer over SSH, from one file that describes it, `cluster.toml`. Download it for your computer from the newest release, as `virtax-install-darwin-arm64` or `virtax-install-linux-x86_64`:

```sh
curl -fsSLO https://storage.googleapis.com/virtax-releases/latest/virtax-install-linux-x86_64
chmod +x virtax-install-linux-x86_64
mv virtax-install-linux-x86_64 virtax-install
```

### What the servers need

- Ubuntu or Debian on x86-64, with systemd.
- SSH from your computer that needs no password (your `~/.ssh/config`, ssh-agent and `ProxyJump` are used), and `sudo` that needs no password: `ssh <target> 'sudo -n true'` must work.
- Workers also need `/dev/kvm`, and a kernel the release carries virtax's host module for. `manifest.json` lists those kernels, and `virtax-install up` prints them.
- Shared block storage for the pool that every worker reaches, such as an NVMe over TCP target. For a single worker that only tries virtax out, a file on the worker can be the pool.

### Writing cluster.toml

```sh
./virtax-install init
```

writes a starter `cluster.toml` with every setting explained in comments (`init PATH` writes it elsewhere, and `--force` writes over a file that is there). Fill in your servers. A small cluster looks like this:

```toml
[release]
url = "https://storage.googleapis.com/virtax-releases"
version = "0.1.1"                       # or "latest"

[cluster]
name_servers = ["1.1.1.1", "8.8.8.8"]
# move_still = 0.05                # how long a moving VM is held still for the switch, what a move aims at (default: 0.05)
# move_still_at_most = 1           # the longest a moving VM may be held still before the switch is called off (default: 1)
# raise_after = 3600               # how long every node must have been able to apply newer rules before the leader raises them (default: 3600; 0 = at once)

[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["203.0.113.10/32"]
only = [{ from = 10000, to = 65535 }]

[[cluster.ranges]]
name = "hosts"
use = "hosts"
blocks = ["203.0.113.11/32"]

[cluster.api]
hostname = "api.example.com"

[cluster.console]
hostname = "console.example.com"

[[control]]
name = "control-1"
ssh = "ubuntu@192.0.2.10"
at = "192.0.2.10"

[[worker]]
name = "worker-1"
ssh = "ubuntu@192.0.2.20"
at = "192.0.2.20"
outside = "eth0"

[worker.storage]
local = "/var/lib/virtax/storage"

[worker.storage.target]
paths = ["198.51.100.180:4420", "198.51.100.181:4420"]
subsystem = "nqn.2024-08.com.example:virtax-block"
host_nqn = "nqn.2014-08.com.example:worker-1"
host_id = "00000000-0000-4000-8000-000000000001"

[worker.storage.pools.storage-1]
nguid = "00000000-0000-4000-8000-0000000000aa"

[[ingress]]
name = "ingress-1"
ssh = "ubuntu@192.0.2.11"
at = "192.0.2.11"
addresses = ["203.0.113.10", "203.0.113.11"]
dns = { address = "203.0.113.11", name = "ns1.example.com" }
```

- `[release]` says where the nodes download the release from, and which version. Left out, it is the official bucket at `latest`.
- `[cluster]` is the part every node shares. `addresses` is the block machines' nets get their addresses from, `10.64.0.0/10` unless you say; change it only if it clashes with your own network. `name_servers` are the servers machines' lookups go to. `dead_after` (30 seconds), `left_behind` (3600 seconds) and `sessions_last` (30 days) are in seconds. `move_still` (0.05 seconds) and `move_still_at_most` (1 second) say how long a moving machine is held still: what a move aims at, and the longest before its switch is called off and tried again (see [Moving machines](cluster.md#moving-machines)). They may be fractions, must be more than zero, and `move_still` may not be longer than `move_still_at_most`. `raise_after` (3600 seconds) is how long every node must have been able to apply newer rules before the leader raises the cluster's rules to them, zero for at once: until the raise an upgrade can be taken back, every node given the release before again; from the raise on it cannot (see [Builds and rules](cluster.md#builds-and-rules)). A node of a release from before it refuses a configuration that has the key, so `up` refuses to set it with a release that does not say it knows it.
- `[[cluster.ranges]]` are the outside addresses, for public ports and gateways (`use = "ports"`) or for hosts (`use = "hosts"`). Every address of a range must also be in some ingress node's `addresses` and reach that node. When ports share an address with hosts or DNS, `only` keeps them off 53, 80 and 443.
- `[cluster.api]` and `[cluster.console]` give the API and the console a name on the hosts addresses, each with a certificate, optionally limited to some callers with `from`. Point the names at the hosts addresses in DNS.
- `[cluster.sign_in]` names an OpenID Connect provider (`issuer`, `client`, `secret`, `console`, and `admit` with `domains` and `emails`), for the console and `vx login`. Without it, you use the cluster with API keys.
- `[[cluster.issuers]]` are where certificates come from: `kind = "acme"` (with `directory`, `email`, `challenges`, and an `account` for external account binding) or `kind = "ca"`; `default_issuer` names the one used unless a caller says. Without any, `virtax-install` makes a certificate authority of its own named `default`, so that TLS works from the start.
- `[[cluster.host_services]]` and `[[cluster.guest_services]]` add [services](overview.md#inside-an-oci-machine) from OCI images, and `[cluster.telemetry]` sends telemetry to a collector: see [Monitoring](monitoring.md). Every program `virtax-install` starts is given it: `virtax-control`, the `virtax-console` beside it, `virtax-worker` (which sends on its machine monitors' traces and logs), its storage server and `virtax-ingress`. Without it, none of them sends anything.
- `[[control]]` are the control nodes: one, three so that the cluster keeps working while one is down, or five so that it keeps working while two are. `virtax-install` refuses an even number and more than five. `ssh` is how your computer reaches the server, `at` where the other nodes reach it. `listen` and `console_listen` change where the API (port 7400) and the console (port 7480) listen.
- `[[worker]]` are the workers. `outside` is the card with the default route, which machines' traffic to the outside leaves by. `[worker.storage]` names the local directory a worker keeps writes in before they reach the pool, the NVMe over TCP target with this worker's own `host_nqn` and `host_id` (make one with `uuidgen`), and the pool's volumes by their NGUID, or a file pool (`file` and `size`). A worker takes its share of the pool from the cluster as it needs it. The rest of a worker's settings, such as how far its memory is overcommitted and putting memory away to a file, are in [The cluster](cluster.md#a-workers-settings).
- `[[ingress]]` are the ingress nodes. `addresses` are the outside addresses the server already has, and `dns` the address and name of its DNS server for the cluster's [zones](reaching-machines.md#zones). `virtax-install` does not add addresses to cards.

### Setting it up

```sh
./virtax-install up cluster.toml --dry-run
./virtax-install up cluster.toml
```

`--dry-run` checks `cluster.toml` and every node's configuration made from it, and touches no server. Without it, `up`:

1. Makes the cluster's secrets the first time and keeps them in `.virtax-state/`, beside `cluster.toml` (`--state DIR` puts them elsewhere): the key that seals secrets (`kek`), the nodes' shared key (`node-key`), the certificate authority it made (`ca.pem`, `ca-key.pem`) and the API key it makes for itself (`api-key`). Keep this directory private and out of version control.
2. Checks every server over SSH before it changes any, and names every one that is not fit.
3. Installs or updates the control nodes and their consoles, one at a time, and makes an API key named `virtax-install`.
4. Reaches the leading control node through an SSH tunnel, so that control nodes on a private network work.
5. Joins new workers and waits until each one reports. Then it updates each worker that changed, one at a time: it drains it (`--drain-timeout`, 600 seconds unless given), updates it, waits for it to report and undrains it. Then it drains and removes the workers that are no longer in `cluster.toml`.
6. Joins new ingress nodes, updates those that changed, and removes those that are gone.

A node that has not changed is not touched. When it is done, `up` prints where the API and the console are, and where the API key is.

### After setting it up

The API key in `.virtax-state/api-key` works with `vx`:

```sh
export VIRTAX_API_KEY=$(cat .virtax-state/api-key)
export VIRTAX_API=https://api.example.com
vx node list
```

With `[cluster.api]`, the API's outside name is `https://` and that name. Without it, `VIRTAX_API` is a control node's address, which only reaches the API from inside your network. When the cluster uses the certificate authority `virtax-install` made, tell `vx` to trust it with `SSL_CERT_FILE=.virtax-state/ca.pem`.

### Changing and upgrading a cluster

Run `up` again after any change to `cluster.toml`: a new node, a node taken out, another setting, or another `[release] version`. The cluster serves throughout. Its nodes run different builds for as long as the upgrade lasts; [The cluster](cluster.md#builds-and-rules) says how the cluster handles that.

## A release of your own

To run virtax from your own build, make a release on an Ubuntu 24.04 x86-64 machine set up with `./setup`:

```sh
./release/build 0.1.1
./release/publish 0.1.1 gs://your-bucket
```

`release/build` writes the release's files to `dist/0.1.1/`, with the host module for each kernel listed in `release/kernels`. `release/build-cli 0.1.1`, run on macOS, adds `vx` and `virtax-install` for that system. `release/publish` uploads them to a Google Cloud Storage bucket, with `install-vx.sh` and the SDKs' registries, and makes the version the newest unless given `--no-latest`. Then set `[release] url` to the bucket's address, `https://storage.googleapis.com/your-bucket`.
