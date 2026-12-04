# How the parts fit together

A virtax cluster is a set of nodes. Control nodes keep the state and serve the API. Workers run machines. Ingress nodes take what arrives from the outside. Every node holds a copy of the same state: the machines, disks, networks and points that exist, and where each machine runs.

## The state and its changes

Everything a caller does through the API is a change to the state. A create, a stop, a resize, a new public port: each is a change. The control nodes elect a leader. The leader puts each change in order, the control nodes agree on it, and only then does any node act on it. So two callers who ask for the same address at the same moment cannot both get it, and every node sees the changes in the same order.

The leader sends each agreed change to every other node. Workers and ingress nodes learn the state this way but never vote. Workers also report what happens to them: a machine that started, a machine whose command ended, a disk that finished being made. Those reports are changes too, and go through the leader like any other.

An answer from the API means the change has been agreed. It does not mean the work is done. When you start a machine, the answer comes once the cluster has agreed that the machine is wanted running and has picked its worker. The machine's phase turns to `running` when the worker says so. Until then `vx machine get` shows `Phase: stopped → running`, and `vx cluster events` shows each change as it happens. `--wait` makes a command wait until the work is done.

## What happens when you make a machine

Say you ask for a machine with two processors, 2 GiB of memory, a boot disk made from an image and one net.

The leader checks the request: the disk exists, is ready and is not used by another machine, the network exists, and the names of the devices are unique. It picks a worker with room for the machine and an address for the net that no other net in the cluster has. The change is agreed, and the answer goes back to you.

The worker sees the new machine in the state. Its storage server opens the boot disk from the pool, so that every read and write of the machine reaches it. Its network makes a tap device for the net. Every other node already knows from the state that the new address lives on this worker, and sends what is meant for it there. A virtual machine monitor, a program of its own for this one machine, takes the machine's processors, memory and devices and boots it.

An `oci` machine boots virtax's own Linux kernel, and its first process is virtax's init. Init finds the disks by their names, mounts them, sets up the nets, and starts the command with its variables and secrets. When init says the command has begun, the worker reports the machine as `running`.

An `efi` machine boots through firmware from whatever system its boot disk holds. Nothing of virtax runs inside it. The worker reports it as `running` once it has started.

## Where the data lives

A machine's disks and the memory of its points are kept in the pool, a set of shared volumes that every worker reaches. A disk is a chain of layers. Reading looks down the chain from the top, and writing goes to the top layer only. Copying a disk or taking a point adds a layer on top and copies nothing.

A worker keeps what its machines write on its own disk first and pushes it to the pool in the background. A machine's flush is answered as soon as the storage server has the write. A worker that is told to stop pushes everything first. Only a worker that loses power without warning loses what it had not pushed yet.

A machine's running memory is on its worker. A worker can be set to put the coldest of it in a file on its own disk, and bring it back when it is touched, so that it can give its machines more memory than it has: see [Putting memory away](cluster.md#putting-memory-away-the-swap-file).

Because everything lives in the pool, a machine is not bound to its worker. A machine started from a point, a machine that wakes, and a machine that moves can each go to any worker.

## How the outside reaches a machine

What a machine sends out leaves through the worker it runs on. What comes in arrives at an ingress node, which holds the cluster's outside addresses and passes each connection to the right machine. You decide what comes in: a public port, an SSH gateway, or a host reached by a name in DNS. [Reaching machines](reaching-machines.md) covers each of them.

## Inside an oci machine

Init stays running for as long as the machine does. Through it the API can reach inside: `vx machine exec` runs a command, `vx machine fs` reads and writes files, `vx machine logs` shows what the command wrote, and `vx machine tunnel` connects to a port inside without using a net. None of this needs an SSH server or a network in the machine.

Whoever runs the cluster can add services of their own, from OCI images, in its configuration. A guest service is a program that init starts inside the machines that are given it, with a config of their own; you call it with `vx machine call`. A host service runs as a process on every worker, and every machine reaches it at its address. `vx guest-service list` and `vx host-service list` show what a cluster has.
