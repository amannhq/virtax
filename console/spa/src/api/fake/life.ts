import { drainAway } from "./cluster";
import { flavour, lineFor, log } from "./logs";
import { want } from "./phases";
import { between, changed, emit, pick, type World } from "./state";

function machine(world: World, name: string) {
  return world.machines.find((each) => each.name === name);
}

const happenings: ((world: World) => void)[] = [
  (world) => {
    const redis = machine(world, "redis-cache");
    if (!redis || redis.phase !== redis.wanted) return;
    if (redis.phase === "paused") want(world, redis, "running");
    else if (redis.phase === "running") want(world, redis, "paused");
  },
  (world) => {
    const runner = machine(world, "build-runner-2");
    if (!runner || runner.phase !== runner.wanted) return;
    if (runner.phase === "hibernated") want(world, runner, "running");
    else if (runner.phase === "running") want(world, runner, "hibernated");
  },
  (world) => {
    const worker = world.members.find((each) => each.name === "wrk-2");
    if (!worker || worker.health === "dead") return;
    worker.health = "dead";
    emit(world, { what: "node-health", node: worker.name, to: "dead" });
    setTimeout(() => {
      worker.health = "alive";
      emit(world, { what: "node-health", node: worker.name, to: "alive" });
    }, between(12000, 25000));
  },
  (world) => {
    const api = machine(world, "api-1");
    if (!api || api.phase !== "running") return;
    log(world, api.id, { stream: "errors", line: '{"level":"error","msg":"worker panicked: index out of range [3] with length 3","goroutine":4812}' });
    api.ended = { code: 2 };
    changed(world, "machine", api.id);
    for (const line of ['{"level":"info","msg":"restarting after failure","code":2}', '{"level":"info","msg":"listening","addr":"0.0.0.0:8080"}']) log(world, api.id, { stream: "output", line });
  },
  (world) => {
    const running = world.machines.filter((each) => each.phase === "running" && each.shape.kind === "oci");
    if (running.length === 0) return;
    const chosen = pick(running);
    changed(world, "machine", chosen.id);
    log(world, chosen.id, lineFor(flavour(world, chosen), new Date()));
  },
  (world) => {
    const host = world.hosts.find((each) => each.hostname === "shop.acme.dev");
    if (host) changed(world, "host", host.id);
  },
];

export function enliven(world: World): void {
  const tick = (): void => {
    const roll = Math.random();
    if (roll < 0.03 && world.controls.length > 1) {
      const next = pick(world.controls.filter((each) => each.name !== world.leader));
      world.leader = next.name;
      emit(world, { what: "leader-elected", node: next.name });
      for (const hear of world.led) hear(next);
    } else if (roll < 0.75) {
      pick(happenings)(world);
    }
    setTimeout(tick, between(3000, 7000));
  };
  setTimeout(tick, between(3000, 6000));
  setTimeout(() => {
    for (const member of world.members) if (member.kind === "worker" && member.membership === "draining") drainAway(world, member.name);
  }, 120_000);
}
