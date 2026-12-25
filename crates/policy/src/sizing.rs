//! What size one machine should have, from what its agent reports.
//!
//! Growing is urgent and cheap to undo; shrinking is neither. So a machine grows on one report, and shrinks only after
//! it has asked for less for a while *and* its agent has tried the smaller size with the brake: see [`Move::Try`].

use std::collections::VecDeque;

use crate::{round_down, round_up};

/// The sizes a machine may have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// What it started with: virtax takes back only what a resize added.
    pub base_mib: u64,
    pub min_mib: u64,
    pub max_mib: u64,
    pub min_cpus: u32,
    pub max_cpus: u32,
}

/// One report of an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Report {
    pub total_mib: u64,
    /// Memory that cannot be reclaimed: what the machine needs to go on.
    pub needs_mib: u64,
    /// The brake held the workload back since the last report.
    pub braked: bool,
    pub cpus: u32,
    /// Processors busy since the last report.
    pub busy: f64,
    /// Processors' worth of time that runnable threads waited for one, from the scheduler's run delay.
    pub waiting: f64,
    /// How a trial at a smaller size goes, if there is one.
    pub trial: Trial,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trial {
    #[default]
    None,
    Running,
    /// The workload has lived within the smaller size for the whole trial.
    Held(u64),
    /// The workload pushed against the smaller size, or read back what was reclaimed.
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// How long a resize takes until the guest can use it. The controller keeps it from what it measures.
    pub resize_ms: u64,
    pub shrink_after_ms: u64,
    /// The first wait after a trial that failed; it doubles with each one, up to 32 times.
    pub retry_after_ms: u64,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { resize_ms: 2_000, shrink_after_ms: 30_000, retry_after_ms: 60_000 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Stay,
    /// Give it this much memory now.
    Grow(u64),
    /// Have its agent live within this much for a while before anything is taken.
    Try(u64),
    /// Its agent has: take the memory back.
    Shrink(u64),
}

const WINDOW_MS: u64 = 2_000;

/// What is remembered of one machine between reports.
#[derive(Clone, Debug, Default)]
pub struct Sizer {
    needs: VecDeque<(u64, u64)>,
    small_since: Option<u64>,
    not_before: u64,
    failed: u32,
    cpu_short_since: Option<u64>,
    cpu_spare_since: Option<u64>,
}

/// Room above what is needed, for the page cache and small steps.
fn reserve(needs_mib: u64) -> u64 {
    (needs_mib / 4).max(96)
}

impl Sizer {
    /// How fast the need grows, in MiB a second, over the last two seconds.
    fn rate(&self) -> f64 {
        let (Some(&(then, was)), Some(&(now, is))) = (self.needs.front(), self.needs.back()) else { return 0.0 };
        if now <= then { 0.0 } else { is.saturating_sub(was) as f64 * 1000.0 / (now - then) as f64 }
    }

    /// What the machine should have, before its bounds: the need, what it grows by until a resize lands, and room.
    fn target(&self, report: &Report, tuning: &Tuning) -> u64 {
        let ahead = (self.rate() * tuning.resize_ms as f64 / 1000.0) as u64;
        let target = report.needs_mib + ahead + reserve(report.needs_mib);
        // Behind the brake the need is hidden: the workload wants more than it could take. So double.
        if report.braked { target.max(report.total_mib * 2) } else { target }
    }

    pub fn memory(&mut self, now: u64, report: &Report, size_mib: u64, bounds: &Bounds, tuning: &Tuning) -> Move {
        self.needs.push_back((now, report.needs_mib));
        while self.needs.front().is_some_and(|&(at, _)| at + WINDOW_MS < now) {
            self.needs.pop_front();
        }
        let floor = bounds.min_mib.max(bounds.base_mib);
        let target = self.target(report, tuning).clamp(floor, bounds.max_mib);
        let up = round_up(target, bounds.base_mib).min(round_down(bounds.max_mib, bounds.base_mib));
        if up > size_mib {
            self.small_since = None;
            return Move::Grow(up);
        }
        match report.trial {
            Trial::Running => return Move::Stay,
            Trial::Held(at) if at >= up && at < size_mib => {
                self.failed = 0;
                self.small_since = None;
                return Move::Shrink(at);
            }
            Trial::Failed => {
                let wait = tuning.retry_after_ms << self.failed.min(5);
                self.failed += 1;
                self.not_before = now + wait;
                self.small_since = None;
                return Move::Stay;
            }
            Trial::None | Trial::Held(_) => {}
        }
        // Two steps apart at the least, or a machine at the edge would go up and down for ever.
        if up + 2 * crate::STEP_MIB > size_mib {
            self.small_since = None;
            return Move::Stay;
        }
        let since = *self.small_since.get_or_insert(now);
        if now - since >= tuning.shrink_after_ms && now >= self.not_before { Move::Try(up) } else { Move::Stay }
    }

    /// The processors the machine should have.
    pub fn cpus(&mut self, now: u64, report: &Report, bounds: &Bounds, tuning: &Tuning) -> u32 {
        const SHORT_MS: u64 = 300;
        let has = report.cpus.max(1);
        let wants = report.busy + report.waiting;
        let short = report.waiting > 0.25 && report.busy > 0.8 * f64::from(has);
        if short && has < bounds.max_cpus {
            self.cpu_spare_since = None;
            let since = *self.cpu_short_since.get_or_insert(now);
            if now - since >= SHORT_MS {
                self.cpu_short_since = None;
                return ((wants / 0.8).ceil() as u32).clamp(has + 1, bounds.max_cpus);
            }
            return has;
        }
        self.cpu_short_since = None;
        let fits = ((wants / 0.6).ceil() as u32).clamp(bounds.min_cpus.max(1), bounds.max_cpus);
        if fits >= has {
            self.cpu_spare_since = None;
            return has;
        }
        let since = *self.cpu_spare_since.get_or_insert(now);
        if now - since < tuning.shrink_after_ms {
            return has;
        }
        self.cpu_spare_since = None;
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Bounds = Bounds { base_mib: 512, min_mib: 512, max_mib: 4096, min_cpus: 1, max_cpus: 4 };

    fn report(total_mib: u64, needs_mib: u64) -> Report {
        Report { total_mib, needs_mib, cpus: 1, ..Report::default() }
    }

    #[test]
    fn a_quiet_machine_stays_as_it_is() {
        let mut sizer = Sizer::default();
        for now in (0..120_000).step_by(100) {
            assert_eq!(sizer.memory(now, &report(512, 200), 512, &BOUNDS, &Tuning::default()), Move::Stay);
        }
    }

    #[test]
    fn it_grows_before_the_memory_is_gone_when_the_need_rises() {
        let mut sizer = Sizer::default();
        let mut grew_at = None;
        // 100 MiB a second: 2 s of resize is 200 MiB, asked for while they are still free.
        for now in (0..3_000).step_by(100) {
            let needs = 150 + now / 10;
            if let Move::Grow(to) = sizer.memory(now, &report(512, needs), 512, &BOUNDS, &Tuning::default()) {
                grew_at = Some((needs, to));
                break;
            }
        }
        let (needs, to) = grew_at.expect("it grows");
        assert!(needs + 200 <= 512, "asked at {needs} MiB");
        assert_eq!((to - 512) % 128, 0);
    }

    #[test]
    fn behind_the_brake_it_doubles_and_never_passes_its_most() {
        let mut sizer = Sizer::default();
        let braked = Report { braked: true, ..report(512, 400) };
        assert_eq!(sizer.memory(0, &braked, 512, &BOUNDS, &Tuning::default()), Move::Grow(1024));
        let braked = Report { braked: true, ..report(3072, 2900) };
        assert_eq!(sizer.memory(100, &braked, 3072, &BOUNDS, &Tuning::default()), Move::Grow(4096));
        let braked = Report { braked: true, ..report(4096, 4000) };
        assert_eq!(sizer.memory(200, &braked, 4096, &BOUNDS, &Tuning::default()), Move::Stay);
    }

    #[test]
    fn it_tries_a_smaller_size_before_it_takes_anything() {
        let (mut sizer, tuning) = (Sizer::default(), Tuning::default());
        let quiet = report(2048, 300);
        assert_eq!(sizer.memory(0, &quiet, 2048, &BOUNDS, &tuning), Move::Stay);
        assert_eq!(sizer.memory(29_900, &quiet, 2048, &BOUNDS, &tuning), Move::Stay);
        assert_eq!(sizer.memory(30_000, &quiet, 2048, &BOUNDS, &tuning), Move::Try(512));
        let trying = Report { trial: Trial::Running, ..quiet };
        assert_eq!(sizer.memory(31_000, &trying, 2048, &BOUNDS, &tuning), Move::Stay);
        let held = Report { trial: Trial::Held(512), ..quiet };
        assert_eq!(sizer.memory(35_000, &held, 2048, &BOUNDS, &tuning), Move::Shrink(512));
    }

    #[test]
    fn a_trial_that_failed_is_tried_again_later_each_time() {
        let (mut sizer, tuning) = (Sizer::default(), Tuning::default());
        let quiet = report(2048, 300);
        let failed = Report { trial: Trial::Failed, ..quiet };
        let mut tried = vec![];
        let mut now = 0;
        while tried.len() < 4 {
            if let Move::Try(_) = sizer.memory(now, &quiet, 2048, &BOUNDS, &tuning) {
                tried.push(now);
                now += 100;
                sizer.memory(now, &failed, 2048, &BOUNDS, &tuning);
            }
            now += 100;
        }
        let gaps: Vec<u64> = tried.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.windows(2).all(|w| w[1] > w[0] + 50_000), "{gaps:?}");
    }

    #[test]
    fn a_need_that_comes_back_during_a_trial_wins() {
        let mut sizer = Sizer::default();
        let back = Report { trial: Trial::Held(512), ..report(2048, 1800) };
        assert!(matches!(sizer.memory(0, &back, 2048, &BOUNDS, &Tuning::default()), Move::Grow(_)));
    }

    #[test]
    fn at_the_edge_it_does_not_go_up_and_down() {
        let mut sizer = Sizer::default();
        let mut size = 512;
        let mut moves = 0;
        for now in (0..600_000).step_by(100) {
            let needs = if (now / 5_000) % 2 == 0 { 470 } else { 440 };
            match sizer.memory(now, &report(size, needs), size, &BOUNDS, &Tuning::default()) {
                Move::Grow(to) | Move::Try(to) | Move::Shrink(to) => (size, moves) = (to, moves + 1),
                Move::Stay => {}
            }
        }
        assert!(moves <= 1, "{moves} moves");
    }

    #[test]
    fn processors_come_when_threads_wait_and_go_after_a_quiet_while() {
        let (mut sizer, tuning) = (Sizer::default(), Tuning::default());
        let short = Report { cpus: 1, busy: 1.0, waiting: 2.0, ..Report::default() };
        assert_eq!(sizer.cpus(0, &short, &BOUNDS, &tuning), 1);
        assert_eq!(sizer.cpus(300, &short, &BOUNDS, &tuning), 4);
        let idle = Report { cpus: 4, busy: 0.1, waiting: 0.0, ..Report::default() };
        assert_eq!(sizer.cpus(1_000, &idle, &BOUNDS, &tuning), 4);
        assert_eq!(sizer.cpus(31_000, &idle, &BOUNDS, &tuning), 1);
    }

    #[test]
    fn a_busy_processor_nobody_waits_for_is_enough() {
        let mut sizer = Sizer::default();
        let full = Report { cpus: 1, busy: 1.0, waiting: 0.02, ..Report::default() };
        for now in (0..60_000).step_by(100) {
            assert_eq!(sizer.cpus(now, &full, &BOUNDS, &Tuning::default()), 1);
        }
    }
}
