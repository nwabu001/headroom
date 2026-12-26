//! The controller: a host service of virtax, one on each worker.
//!
//! It finds the machines that use the `headroom` guest service, keeps one exchange open with the agent of each, and
//! resizes them through the control API. It listens to nobody: the address virtax gives it stays unused.

mod agent;
mod config;

use std::collections::HashSet;
use std::error::Error;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use headroom_policy::fleet::{Fleet, Size};
use headroom_policy::sizing::Tuning;
use headroom_proto::headroom::{Orders, Seen};
use headroom_proto::virtax::cluster::hosted_client::HostedClient;
use serde_json::json;
use tonic::transport::Channel;
use virtax::{Bytes, Client, Machine, Member, Phase};

use crate::config::{Operator, Owner, SERVICE};

const FIND_EVERY: Duration = Duration::from_secs(1);
/// The agent answers at the latest after this long, and at once when its brake holds the workload.
const EXCHANGE_MS: u32 = 100;
const EXCHANGE_MOST: Duration = Duration::from_secs(4);
const RESIZE_MOST: Duration = Duration::from_secs(5);
/// A trial while others wait for the memory.
const HURRIED_TRIAL_MS: u32 = 1_000;
/// Exchanges that may fail one after the other before a machine is let go: it stopped, moved, or lost its agent.
const FAILURES: u32 = 3;

struct Controller {
    client: Client,
    worker: HostedClient<Channel>,
    operator: Operator,
    fleet: Mutex<Fleet>,
    /// The machines that have a task of their own.
    followed: Mutex<HashSet<String>>,
    /// The worker this one runs on, once a machine has shown it.
    here: Mutex<Option<String>>,
    started: Instant,
}

/// Nothing panics while it holds one of these locks, so a poisoned one is still whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One line of JSON for each thing decided. virtax keeps it in the service's log.
fn log(event: &str, machine: &str, more: serde_json::Value) {
    let at_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
    println!("{}", json!({ "at_ms": at_ms, "event": event, "machine": machine, "with": more }));
}

impl Controller {
    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    async fn find(self: &Arc<Self>) -> Result<(), virtax::Error> {
        let machines = self.client.machines().list().await?;
        self.set_budget(&machines).await?;
        let here = lock(&self.here).clone();
        for machine in machines {
            let uses = machine.inside.iter().flat_map(|inside| &inside.services).find(|uses| uses.service == SERVICE);
            let elsewhere = here.is_some() && here != machine.on.as_ref().map(ToString::to_string);
            let Some(uses) = uses.filter(|_| machine.phase == Phase::Running && !elsewhere) else { continue };
            let id = machine.id.to_string();
            let owner = match config::parse::<Owner>(uses.config.as_deref()) {
                Ok(owner) => owner,
                Err(error) => {
                    log("config-refused", &id, json!({ "why": error.to_string() }));
                    continue;
                }
            };
            if lock(&self.followed).insert(id.clone()) {
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    this.follow(&machine, &owner).await;
                    lock(&this.fleet).leave(&id);
                    lock(&this.followed).remove(&id);
                });
            }
        }
        Ok(())
    }

    /// What the machines Headroom does not size leave of the worker's memory.
    async fn set_budget(&self, machines: &[Machine]) -> Result<(), virtax::Error> {
        let Some(here) = lock(&self.here).clone() else { return Ok(()) };
        let whole = match self.operator.budget {
            Some(mib) => mib,
            None => {
                let nodes = self.client.nodes().await?;
                let memory = nodes.members.iter().find_map(|member| match member {
                    Member::Worker(worker) if worker.name.to_string() == here => worker.memory_total,
                    _ => None,
                });
                let Some(memory) = memory else { return Ok(()) };
                (memory.get() >> 20) / 4 * 3
            }
        };
        let followed = lock(&self.followed).clone();
        let others: u64 = machines
            .iter()
            .filter(|machine| machine.on.as_ref().is_some_and(|on| on.to_string() == here))
            .filter(|machine| !followed.contains(machine.id.as_str()))
            .map(|machine| machine.shape.memory.get() >> 20)
            .sum();
        lock(&self.fleet).set_budget(whole.saturating_sub(others));
        Ok(())
    }

    async fn exchange(&self, id: &str, orders: &Orders) -> Result<Seen, String> {
        let mut worker = self.worker.clone();
        match tokio::time::timeout(EXCHANGE_MOST, agent::exchange(&mut worker, id, orders)).await {
            Ok(answer) => answer.map_err(|status| status.message().to_owned()),
            Err(_) => Err("the agent did not answer in time".to_owned()),
        }
    }

    /// Whether a machine that answered here is where the list had it. The first that is shows which worker this is, so
    /// one that moved between the list and its answer must not: the controller would follow another worker's machines.
    async fn is_here(&self, machine: &Machine) -> bool {
        if lock(&self.here).is_none() {
            let Ok(now) = self.client.machine(&machine.id).get().await else { return false };
            if now.on.is_none() || now.on != machine.on || now.moving.is_some() {
                return false;
            }
            *lock(&self.here) = now.on.as_ref().map(ToString::to_string);
        }
        true
    }

    /// One machine, for as long as its agent answers here.
    async fn follow(self: &Arc<Self>, machine: &Machine, owner: &Owner) {
        let id = machine.id.as_str();
        // Only looks at first: a machine on another worker answers with a failure, and nothing is changed by it.
        let Ok(mut before) = self.exchange(id, &Orders { only_looks: true, ..Orders::default() }).await else {
            return;
        };
        if !self.is_here(machine).await {
            return;
        }
        let most = machine.shape.most.unwrap_or_default();
        let most_mib = most.memory.map_or(before.base_mib, |bytes| bytes.get() >> 20);
        let bounds = owner.bounds(before.base_mib, most_mib, most.cpus.unwrap_or(machine.shape.cpus));
        let join = |seen: &Seen| {
            let size = Size { memory_mib: seen.total_mib, cpus: seen.cpus };
            lock(&self.fleet).join(id, bounds, owner.weight.unwrap_or(1), size);
            log(
                "follows",
                id,
                json!({ "name": machine.name, "life": seen.life, "mib": seen.total_mib,
                "min": bounds.min_mib, "max": bounds.max_mib, "max_cpus": bounds.max_cpus }),
            );
        };
        join(&before);

        let mut orders = Orders { wait_ms: EXCHANGE_MS, can_grow: self.operator.brake, ..Orders::default() };
        let mut failed = 0;
        let mut waited_for = 0;
        loop {
            let seen = match self.exchange(id, &orders).await {
                Ok(seen) => seen,
                Err(why) => {
                    failed += 1;
                    if failed == FAILURES {
                        return log("lets-go", id, json!({ "why": why }));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            failed = 0;
            // Another life of it, from a point or a hibernation, or an agent that started again: begin anew.
            if seen.life != before.life || seen.at_us < before.at_us {
                join(&seen);
                before = seen;
                continue;
            }
            let decision = lock(&self.fleet).report(self.now(), id, &agent::report(&before, &seen));
            if seen.killed > before.killed {
                log("killed", id, json!({ "processes": seen.killed - before.killed, "mib": seen.total_mib }));
            }
            if decision.try_mib != orders.try_mib && decision.try_mib > 0 {
                log(
                    "tries",
                    id,
                    json!({ "mib": decision.try_mib, "of": seen.total_mib, "for_others": decision.hurried }),
                );
            }
            if decision.waits_for_mib > 0 && waited_for == 0 {
                log(
                    "waits",
                    id,
                    json!({ "for": decision.waits_for_mib, "has": seen.total_mib, "needs": seen.needs_mib,
                    "needed": before.needs_mib, "braked": seen.braked > before.braked }),
                );
            }
            waited_for = decision.waits_for_mib;
            if let Some(size) = decision.resize {
                self.resize(machine, &seen, size, seen.braked > before.braked);
            }
            orders.can_grow = decision.can_grow && self.operator.brake;
            orders.try_mib = decision.try_mib;
            orders.try_ms = if decision.hurried { HURRIED_TRIAL_MS } else { 0 };
            before = seen;
        }
    }

    /// Asks virtax, beside the exchanges: the agent's brake lives by them, and a slow answer must not end it.
    fn resize(self: &Arc<Self>, machine: &Machine, seen: &Seen, to: Size, braked: bool) {
        let id = machine.id.to_string();
        log(
            "resizes",
            &id,
            json!({ "mib": [seen.total_mib, to.memory_mib], "cpus": [seen.cpus, to.cpus],
            "needs": seen.needs_mib, "braked": braked }),
        );
        let mut resize = self.client.machine(&machine.id).resize().memory(Bytes::mib(to.memory_mib));
        if to.cpus != seen.cpus {
            resize = resize.cpus(to.cpus);
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let why = match tokio::time::timeout(RESIZE_MOST, resize.into_future()).await {
                Ok(Ok(_)) => return,
                Ok(Err(error)) => error.to_string(),
                Err(_) => "the control API did not answer in time".to_owned(),
            };
            let now = this.now();
            lock(&this.fleet).refused(now, &id);
            log("resize-refused", &id, json!({ "why": why }));
        });
    }
}

struct Flags {
    config: String,
    worker: String,
}

/// What the worker adds after the service's own arguments. `--listen=` is there too, and left alone.
fn flags(arguments: impl Iterator<Item = String>) -> Result<Flags, String> {
    let (mut config, mut worker) = (None, None);
    for argument in arguments {
        if let Some(path) = argument.strip_prefix("--config=") {
            config = Some(path.to_owned());
        } else if let Some(path) = argument.strip_prefix("--worker=") {
            worker = Some(path.to_owned());
        }
    }
    Ok(Flags { config: config.ok_or("no --config=")?, worker: worker.ok_or("no --worker=")? })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let flags = flags(std::env::args().skip(1))?;
    let operator: Operator = config::parse(Some(&std::fs::read_to_string(&flags.config)?))?;
    let tuning = Tuning { shrink_after_ms: operator.shrink_after * 1000, ..Tuning::default() };
    let controller = Arc::new(Controller {
        client: Client::from_env().await?,
        worker: agent::worker(flags.worker)?,
        // Until the worker is known, only what the operator gave outright is given out.
        fleet: Mutex::new(Fleet::new(operator.budget.unwrap_or(0), tuning)),
        operator,
        followed: Mutex::default(),
        here: Mutex::default(),
        started: Instant::now(),
    });
    log("starts", "", json!({ "budget": controller.operator.budget, "brake": controller.operator.brake }));
    let mut every = tokio::time::interval(FIND_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if let Err(error) = controller.find().await {
            log("cannot-list", "", json!({ "why": error.to_string() }));
        }
    }
}
