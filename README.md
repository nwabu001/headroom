# Headroom

**Live vertical autoscaling for [virtax](https://github.com/boxd-sh/virtax).** A running machine gets memory and
processors when its programs need them and gives them back when they don't. Nothing restarts.

A machine with 512 MiB suddenly writes 1.5 GiB. virtax could let it grow to 3 GiB, but nobody asks in time, so the
kernel kills the program after about two seconds. With Headroom the program finishes, even when the worker is full and the
memory first has to come back from an idle neighbour.

**[Watch it run](https://youtu.be/X0Jbzbg-usY)** (2 minutes, drawn from recorded runs).

| 1,500 MiB written in a 512 MiB machine, 10 tries each | Survived |
|---|---|
| virtax alone, allowed to grow to 3 GiB | 0 of 10 |
| Headroom, memory free on the worker | 10 of 10 |
| Headroom, all memory held by an idle neighbour, resizes only (`brake = false`) | 1 of 10 |
| **Headroom, all memory held by an idle neighbour** | **10 of 10** |

Three full runs gave the same counts, with fixes to Headroom between them, on virtax 0.1.21 on GitHub's runners (nested
KVM). With memory free on the worker the brake makes no difference: resizes land in time. On a full worker it is what keeps the program alive.

The wait costs time. On the same host, a burst on a full worker took 7.7 and 8.1 s (medians of 5, two hosts), against 6.4
and 6.8 s in a machine that had 3 GiB from the start: about 20% longer.

The one survivor without the brake was the first burst each time. Until the controller has measured a resize it assumes
2 s and asks early; after that it asks as late as resizes allow, so that neighbours are not disturbed for nothing.

## What it does

- **Grows early.** An agent in the machine looks at the kernel 40 times a second. The controller sizes the machine for
  what it needs now, plus what it will need by the time a resize lands. It measures how long resizes take as it goes.
- **Holds instead of killing.** If a program outruns the resize, the *brake* (`memory.high` on the workload's cgroup)
  makes its allocations wait. The brake is set from the memory the guest sees, so it lifts by itself when more arrives.
- **Takes back only what is proven spare.** Before a machine shrinks, its workload has to live within the smaller size
  for a few seconds: a *trial*. If it pushes against that size or reads evicted pages back, the machine keeps its
  memory and the next trial waits longer.
- **Shares one budget.** When a worker is full, machines that hold more than their weighted share are asked for a trial
  at once. The budget is never exceeded, and memory a neighbour is using is never taken.
- **Lets go when it should.** A brake nobody releases is worse than none. It goes when the machine cannot grow, when
  nobody has given memory for 15 s, and when the controller has been silent for 5 s.
- **Moves with the machine.** Each worker has its own controller and budget. When virtax moves a machine to another
  worker, the controller there takes over within about a second, and the brake's lease covers the time between.
- **Knows a fork from its original.** A machine made from a point, or one that wakes, starts a new life: nothing decided
  for the original is applied to it.

## How it is built

```
 worker                                              machine
┌──────────────────────────────────┐      ┌──────────────────────────────┐
│ controller  (virtax host service)│      │ agent  (virtax guest service)│
│  policy: size, trial, budget     │◄────►│  reads meminfo, schedstat    │
│            │                     │ gRPC │  sets memory.high ──► your   │
└────────────┼─────────────────────┘ over │                     programs │
             ▼                      socket└──────────────────────────────┘
     virtax control API: resize
```

| Crate | What is in it |
|---|---|
| [`policy`](crates/policy) | Every decision, with no I/O: brake, sizing, sharing, fleet. Tested with a randomised simulation. |
| [`agent`](crates/agent) | The guest service. Reads the kernel, moves the brake, judges trials. |
| [`controller`](crates/controller) | The host service, one on each worker. Asks virtax for resizes. |
| [`top`](crates/top) | `headroom top`: all machines, live. |
| [`proto`](crates/proto) | The agent's protocol, and the virtax protocols it uses. |

It uses only what virtax offers: guest and host services, the worker's hosted socket, hooks and the public API. virtax is
not patched, images need no change, and the agent opens no network port.

## Run it

You need a disposable x86-64 Linux server with KVM, kernel 6.17 or later, Docker, `jq`, passwordless sudo and about
35 GB of free disk. virtax has no uninstall.

```sh
rustup target add x86_64-unknown-linux-musl && sudo apt-get install -y musl-tools
cargo build --locked --release --target x86_64-unknown-linux-musl
scripts/virtax-up.sh                                   # a single-node virtax 0.1.21; skip it if you have one
scripts/headroom-up.sh target/x86_64-unknown-linux-musl/release 'budget = "3G"'
source .virtax/env
```

`headroom-up.sh` works on the cluster that `virtax-up.sh` made. For a cluster of your own, take the two services from the
end of that script into your `cluster.toml`.

Then name the service when you make a machine, and say how far it may grow:

```sh
vx machine create DISK --name web --cpus 1 --memory 512M --most-cpus 2 --most-memory 3G \
  --service headroom --config 'headroom={"max":"3G"}' -- your-program
target/x86_64-unknown-linux-musl/release/headroom top
```

```
web              [####|==..................................]   ...
                  # needed   = free or cache   | the brake   . not given
```

**Per machine**, all optional: `min`, `max`, `min_cpus`, `max_cpus`, and `weight` for its part when memory is short.
**Per cluster**, in the host service's `config`:

| Setting | Default | Meaning |
|---|---|---|
| `budget` | ¾ of the worker's memory | What all machines of a worker may have together |
| `shrink_after` | `30` | Seconds a machine must need less before a trial |
| `brake` | `true` | `false` leaves only resizes, to measure what the brake does |

Each decision is a line of JSON in `/var/lib/virtax/services/host/headroom/log` on the worker.

## Check it yourself

```sh
cargo test --locked --workspace        # no virtax needed
bash e2e/burst.sh contended            # on a cluster with Headroom; see also alone, large, roomy; BRAKE=false says it is off
bash e2e/life.sh shrink                # and cpus, fork, silent
```

The [e2e workflow](.github/workflows/e2e.yml) runs each scenario on a fresh single-node virtax.

### Two workers

[`scripts/workers-up.sh`](scripts/workers-up.sh) makes a virtax with two workers on one host: each worker is a virtual
machine with its own kernel, and both keep their disks on one NVMe/TCP target. The
[workers workflow](.github/workflows/workers.yml) runs [`e2e/workers.sh`](e2e/workers.sh) on it:

| Scenario | Result |
|---|---|
| `mid`: a machine moves to the other worker while a program in it writes 1,000 MiB | 10 of 10 survived, nothing killed |
| `moves`: there and back, growing on the way with up to 1,100 MiB in use, then shrinking | passed |
| `full`: a move to a worker whose budget an idle neighbour holds, then a burst | passed |
| `apart`: a burst on each worker at once, each sized by its own controller only | passed |
| `lost`: a controller is killed as a burst begins, and finds its machines again | passed |

These machines run three levels deep, where memory is written at 10 to 40 MiB/s, so resizes land before the brake is
needed. They show that placement, moves and handovers work; the fast bursts above are from single-node clusters.

## Limits

- virtax resizes memory in steps of 128 MiB and never below what the machine started with, so start machines small.
- The brake is in the guest's cgroups. Root inside the machine can move it: this protects a workload from running out,
  it does not contain a hostile one. The budget is enforced outside, by the controller.
- The brake slows programs down. One with tight deadlines may prefer `brake = false` and a larger `min`.
- Tested with virtax 0.1.21 on clusters of one and of two workers, the latter on one physical host. A fast burst at the
  very moment of a move has not been measured.

## What is new

All of the code in this repository was written during the hackathon, with the help of Claude, an AI assistant. The
files in [`proto/virtax`](proto/virtax) are copied from virtax under its licence.

[Apache-2.0](LICENSE).
