//! What the agent does at each look: read the kernel, place the brake, judge a trial. No I/O here but through
//! [`Machine`], so that a machine can be made up in a test.

use std::io;

use headroom_policy::brake;
use headroom_proto::headroom::{Orders, Seen, Trial};

use crate::kernel::{Memory, Processors};

/// How long the workload has to live within a smaller size before the rest is taken.
pub const TRIAL_US: u64 = 5_000_000;
/// Pages read back during a trial that make it a failure: 16 MiB of 4 KiB pages.
const MISSED_PAGES: u64 = 4_096;

pub trait Machine {
    /// What it started with, in MiB.
    fn base_mib(&self) -> u64;
    fn memory(&self) -> io::Result<Memory>;
    fn processors(&self) -> io::Result<Processors>;
    /// What the workload holds that cannot be reclaimed, in MiB, and the pages it read back.
    fn held(&self) -> io::Result<(u64, u64)>;
    /// How often the brake was met, and how many processes were killed for want of memory.
    fn events(&self) -> io::Result<(u64, u64)>;
    fn brake(&self, at_mib: Option<u64>) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug)]
struct Trying {
    mib: u64,
    since_us: u64,
    refaults: u64,
    state: Trial,
}

#[derive(Debug, Default)]
pub struct Watch {
    pub seen: Seen,
    orders: Orders,
    answered_us: Option<u64>,
    trying: Option<Trying>,
    met: u64,
    /// The brake as it was last written; the outer none before the first time.
    written: Option<Option<u64>>,
}

impl Watch {
    /// What the controller says. It renews the brake's lease.
    pub fn told(&mut self, now_us: u64, orders: Orders) {
        if orders.only_looks {
            return;
        }
        self.answered_us = Some(now_us);
        if self.trying.is_some_and(|trying| trying.mib != orders.try_mib) {
            self.trying = None;
        }
        self.orders = orders;
    }

    /// The machine started from a point or woke. Its controller may be another, its clock has jumped, and what was
    /// decided was for another life: nothing of it is kept, the brake included.
    pub fn lives_again(&mut self) {
        self.seen.life += 1;
        self.orders = Orders::default();
        self.answered_us = None;
        self.trying = None;
        self.written = None;
    }

    /// One look. Answers whether the controller should hear of it at once.
    pub fn look(&mut self, now_us: u64, machine: &impl Machine) -> io::Result<bool> {
        let memory = machine.memory()?;
        let processors = machine.processors()?;
        let (held, refaults) = machine.held()?;
        let (met, killed) = machine.events()?;

        // What is written is what was met since the last look: judge that brake before placing the next.
        let braked = met > self.met && brake::bites(self.written.flatten(), held);
        self.met = met;
        let trial_before = self.seen.trial;
        self.judge(now_us, braked, refaults);

        let whole = brake::Seen {
            total_mib: memory.total_mib,
            outside_mib: memory.needs_mib.saturating_sub(held),
            can_grow: self.orders.can_grow,
            answered_ms_ago: self.answered_us.map(|at| now_us.saturating_sub(at) / 1000),
        };
        let within = self.trying.filter(|trying| trying.state != Trial::Failed && trying.mib < memory.total_mib);
        // A trial needs the brake even on a machine at its most.
        let at = within.map_or_else(
            || brake::place(whole),
            |trying| brake::place(brake::Seen { total_mib: trying.mib, can_grow: true, ..whole }),
        );
        if self.written != Some(at) {
            machine.brake(at)?;
            self.written = Some(at);
        }

        // Pushing against a trial is the trial's answer, not a need for more than the machine has.
        let counts = braked && within.is_none() && trial_before != Trial::Running as i32;
        self.seen = Seen {
            total_mib: memory.total_mib,
            needs_mib: memory.needs_mib,
            brake_mib: at,
            braked: self.seen.braked + u64::from(counts),
            killed,
            cpus: processors.online,
            busy_us: processors.busy_us,
            waiting_us: processors.waiting_us,
            at_us: now_us,
            trial: self.trying.map_or(Trial::None, |trying| trying.state) as i32,
            trial_mib: self.trying.map_or(0, |trying| trying.mib),
            life: self.seen.life,
            base_mib: machine.base_mib(),
        };
        Ok(counts || (self.seen.trial != trial_before && self.seen.trial != Trial::Running as i32))
    }

    fn trial_us(&self) -> u64 {
        match self.orders.try_ms {
            0 => TRIAL_US,
            ms => u64::from(ms) * 1000,
        }
    }

    fn judge(&mut self, now_us: u64, braked: bool, refaults: u64) {
        let lasts_us = self.trial_us();
        match &mut self.trying {
            None if self.orders.try_mib > 0 => {
                self.trying = Some(Trying {
                    mib: self.orders.try_mib,
                    since_us: now_us,
                    refaults,
                    state: Trial::Running,
                });
            }
            Some(trying) if trying.state == Trial::Running => {
                if braked || refaults.saturating_sub(trying.refaults) > MISSED_PAGES {
                    trying.state = Trial::Failed;
                } else if now_us.saturating_sub(trying.since_us) >= lasts_us {
                    trying.state = Trial::Held;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// A machine with `total` MiB whose workload holds `held`, and a kernel that counts each look past the brake.
    #[derive(Default)]
    struct MadeUp {
        total: Cell<u64>,
        held: Cell<u64>,
        refaults: Cell<u64>,
        met: Cell<u64>,
        brakes: RefCell<Vec<Option<u64>>>,
    }

    impl MadeUp {
        fn new(total: u64, held: u64) -> Self {
            Self { total: Cell::new(total), held: Cell::new(held), ..Self::default() }
        }
    }

    impl Machine for MadeUp {
        fn base_mib(&self) -> u64 {
            512
        }
        fn memory(&self) -> io::Result<Memory> {
            Ok(Memory { total_mib: self.total.get(), needs_mib: self.held.get() + 40 })
        }
        fn processors(&self) -> io::Result<Processors> {
            Ok(Processors { online: 1, ..Processors::default() })
        }
        fn held(&self) -> io::Result<(u64, u64)> {
            Ok((self.held.get(), self.refaults.get()))
        }
        fn events(&self) -> io::Result<(u64, u64)> {
            if self.brakes.borrow().last().copied().flatten().is_some_and(|brake| self.held.get() >= brake) {
                self.met.set(self.met.get() + 1);
            }
            Ok((self.met.get(), 0))
        }
        fn brake(&self, at_mib: Option<u64>) -> io::Result<()> {
            self.brakes.borrow_mut().push(at_mib);
            Ok(())
        }
    }

    fn grows() -> Orders {
        Orders { can_grow: true, ..Orders::default() }
    }

    #[test]
    fn with_no_controller_there_is_no_brake() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(512, 100));
        assert!(!watch.look(0, &machine).unwrap());
        assert_eq!(watch.seen.brake_mib, None);
    }

    #[test]
    fn it_brakes_says_so_at_once_and_lifts_when_the_memory_comes() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(512, 100));
        watch.told(0, grows());
        assert!(!watch.look(0, &machine).unwrap());
        let first = watch.seen.brake_mib.unwrap();
        machine.held.set(first);
        assert!(watch.look(50_000, &machine).unwrap(), "the controller hears of it at once");
        assert_eq!(watch.seen.braked, 1);
        machine.total.set(1024);
        watch.look(100_000, &machine).unwrap();
        assert!(watch.seen.brake_mib.unwrap() > first + 400);
    }

    #[test]
    fn a_silent_controller_loses_the_brake() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(512, 100));
        watch.told(0, grows());
        watch.look(0, &machine).unwrap();
        watch.look((brake::LEASE_MS + 1) * 1000, &machine).unwrap();
        assert_eq!(machine.brakes.borrow().last(), Some(&None));
    }

    #[test]
    fn one_who_only_looks_does_not_renew_the_lease() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(512, 100));
        watch.told(0, Orders { only_looks: true, ..grows() });
        watch.look(0, &machine).unwrap();
        assert_eq!(watch.seen.brake_mib, None);
    }

    #[test]
    fn a_trial_that_holds_says_so_and_keeps_the_brake_low() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(2048, 100));
        watch.told(0, Orders { try_mib: 512, ..grows() });
        assert!(!watch.look(0, &machine).unwrap());
        assert!(watch.seen.brake_mib.unwrap() < 512);
        assert!(watch.look(TRIAL_US, &machine).unwrap());
        assert_eq!((watch.seen.trial(), watch.seen.trial_mib), (Trial::Held, 512));
        assert!(watch.seen.brake_mib.unwrap() < 512, "until the memory is taken");
    }

    #[test]
    fn a_trial_fails_when_the_workload_pushes_and_the_brake_goes_back_up() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(2048, 100));
        watch.told(0, Orders { try_mib: 512, ..grows() });
        watch.look(0, &machine).unwrap();
        machine.held.set(500);
        assert!(watch.look(50_000, &machine).unwrap());
        assert_eq!(watch.seen.trial(), Trial::Failed);
        assert!(watch.seen.brake_mib.unwrap() > 1500);
        assert_eq!(watch.seen.braked, 0, "it needs no more than it has");
    }

    #[test]
    fn a_trial_fails_when_what_was_reclaimed_is_read_back() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(2048, 100));
        watch.told(0, Orders { try_mib: 512, ..grows() });
        watch.look(0, &machine).unwrap();
        machine.refaults.set(MISSED_PAGES + 1);
        watch.look(50_000, &machine).unwrap();
        assert_eq!(watch.seen.trial(), Trial::Failed);
    }

    #[test]
    fn a_fork_begins_with_no_brake_and_a_life_of_its_own() {
        let (mut watch, machine) = (Watch::default(), MadeUp::new(512, 100));
        watch.told(0, grows());
        watch.look(0, &machine).unwrap();
        watch.lives_again();
        watch.look(50_000, &machine).unwrap();
        assert_eq!((watch.seen.brake_mib, watch.seen.life), (None, 1));
    }
}
