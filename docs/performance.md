# Performance

A suite of tests, in [`worker/try/nightly`](../worker/try/nightly), runs against a cluster of our own and times what a person or a program waits for: a machine made, started, stopped, hibernated, woken, forked and moved, a disk made and copied, a write made durable. The figures here were measured by that suite on build `e446862e` in December 2026, on the hardware below. A single slow run can move a median taken from three, so what follows says how many runs each figure stands on.

## What it ran on

Two workers, each with one AMD EPYC 9354 (32 cores, 64 threads), 755 GiB of memory, two 100 GbE ports and Linux 6.17. A third host held the cluster's one control node and its ingress node: one AMD EPYC 4245P (6 cores, 12 threads), 46 GiB of memory, two 10 GbE ports and Linux 6.8. Disks and memory are kept in a shared pool over NVMe/TCP.

## One machine at a time

On a quiet cluster, one action after another, each a few times. A figure is the median of its runs, with the slowest beside it. Each is timed on the control host, as a caller there sees it, from the call until the thing is true: for anything that starts a machine, until its guest answers an `exec`, asked every 20 ms. So each figure includes starting `vx`, the call to the API and the cluster's agreement, and up to 20 ms of asking.

| Action | Median | Slowest | Runs | What is timed |
|---|---|---|---|---|
| Cold boot, OCI | 0.685 s | 0.731 s | 5 | A machine (1 processor, 2 GiB) made from a ready disk of Alpine, until its guest answers |
| Cold boot, firmware | 11.6 s | 11.7 s | 3 | Debian 12 booted through UEFI, until its serial console offers a login |
| Start | 0.709 s | 0.711 s | 3 | A stopped machine started, until its guest answers |
| Stop | 10.1 s | 10.1 s | 3 | A stop with the default grace of 10 s; the machine's command does not end on the signal, so the stop waits the whole grace |
| Stop, forced | 0.104 s | 0.162 s | 5 | `vx machine stop --force` |
| Exec | 6.4 ms | 7.0 ms | 15 | `vx machine exec … true` on a running machine; the first one on a machine takes 8.9 ms |
| Pause, resume | 5.35 ms, 5.37 ms | 6.07 ms, 5.81 ms | 10 | `--wait`: until the machine is paused, or runs again |
| Hibernate, wake | 0.155 s, 0.093 s | 0.181 s, 0.118 s | 5 | A 2 GiB machine; its memory is checked after each wake |
| Hibernate, wake, 8 GiB | 0.741 s, 0.637 s | 0.741 s, 0.667 s | 2, 3 | An 8 GiB machine with 6 GiB of its memory written, checked after each wake |
| Capture | 0.118 s | 0.119 s | 3 | A point of a running machine, until the point is ready |
| Start from a point | 0.087 s | 0.089 s | 3 | A machine from the point, until its guest answers with the point's memory |
| Move | 0.124 s | 0.286 s | 5 | A live move of an idle 2 GiB machine, from the call until it runs on the other worker; it was held still for 18.0 ms (slowest 23.2 ms) |
| Resize | 1.89 s | 1.91 s | 3 | One more processor and 1 GiB more memory, until the guest sees them |
| Plug, unplug a disk | 44 ms, 21 ms | 44 ms, 28 ms | 3 | Until the guest sees the device come, or go |
| Disk, empty | 1.08 s | 1.08 s | 3 | A 10 GiB disk, until it is ready |
| Disk from an image | 1.24 s | | 4 | An image the cluster has made a disk of before, until the disk is ready |
| Image, first time | 3.0 s | 3.1 s | 3 | A disk of an image the cluster has never seen (Alpine and one more layer of 128 MiB), from a registry in the same datacentre |
| Disk copy | 0.052 s | 0.066 s | 2 | A copy of a 10 GiB disk with 2 GiB written, until it is ready |

For someone running machines this means: a machine from an image is up and running a command in under a second, and one from a point in under a tenth of one. Hibernating frees a machine's processors and memory in less than a fifth of a second, and waking it takes a tenth, so a machine nobody uses can be put away and brought back on demand. A copy of a disk costs the same whatever the disk holds. What a stop waits for is the machine's own command: give `--grace` or `--force` when it does not end on the signal.

## An hour of load

For an hour, machines are made, started, stopped, hibernated, woken, forked from points and removed, up to six calls at once, in five parts: machines made and removed four at a time, twenty small machines at once on each worker, forks from points, hibernations and wakes, and all of these at random. It made 29,965 timed calls; none failed. Every call is timed from outside the cluster: from the host that runs the tests, through one kept SSH connection to the control host, where `vx` is called, until its answer is back. That path is in every figure, and it costs about 0.15 s, so a call that the cluster answers at once shows as 0.15 s: the figure says only that it took no longer.

| Action | Calls | p50 | p90 | p99 |
|---|---|---|---|---|
| Create, with `--wait` | 1,460 | 0.84 s | 0.92 s | 1.06 s |
| Start, with `--wait` | 1,211 | 0.84 s | 0.88 s | 0.97 s |
| Stop, `--grace 5s --wait` | 1,820 | 1.00 s | 1.05 s | 1.30 s |
| Hibernate, with `--wait` | 1,471 | 0.48 s | 0.65 s | 0.82 s |
| Wake, with `--wait` | 1,471 | 0.45 s | 0.64 s | 0.75 s |
| Create from a point, with `--wait` | 1,487 | 0.32 s | 0.38 s | 0.41 s |
| Capture | 767 | 0.15 s | 0.15 s | 0.15 s |
| Wait for a point to be ready | 767 | 0.15 s | 0.15 s | 0.23 s |
| Disk copy | 2,947 | 0.15 s | 0.15 s | 0.15 s |
| Remove a machine | 2,947 | 0.15 s | 0.15 s | 0.15 s |

The machines keep a marker and a counter in their memory, and after each create, start, wake and fork the test reads them back with `vx machine exec`: a new machine says a marker, a woken or forked one says the marker it had, and its counter has gone on. Those reads are timed too, as `check-new`, `check-start`, `check-wake` and `check-fork`, and they are checks, not actions: each is one or two `exec` calls by the same path, and `check-wake` waits two seconds on purpose to see the counter move. Under this load the slowest call in a hundred took less than twice its median, for every action.

## Live moves

A move holds the machine still for a moment while its last pages and its devices go to the other worker. The figure is the worker's own: the worker the machine moves from logs how long it held the machine still, from the instant it stopped the machine's processors to the instant the worker it moved to said the machine runs there. The test reads it from that log, so no path from outside is in it.

- **For an hour**, three machines were moved back and forth between the two workers, one after another: one only writing its memory, one also reading and writing its disk, one also taking a stream of packets from the other worker. 390 moves, every one by a switch, none through a point and none called off: held still for 31.3 ms at p50, 38.6 ms at p90 and 55.0 ms at p99, at most 65.7 ms. By machine: 31.4, 37.7 and 58.3 ms with memory alone; 32.1, 39.8 and 56.1 ms with the disk; 30.0, 36.7 and 49.2 ms with the packets.
- **The move tests** move five kinds of machine a few times each, 26 moves in all: held still for 28.2 ms at the median and 84.2 ms at most. The slowest are the largest: a machine of 8 GiB with four writers (median 49.5 ms) and one with a 20 GiB disk 8 GiB full (median 44.7 ms).
- **A Postgres database** under a load of about 5,000 transactions a second was moved six times while every acknowledged transaction was checked after each move: held still for 25 to 57 ms, and no row lost.

Every moved machine's memory, disk and packets were checked after each move against what was written before it, and none differed. For someone running machines this means a machine can be moved off a worker while it serves, for an upgrade or to spread the load, and what it serves sees a pause of a few tens of milliseconds.

## Disks and the database

From inside a machine (2 processors, 2 GiB) on an 8 GiB data disk, with fio on a 2 GiB file, bypassing the guest's page cache: 2,902 MB/s written and 14,317 MB/s read in 1 MiB blocks, 55,190 random 4 KiB writes and 125,817 random 4 KiB reads a second, 32 at a time. A 4 KiB write followed by an fsync, one at a time, waits 0.083 ms for the fsync at the median and 1.12 ms at p99. A flush is answered once the storage server on the machine's worker holds the write, so these figures measure that server, not the pool behind it: [What a flush keeps](disks.md#what-a-flush-keeps) says what that means for what survives.

Postgres 16 in a machine, its data on a disk of its own, with pgbench from a machine on the other worker: 787, 2,758 and 3,763 TPC-B-like transactions a second at 1, 4 and 16 clients, and a one-row commit in 0.30 ms.

## The network

Between two machines on the two workers, 26.8 Gbit/s, and between two on one worker 27.6 Gbit/s: the lesser of the two directions, the best of 1, 8 and 64 connections. A machine sends 9.4 Gbit/s out to a host on a 10 GbE port, and a machine that comes back in through the ingress node fills that node's 10 GbE ports: 9.0 Gbit/s through a public port and 9.1 Gbit/s through a host over HTTPS. So the network a machine sees is limited by the cards, not by virtax.

## The control node

A change the cluster agrees and applies, timed as `vx` on the control host, takes 1.4 ms, and a read 1.0 ms (the median of 20 each, before the tests began; 1.43 ms after they ended).

## How the figures are taken

Percentiles are by linear interpolation between the two nearest calls. An action with a hundred samples or more is shown by its p50, p90 and p99; one with a handful by its median and its slowest, and the number of runs is beside it. A run more than three times its action's median is left out as an outlier, and two were: one of three 8 GiB hibernations (5.57 s) and one of five disks from an image (4.49 s). The single actions keep only their median and slowest run, so for these two the median shown is that of all their runs, and the slowest of the image's other four runs is not known.

## Measuring it yourself

The suite's stages are in [`worker/try/nightly`](../worker/try/nightly), each run from a checkout as `worker/try/nightly/STAGE --out DIR --budget SECONDS --run RUN`: `operations` for one machine at a time, `stress` for the hour of load, `soak` and `moves` for live moves, `postgres`, `disk` and `network`. A stage reaches the cluster the way the scripts beside it do: the `vx` of the control node's build on the control host named by `NIGHTLY_CONTROL`, and the workers named by `NIGHTLY_WORKERS`, by SSH. Everything it makes carries the label `virtax.test=nightly-RUN` and is removed at the end, and `STAGE --cleanup --run RUN` removes what a stopped run left. `worker/try/nightly/figures DIR` prints the tables of this page from the stages' results.
