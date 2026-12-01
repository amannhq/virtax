import type { Placed } from "../types/cluster";
import type { Line } from "../types/init";
import type { MachineId } from "../types/machine";
import { between, pick, type World } from "./state";
import { seedTree, type Seeding, type Tree } from "./tree";

export function imageOf(world: World, machine: Placed): string | undefined {
  const boot = machine.shape.devices.find((device) => device.kind === "block" && device.name === "boot");
  if (!boot || boot.kind !== "block") return undefined;
  return world.disks.find((disk) => disk.id === boot.disk)?.says?.image;
}

export function flavour(world: World, machine: Placed): Seeding["kind"] {
  const image = imageOf(world, machine) ?? "";
  const name = machine.name ?? "";
  if (image.includes("nginx") || name.startsWith("web")) return "web";
  if (image.includes("postgres")) return "postgres";
  if (image.includes("redis")) return "redis";
  if (image.includes("build-runner")) return "build";
  if (image.includes("python")) return "python";
  if (image.includes("api")) return "api";
  return "plain";
}

export function userOf(world: World, machine: Placed): string {
  return machine.inside?.user ?? world.disks.find((disk) => machine.shape.devices.some((device) => device.kind === "block" && device.name === "boot" && device.disk === disk.id))?.says?.user ?? "root";
}

export function treeOf(world: World, machine: Placed): Tree {
  let tree = world.trees.get(machine.id);
  if (!tree) {
    tree = seedTree({ hostname: machine.name ?? machine.id, user: userOf(world, machine), kind: flavour(world, machine) });
    world.trees.set(machine.id, tree);
  }
  return tree;
}

const paths = ["/", "/pricing", "/docs", "/api/v1/invoices", "/api/v1/accounts/me", "/assets/app.4f9c2d.js", "/favicon.ico", "/healthz", "/login"];
const agents = ["Mozilla/5.0 (Macintosh; Intel Mac OS X 14_6) AppleWebKit/605.1.15", "curl/8.10.1", "Mozilla/5.0 (X11; Linux x86_64) Firefox/133.0", "kube-probe/1.31"];

function address(): string {
  return `${pick([81, 92, 145, 176, 203])}.${between(1, 254)}.${between(1, 254)}.${between(1, 254)}`;
}

export function lineFor(kind: Seeding["kind"], at: Date): Omit<Line, "at"> {
  const clock = at.toISOString();
  switch (kind) {
    case "web": {
      const status = pick([200, 200, 200, 200, 304, 301, 404, 200, 499]);
      return { stream: "output", line: `${address()} - - [${at.toUTCString()}] "GET ${pick(paths)} HTTP/2.0" ${status} ${between(120, 48000)} "-" "${pick(agents)}"` };
    }
    case "api": {
      if (Math.random() < 0.08) return { stream: "errors", line: `{"level":"warn","time":"${clock}","msg":"slow query","duration_ms":${between(250, 1800)},"query":"select_invoices_by_account"}` };
      return { stream: "output", line: `{"level":"info","time":"${clock}","msg":"request","method":"${pick(["GET", "GET", "POST", "PATCH"])}","path":"${pick(paths.filter((path) => path.startsWith("/api")))}","status":${pick([200, 200, 201, 204, 400, 401])},"duration_ms":${between(2, 140)}}` };
    }
    case "postgres":
      return pick([
        { stream: "errors", line: `${clock.replace("T", " ").slice(0, 23)} UTC [${between(1000, 9000)}] LOG:  checkpoint starting: time` },
        { stream: "errors", line: `${clock.replace("T", " ").slice(0, 23)} UTC [${between(1000, 9000)}] LOG:  checkpoint complete: wrote ${between(40, 900)} buffers (${(Math.random() * 3).toFixed(1)}%); 0 WAL file(s) added, 0 removed, 1 recycled; write=${(Math.random() * 30).toFixed(3)} s` },
        { stream: "errors", line: `${clock.replace("T", " ").slice(0, 23)} UTC [${between(1000, 9000)}] LOG:  connection authorized: user=app database=acme application_name=api` },
        { stream: "errors", line: `${clock.replace("T", " ").slice(0, 23)} UTC [${between(1000, 9000)}] LOG:  automatic vacuum of table "acme.public.invoices": index scans: 1` },
      ] as const);
    case "redis":
      return pick([
        { stream: "output", line: `1:M ${at.toUTCString().slice(5, 25)}.${between(100, 999)} * 100 changes in 300 seconds. Saving...` },
        { stream: "output", line: `1:M ${at.toUTCString().slice(5, 25)}.${between(100, 999)} * Background saving started by pid ${between(100, 9000)}` },
        { stream: "output", line: `${between(100, 9000)}:C ${at.toUTCString().slice(5, 25)}.${between(100, 999)} * DB saved on disk` },
      ] as const);
    case "build":
      return pick([
        { stream: "output", line: `[job ${between(48000, 49000)}] step ${between(1, 9)}/9: go test ./... (${between(1, 300)}s)` },
        { stream: "output", line: `[job ${between(48000, 49000)}] cache hit: go-mod-${between(1000, 9999)} (${between(10, 900)} MiB)` },
        { stream: "output", line: `[runner] waiting for jobs on queue acme/default` },
        { stream: "errors", line: `[job ${between(48000, 49000)}] warning: flaky test TestInvoiceRounding retried` },
      ] as const);
    case "python":
      return pick([
        { stream: "output", line: `${clock} INFO worker: picked job ${between(100000, 999999)} from queue emails` },
        { stream: "output", line: `${clock} INFO worker: job done in ${between(20, 900)}ms` },
        { stream: "errors", line: `${clock} WARNING worker: retrying job ${between(100000, 999999)} (attempt ${between(2, 4)}/5): ReadTimeout` },
      ] as const);
    default:
      return { stream: "output", line: `${clock} ${pick(["heartbeat ok", "tick", "nothing to do"])}` };
  }
}

export function startLines(kind: Seeding["kind"]): Omit<Line, "at">[] {
  switch (kind) {
    case "web":
      return [
        { stream: "errors", line: "/docker-entrypoint.sh: Configuration complete; ready for start up" },
        { stream: "errors", line: "nginx: [notice] using the \"epoll\" event method" },
        { stream: "errors", line: "nginx: [notice] nginx/1.27.3" },
        { stream: "errors", line: "nginx: [notice] start worker processes" },
      ];
    case "api":
      return [
        { stream: "output", line: '{"level":"info","msg":"starting acme-api","version":"2.14.0"}' },
        { stream: "output", line: '{"level":"info","msg":"connected to database","pool":20}' },
        { stream: "output", line: '{"level":"info","msg":"migrations up to date","applied":4}' },
        { stream: "output", line: '{"level":"info","msg":"listening","addr":"0.0.0.0:8080"}' },
      ];
    case "postgres":
      return [
        { stream: "errors", line: "LOG:  starting PostgreSQL 17.2 on x86_64-pc-linux-gnu, compiled by gcc (Debian 12.2.0-14) 12.2.0, 64-bit" },
        { stream: "errors", line: 'LOG:  listening on IPv4 address "0.0.0.0", port 5432' },
        { stream: "errors", line: "LOG:  database system was shut down at 2026-11-30 22:01:13 UTC" },
        { stream: "errors", line: "LOG:  database system is ready to accept connections" },
      ];
    case "redis":
      return [
        { stream: "output", line: "1:C * oO0OoO0OoO0Oo Redis is starting oO0OoO0OoO0Oo" },
        { stream: "output", line: "1:M * Server initialized" },
        { stream: "output", line: "1:M * Ready to accept connections tcp" },
      ];
    case "build":
      return [
        { stream: "output", line: "[runner] acme build runner 4.2.1" },
        { stream: "output", line: "[runner] registered as build-runner, labels: linux, x64, docker" },
        { stream: "output", line: "[runner] waiting for jobs on queue acme/default" },
      ];
    case "python":
      return [
        { stream: "output", line: "INFO worker: connecting to redis://redis-cache.virtax.internal:6379" },
        { stream: "output", line: "INFO worker: listening on queues emails, webhooks" },
      ];
    default:
      return [{ stream: "output", line: "started" }];
  }
}

export function seedLogs(world: World, machine: Placed, count: number): void {
  const kind = flavour(world, machine);
  const lines: Line[] = [];
  const begin = Date.now() - count * 20_000;
  startLines(kind).forEach((line, index) => lines.push({ ...line, at: new Date(begin - 5000 + index * 150).toISOString() }));
  for (let index = 0; index < count; index++) {
    const at = new Date(begin + index * 20_000 + between(0, 15_000));
    lines.push({ ...lineFor(kind, at), at: at.toISOString() });
  }
  world.logs.set(machine.id, lines);
}

export function log(world: World, machine: MachineId, line: Omit<Line, "at">): void {
  const entry: Line = { ...line, at: new Date().toISOString() };
  const lines = world.logs.get(machine) ?? [];
  lines.push(entry);
  if (lines.length > 5000) lines.splice(0, lines.length - 5000);
  world.logs.set(machine, lines);
  for (const hear of world.logged) hear(machine, entry);
}

export function bootLog(machine: Placed, efi: boolean): string[] {
  const name = machine.name ?? machine.id;
  const memory = Math.floor(machine.shape.memory / 1024);
  const stamp = (seconds: number): string => `[${seconds.toFixed(6).padStart(12, " ")}]`;
  if (efi) {
    return [
      "BdsDxe: loading Boot0001 \"UEFI Misc Device\" from PciRoot(0x0)/Pci(0x4,0x0)",
      "BdsDxe: starting Boot0001 \"UEFI Misc Device\" from PciRoot(0x0)/Pci(0x4,0x0)",
      "Welcome to GRUB!",
      "",
      `${stamp(0)} Linux version 6.1.0-28-amd64 (debian-kernel@lists.debian.org) (gcc-12) #1 SMP PREEMPT_DYNAMIC Debian 6.1.119-1`,
      `${stamp(0)} Command line: BOOT_IMAGE=/boot/vmlinuz-6.1.0-28-amd64 root=/dev/vda1 ro console=ttyS0`,
      `${stamp(0.000001)} Memory: ${memory}K available`,
      `${stamp(0.212044)} ACPI: Core revision 20220331`,
      `${stamp(1.004311)} virtio_blk virtio1: [vda] ${machine.shape.memory > 0 ? 41943040 : 0} 512-byte logical blocks`,
      `${stamp(1.388210)} EXT4-fs (vda1): mounted filesystem with ordered data mode`,
      `${stamp(2.110934)} systemd[1]: systemd 252.33-1~deb12u1 running in system mode`,
      `${stamp(2.401778)} systemd[1]: Hostname set to <${name}>.`,
      "[  OK  ] Started systemd-journald.service - Journal Service.",
      "[  OK  ] Reached target network-online.target - Network is Online.",
      "[  OK  ] Started ssh.service - OpenBSD Secure Shell server.",
      "",
      `Debian GNU/Linux 12 ${name} ttyS0`,
      "",
    ];
  }
  return [
    `${stamp(0)} Linux version 6.18.0-virtax (build@virtax) #1 SMP PREEMPT_DYNAMIC`,
    `${stamp(0)} Command line: console=ttyS0 quiet virtax.init=/virtax/init/root`,
    `${stamp(0.000001)} BIOS-provided physical RAM map: ${memory}K`,
    `${stamp(0.000412)} Hypervisor detected: KVM`,
    `${stamp(0.031220)} smpboot: Allowing ${machine.shape.cpus} CPUs, 0 hotplug CPUs`,
    `${stamp(0.081127)} virtio_blk virtio0: [vda] 41943040 512-byte logical blocks (21.5 GB/20.0 GiB)`,
    `${stamp(0.083005)} virtio_net virtio1 eth0: renamed from eth0`,
    `${stamp(0.092631)} EXT4-fs (vda): mounted filesystem with ordered data mode. Quota mode: none.`,
    `${stamp(0.093118)} virtax: assets mounted at /virtax`,
    `${stamp(0.101402)} virtax-init: root started, library lib-7f3c91e2`,
    `${stamp(0.114778)} virtax-init: eth0 10.20.0.${Math.floor(Math.random() * 200) + 10}/16 via 10.20.0.1, mtu 1450`,
    `${stamp(0.118009)} virtax-init: mounted boot at /`,
    `${stamp(0.120551)} virtax-init: starting ${machine.inside?.command?.join(" ") ?? "/bin/sh"}`,
    "",
  ];
}
