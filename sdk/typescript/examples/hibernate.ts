import { failed, type Client, type Machine, type Phase } from "@virtax/sdk";

async function until(client: Client, machine: Machine, phase: Phase): Promise<Machine> {
  for (;;) {
    const now = await client.machine.get(machine.id);
    if (now.phase === phase) return now;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

export async function sleepAndWake(client: Client, machine: Machine): Promise<Machine> {
  await client.machine.hibernate(machine);
  await until(client, machine, "hibernated");

  const point = await client.machine.capture(machine, { name: "taken while asleep" });
  void point;

  try {
    await client.machine.wake(machine);
    return await until(client, machine, "running");
  } catch (error) {
    if (failed(error, "exhausted")) {
    }
    throw error;
  }
}
