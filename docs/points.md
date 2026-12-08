# Points, hibernation and moving

A point is a machine at one instant: its memory, its processors and its devices, and what each of its disks held, all of the same moment. You make machines from points. Nothing is ever restored to a point, and a point never changes.

What other systems call a fork, a snapshot, a template or a rollback is something you put together from points and disks.

## Taking a point

```text
$ vx machine capture mch_4e2d81f6a09c4b37d512 --name before-upgrade
        ID: pnt_6f2b9c0e4a7d4183b5e9
      Name: before-upgrade
   Machine: mch_4e2d81f6a09c4b37d512
     Ready: no
      Kind: oci
Processors: 2
    Memory: 2 GiB
     Disks: boot  dsk_0c7e4a19b5d24f68a3b2
            data  dsk_93a1f05c6e2b4d78c4f0
```

A running machine is held still for an instant, while its memory and every one of its disks are marked at the same moment. Then it runs on. Nothing is copied: from that instant on, the machine writes to new layers, and the point keeps the old ones. You can capture a running, a paused or a hibernated machine. A hibernated machine is not woken for it.

The point's disks are frozen copies of the machine's disks at that instant. They are listed under `Disks`, by the names the machine has for them.

A capture is refused while a disk of the machine is not yet let go, such as while the machine is on its way between two workers, and for a disk let go by a move that did not finish: [When a copy is refused](disks.md#when-a-copy-is-refused) says what to do. A capture that its machine's worker cannot take at once is tried again, and until it goes through `vx machine get` says so, with why, on the machine's `Waiting for` line.

The point can be used at once on the worker its machine was on. It is ready, and any worker can start a machine from it, once its memory and disks are all in the pool. `vx point wait` waits for that.

## Starting a machine from a point

A machine started from a point carries on where the point's machine was, with the same memory and the same programs running. It is of the point's kind and size, and an oci machine runs what the point's machine ran, with the same variables and secrets.

Its devices line up with the point's by name. Its boot disk is a copy of the point's boot disk, which you make first. The very disk the point was taken of also works, as long as nothing has written to it since. Every other block of the point needs a disk too, and every net of the point needs a net, which can be on another network:

```text
$ vx disk copy dsk_0c7e4a19b5d24f68a3b2 --name api-2-boot
$ vx disk copy dsk_93a1f05c6e2b4d78c4f0 --name api-2-data
$ vx machine create dsk_5a8e2f31c09b4d67e1a4 --point pnt_6f2b9c0e4a7d4183b5e9 --name api-2 \
    --block data=dsk_b1e07c4d29a54f8396d2 \
    --net eth0=net_7c1e5a90b2d44f0e8a31
```

The two disks in `vx machine create` are the copies the first two commands made.

Each net gets a new address unless you give one, since the point's machine may still have the old one. Inside an oci machine init changes each net to its new address and tells the guest services that the machine was carried on from a point. An efi machine sees its old network card go and a new one appear, and asks for its settings again. Anything else that must not be the same in two machines, such as an id a program generated at its first start, is for the programs inside to put right.

On a worker that does not have the point's memory yet, the machine starts once that memory has been brought from the pool.

A point keeps its machine's labels and tags, and so does a machine made from it, unless you give others. A point outlives the machine it was taken of. Removing a point removes its frozen disks too. Machines and disks made from it keep everything they share with it.

```text
$ vx point remove pnt_6f2b9c0e4a7d4183b5e9
```

## Hibernating and waking

```text
$ vx machine hibernate mch_4e2d81f6a09c4b37d512
Hibernating machine mch_4e2d81f6a09c4b37d512
$ vx machine wake mch_4e2d81f6a09c4b37d512
Waking machine mch_4e2d81f6a09c4b37d512
```

A hibernated machine's memory is put in the pool, and the machine stops using a worker: no processors and no memory there. It stays the same machine, with its id, name, devices, disks and addresses. When it wakes, it carries on where it left off on whichever worker has room, which need not be the one it left.

A machine is hibernated only when you ask. It wakes when you ask, or when a connection arrives for one of its [hosts](reaching-machines.md#hosts) made with `--wakes`: the ingress node holds the connection, for ten seconds at most, has the cluster wake the machine, and passes the connection on as soon as it runs. Nothing else wakes it: not a public port, a gateway or a packet from another machine.

With `--wait`, `hibernate` and `wake` answer only once the machine is there. A hibernation the worker cannot finish is called off, and the machine runs on.

## Moving a running machine

```text
$ vx machine move mch_4e2d81f6a09c4b37d512 --to worker-3
The machine mch_4e2d81f6a09c4b37d512 is moving.
```

The machine keeps running while it moves. Its memory is copied to the new worker in rounds while it runs, each round sending what it wrote during the one before. When what is left is small enough, the machine is held still for the switch: the last of its memory goes over, and it runs on the new worker. A switch aims to hold the machine still for 50 ms, unless the cluster is [set otherwise](cluster.md#moving-machines). Its disks stay where they are, in the pool. Its addresses and its connections go with it.

The answer comes at once. While the move is under way, `vx machine get` shows both workers:

```text
    Worker: worker-1
 Moving to: worker-3
```

With `--wait`, the command answers once the move is done:

```text
$ vx machine move mch_4e2d81f6a09c4b37d512 --wait
The machine mch_4e2d81f6a09c4b37d512 is on worker-2.
```

Without `--to`, the cluster picks a worker with room. `--held-still-at-most` is the longest the machine may be held still, such as `--held-still-at-most 100ms`; one second unless the cluster is set otherwise. A machine that writes faster than its memory can be sent is slowed down while the rounds catch up. A switch that would hold it still longer than its most, rounds that do not catch up even so, or a worker that cannot take the machine, call the move off: the machine stays where it was, running, `vx machine get` says why on a `Called off` line, and `vx cluster events` shows it. You can ask again.

After the switch the machine is on the new worker, and the worker it came from still holds it, still and whole, until the new worker says it runs there. If the new worker goes down or is cut off before then, `vx machine back` brings the machine back to the worker it came from, which lets it run on:

```text
$ vx machine back mch_4e2d81f6a09c4b37d512
The machine mch_4e2d81f6a09c4b37d512 is on worker-1 again.
```

The cluster first asks the new worker whether it runs the machine. When it does, `back` is refused with `the worker the machine moved to runs it`. When it answers but cannot say yet, `back` is refused, and works when asked again a little later. A worker that does not answer could still be running the machine, so `back` is refused with `the worker the machine moved to has not said whether it runs the machine`, unless you give `--silent`: with it, you say that you have made sure the worker does not run the machine. A machine that is not between two workers cannot be brought back (`the machine is not between two workers`).

A worker set to move machines through the pool (`move_way = "pool"` in [its settings](cluster.md#a-workers-settings)) sends no rounds: it holds the machine still while its memory is handed over through the pool.
