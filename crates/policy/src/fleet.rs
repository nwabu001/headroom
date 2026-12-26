//! Every machine of one worker, and one memory budget between them.
//!
//! [`Fleet::report`] takes what an agent saw and answers what to do about that machine. A machine that asks for more
//! than is free gets what is free, and the machines that hold more than their share are asked to live with less at
//! once, by the same trial that comes before every shrink. So nothing is taken that a workload still uses.

use std::collections::BTreeMap;

use crate::arbiter::{Ask, share};
use crate::sizing::{Bounds, Move, Report, Sizer, Trial, Tuning};
use crate::{STEP_MIB, round_down};

/// How long a machine is held by its brake while others are asked for memory. Then the brake is let go, and the
/// machine is on its own, as it would be without Headroom.
pub const PATIENCE_MS: u64 = 15_000;
/// A resize that the guest has not carried out after this long is taken as it is: a guest may keep memory.
const RESIZE_MOST_MS: u64 = 20_000;
/// Processors that the guest has not got after this long are asked for again.
const CPUS_MOST_MS: u64 = 5_000;
/// After virtax refused a resize, as it does while a machine moves to another worker, the next one waits this long.
const REFUSED_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub memory_mib: u64,
    pub cpus: u32,
}

/// What to do about a machine after one report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// For its agent: hold the workload at the brake, more memory may come.
    pub can_grow: bool,
    /// For its agent: live within this much; none when zero.
    pub try_mib: u64,
    /// Others wait for what it can spare: a short trial will do.
    pub hurried: bool,
    /// What it wants and only the others can give; none when zero.
    pub waits_for_mib: u64,
    /// For virtax: resize it now.
    pub resize: Option<Size>,
}

#[derive(Clone, Copy, Debug)]
struct Resizing {
    from_mib: u64,
    to_mib: u64,
    since: u64,
}

#[derive(Debug)]
struct Member {
    bounds: Bounds,
    weight: u32,
    /// What it holds of the budget: what it has, or is being given.
    size: Size,
    wants_mib: u64,
    needs_mib: u64,
    sizer: Sizer,
    resizing: Option<Resizing>,
    /// The processors asked for, and since when. They take most of a second to come.
    cpus_coming: Option<(u32, u64)>,
    trying: u64,
    /// Others need what it can spare: it is asked at once, not after a quiet while.
    called: bool,
    short_since: Option<u64>,
    /// When virtax last refused to resize it; none once a resize has landed or none is wanted.
    refused_at: Option<u64>,
}

#[derive(Debug)]
pub struct Fleet {
    budget_mib: u64,
    tuning: Tuning,
    members: BTreeMap<String, Member>,
}

impl Fleet {
    #[must_use]
    pub fn new(budget_mib: u64, tuning: Tuning) -> Self {
        Self { budget_mib, tuning, members: BTreeMap::new() }
    }

    pub fn set_budget(&mut self, mib: u64) {
        self.budget_mib = mib;
    }

    #[must_use]
    pub fn given_mib(&self) -> u64 {
        self.members.values().map(|member| member.size.memory_mib).sum()
    }

    #[must_use]
    pub fn budget_mib(&self) -> u64 {
        self.budget_mib
    }

    /// How long resizes have taken of late, until the guest could use the memory.
    #[must_use]
    pub fn resize_ms(&self) -> u64 {
        self.tuning.resize_ms
    }

    pub fn join(&mut self, id: &str, bounds: Bounds, weight: u32, size: Size) {
        let member = Member {
            bounds,
            weight,
            size,
            wants_mib: size.memory_mib,
            needs_mib: 0,
            sizer: Sizer::default(),
            resizing: None,
            cpus_coming: None,
            trying: 0,
            called: false,
            short_since: None,
            refused_at: None,
        };
        self.members.insert(id.to_owned(), member);
    }

    pub fn leave(&mut self, id: &str) {
        self.members.remove(id);
    }

    /// The resize could not be asked for: the machine is as large as it was.
    pub fn refused(&mut self, now: u64, id: &str) {
        let Some(member) = self.members.get_mut(id) else { return };
        member.cpus_coming = None;
        member.refused_at = Some(now);
        if let Some(resizing) = member.resizing.take() {
            member.size.memory_mib = resizing.from_mib;
        }
    }

    pub fn report(&mut self, now: u64, id: &str, report: &Report) -> Decision {
        let Some(member) = self.members.get_mut(id) else { return Decision::default() };
        member.needs_mib = report.needs_mib;
        if let Some(resizing) = member.resizing {
            let grows = resizing.to_mib > resizing.from_mib;
            let there = if grows { report.total_mib >= resizing.to_mib } else { report.total_mib <= resizing.to_mib };
            let took = now.saturating_sub(resizing.since);
            if there && grows {
                // Three parts what it was, one part this one; within what makes sense.
                self.tuning.resize_ms = ((self.tuning.resize_ms * 3 + took) / 4).clamp(200, 10_000);
            }
            if there || took > RESIZE_MOST_MS {
                member.size.memory_mib = report.total_mib;
                member.resizing = None;
                member.refused_at = None;
                member.trying = 0;
            }
        } else if report.total_mib > 0 {
            // Nothing of ours is under way, so the guest is right: someone else may resize it too.
            member.size.memory_mib = report.total_mib;
        }

        let tuning =
            Tuning { shrink_after_ms: if member.called { 0 } else { self.tuning.shrink_after_ms }, ..self.tuning };
        member.cpus_coming =
            member.cpus_coming.filter(|&(to, since)| report.cpus != to && now.saturating_sub(since) <= CPUS_MOST_MS);
        let mut cpus = member.sizer.cpus(now, report, &member.bounds, &self.tuning);
        let too_soon = member.refused_at.is_some_and(|at| now.saturating_sub(at) < REFUSED_MS);
        if member.cpus_coming.is_some() || too_soon {
            cpus = report.cpus;
        } else if cpus != report.cpus {
            member.cpus_coming = Some((cpus, now));
        }
        let mut size = Size { memory_mib: member.size.memory_mib, cpus };
        let mut try_mib = member.trying;
        match member.sizer.memory(now, report, member.size.memory_mib, &member.bounds, &tuning) {
            Move::Grow(to) => {
                member.wants_mib = to;
                (member.called, try_mib) = (false, 0);
                size.memory_mib = if too_soon { size.memory_mib } else { self.grant(id, to) };
            }
            Move::Try(at) if member.resizing.is_none() => {
                member.wants_mib = at;
                try_mib = at;
            }
            Move::Shrink(at) if member.resizing.is_none() && !too_soon => {
                member.wants_mib = at;
                member.called = false;
                size.memory_mib = at;
            }
            Move::Try(_) | Move::Shrink(_) => {}
            Move::Stay => {
                member.wants_mib = member.wants_mib.min(member.size.memory_mib);
                if report.trial == Trial::Failed {
                    (member.called, try_mib) = (false, 0);
                }
            }
        }

        let free = self.budget_mib.saturating_sub(self.given_mib());
        let Some(member) = self.members.get_mut(id) else { return Decision::default() };
        let most = round_down(member.bounds.max_mib, member.bounds.base_mib);
        let was = member.size;
        if member.wants_mib <= was.memory_mib && !too_soon {
            member.refused_at = None;
        }
        let refused = member.refused_at.is_some() && member.wants_mib > was.memory_mib;
        // It lacks something only the others can give, or that virtax does not give now.
        let short = member.wants_mib > size.memory_mib || refused;
        let since = if short { Some(*member.short_since.get_or_insert(now)) } else { None };
        member.short_since = since;
        let waited_out = since.is_some_and(|since| now - since > PATIENCE_MS) && (free < STEP_MIB || refused);

        member.trying = try_mib;
        member.size = size;
        if size.memory_mib != was.memory_mib {
            // One that is under way already is carried on from: only its end counts.
            let from_mib = member.resizing.map_or(was.memory_mib, |resizing| resizing.from_mib);
            member.resizing = Some(Resizing { from_mib, to_mib: size.memory_mib, since: now });
        }
        Decision {
            can_grow: (member.resizing.is_some() && !refused) || (size.memory_mib < most && !waited_out),
            try_mib,
            hurried: member.called,
            waits_for_mib: if short { member.wants_mib } else { 0 },
            resize: (size.memory_mib != was.memory_mib || cpus != report.cpus).then_some(size),
        }
    }

    /// How large `id` may become now, on its way to `to`. Calls on the others when that is less.
    fn grant(&mut self, id: &str, to: u64) -> u64 {
        let given = self.given_mib();
        let Some(member) = self.members.get(id) else { return 0 };
        let (has, base) = (member.size.memory_mib, member.bounds.base_mib);
        let free = self.budget_mib.saturating_sub(given);
        if to <= has + free {
            return to;
        }
        let asks: Vec<Ask> = self
            .members
            .iter()
            .map(|(id, member)| Ask {
                id: id.clone(),
                floor_mib: member.bounds.min_mib.max(member.bounds.base_mib),
                wants_mib: member.wants_mib.max(member.size.memory_mib),
                weight: member.weight,
            })
            .collect();
        for (ask, part) in asks.iter().zip(share(self.budget_mib, &asks)) {
            if ask.id != id
                && let Some(other) = self.members.get_mut(&ask.id)
                && other.size.memory_mib > part
                && other.resizing.is_none()
            {
                other.called = true;
            }
        }
        round_down(has + free, base).max(has)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Bounds = Bounds { base_mib: 512, min_mib: 512, max_mib: 4096, min_cpus: 1, max_cpus: 2 };

    fn fleet(budget: u64, sizes: &[(&str, u64)]) -> Fleet {
        let mut fleet = Fleet::new(budget, Tuning::default());
        for &(id, memory_mib) in sizes {
            fleet.join(id, ONE, 1, Size { memory_mib, cpus: 1 });
        }
        fleet
    }

    fn sees(total_mib: u64, needs_mib: u64) -> Report {
        Report { total_mib, needs_mib, cpus: 1, ..Report::default() }
    }

    fn braked(total_mib: u64, needs_mib: u64) -> Report {
        Report { braked: true, ..sees(total_mib, needs_mib) }
    }

    #[test]
    fn a_braked_machine_is_given_more_at_once_and_only_once() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        let first = fleet.report(0, "a", &braked(512, 420));
        assert_eq!(first.resize, Some(Size { memory_mib: 1024, cpus: 1 }));
        assert!(first.can_grow);
        assert_eq!(fleet.report(100, "a", &sees(512, 420)).resize, None, "it is on its way");
    }

    #[test]
    fn processors_are_asked_for_once_while_they_are_on_their_way() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        let busy = Report { busy: 1.0, waiting: 2.0, ..sees(512, 100) };
        let asked = |fleet: &mut Fleet, from: u64, to: u64| {
            (from..to).step_by(100).filter(|&now| fleet.report(now, "a", &busy).resize.is_some()).count()
        };
        assert_eq!(asked(&mut fleet, 0, 3_000), 1);
        assert_eq!(asked(&mut fleet, 3_000, 7_000), 1, "they never came: once more");
        fleet.refused(7_000, "a");
        assert_eq!(asked(&mut fleet, 7_000, 8_000), 1, "it was refused: once more");
    }

    #[test]
    fn it_learns_how_long_a_resize_takes() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        fleet.report(0, "a", &braked(512, 420));
        fleet.report(600, "a", &sees(1024, 420));
        assert_eq!(fleet.resize_ms(), (2000 * 3 + 600) / 4);
    }

    #[test]
    fn what_is_free_is_given_and_the_idle_are_called_for_the_rest() {
        let mut fleet = fleet(4096, &[("busy", 512), ("idle", 3328)]);
        let busy = fleet.report(0, "busy", &braked(512, 480));
        assert_eq!(busy.resize.map(|size| size.memory_mib), Some(768));
        assert!(busy.can_grow, "it is held while the others are asked");
        assert_eq!(busy.waits_for_mib, 1024);
        let idle = fleet.report(50, "idle", &sees(3328, 300));
        assert_eq!(idle.try_mib, 512, "asked at once, and not after a quiet while");
        assert_eq!(idle.resize, None, "nothing is taken before it has shown it can do without");
        let held = Report { trial: Trial::Held(512), ..sees(3328, 300) };
        assert_eq!(fleet.report(5_100, "idle", &held).resize.map(|size| size.memory_mib), Some(512));
        // What is being taken is not free before the guest has let it go.
        fleet.report(5_200, "busy", &braked(768, 700));
        assert!(fleet.given_mib() <= 4096);
    }

    #[test]
    fn one_that_uses_its_memory_is_not_robbed() {
        let mut fleet = fleet(4096, &[("busy", 512), ("full", 3584)]);
        fleet.report(0, "busy", &braked(512, 480));
        let full = fleet.report(50, "full", &sees(3584, 2800));
        assert_eq!((full.try_mib, full.resize), (0, None));
    }

    #[test]
    fn when_nobody_can_give_the_brake_is_let_go() {
        let mut fleet = fleet(1024, &[("a", 512), ("b", 512)]);
        assert!(fleet.report(0, "a", &braked(512, 480)).can_grow);
        assert!(!fleet.report(PATIENCE_MS + 1, "a", &braked(512, 480)).can_grow);
    }

    #[test]
    fn a_machine_at_its_most_is_not_held() {
        let mut fleet = fleet(8192, &[("a", 4096)]);
        assert!(!fleet.report(0, "a", &sees(4096, 4000)).can_grow);
    }

    #[test]
    fn a_resize_that_is_refused_gives_back_what_it_held() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        fleet.report(0, "a", &braked(512, 420));
        fleet.refused(50, "a");
        assert_eq!(fleet.given_mib(), 512);
        assert!(fleet.report(50 + REFUSED_MS, "a", &braked(512, 420)).resize.is_some(), "and is asked for again");
    }

    #[test]
    fn a_guest_that_keeps_memory_is_counted_as_it_is() {
        let mut fleet = fleet(8192, &[("a", 2048)]);
        fleet.report(0, "a", &sees(2048, 100));
        let held = Report { trial: Trial::Held(512), ..sees(2048, 100) };
        assert!(fleet.report(40_000, "a", &held).resize.is_some());
        fleet.report(40_000 + RESIZE_MOST_MS + 1, "a", &sees(1152, 100));
        assert_eq!(fleet.given_mib(), 1152);
    }

    #[test]
    fn a_size_that_someone_else_changed_is_taken_as_it_is() {
        let mut fleet = fleet(8192, &[("a", 2048)]);
        fleet.report(0, "a", &sees(512, 100));
        assert_eq!(fleet.given_mib(), 512);
        assert!(fleet.report(100, "a", &braked(512, 420)).resize.is_some());
    }

    /// Machines with needs that jump about, on a made-up virtax that takes two seconds for a resize.
    #[test]
    fn whatever_happens_the_budget_holds_and_every_need_that_fits_is_met() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move |most: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % most
        };
        for _ in 0..40 {
            let names = ["a", "b", "c", "d"];
            let budget = 4096;
            let mut fleet = fleet(budget, &names.map(|name| (name, 512)));
            let mut total = [512u64; 4];
            let mut needs = [100u64; 4];
            let mut coming: [Option<(u64, u64)>; 4] = [None; 4];
            let mut trial: [(u64, u64); 4] = [(0, 0); 4];
            for now in (0..200_000u64).step_by(100) {
                for i in 0..4 {
                    if now % 20_000 == 0 {
                        // Together they fit the budget, with the room each is to have.
                        needs[i] = 100 + next(560);
                    }
                    if let Some((at, to)) = coming[i]
                        && now >= at
                    {
                        (total[i], coming[i]) = (to, None);
                    }
                    let held = trial[i].0 > 0 && now - trial[i].1 >= 5_000;
                    let report = Report {
                        braked: needs[i] + 100 > total[i],
                        trial: match trial[i].0 {
                            0 => Trial::None,
                            mib if needs[i] + 60 > mib => Trial::Failed,
                            mib if held => Trial::Held(mib),
                            _ => Trial::Running,
                        },
                        ..sees(total[i], needs[i].min(total[i]))
                    };
                    let decision = fleet.report(now, names[i], &report);
                    if decision.try_mib != trial[i].0 {
                        trial[i] = (decision.try_mib, now);
                    }
                    if let Some(size) = decision.resize
                        && size.memory_mib != total[i]
                    {
                        coming[i] = Some((now + 2_000, size.memory_mib));
                    }
                }
                assert!(fleet.given_mib() <= budget, "{} MiB given at {now}", fleet.given_mib());
                if now % 20_000 == 19_900 {
                    for i in 0..4 {
                        assert!(total[i] >= needs[i], "{} needs {} and has {} at {now}", names[i], needs[i], total[i]);
                    }
                }
            }
        }
    }

    /// virtax resizes no machine that is on its way to another worker, and none past what its worker has.
    #[test]
    fn a_refused_resize_is_asked_for_again_but_not_at_every_report() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        let mut asked = 0;
        for now in (0..5_000).step_by(100) {
            if fleet.report(now, "a", &braked(512, 480)).resize.is_some() {
                asked += 1;
                fleet.refused(now, "a");
            }
        }
        assert!((8..=11).contains(&asked), "{asked}");
        assert_eq!(fleet.given_mib(), 512);
    }

    #[test]
    fn the_brake_lets_go_when_virtax_keeps_refusing_and_holds_again_once_it_gives() {
        let mut fleet = fleet(8192, &[("a", 512)]);
        let mut held_until = 0;
        for now in (0..30_000).step_by(100) {
            let decision = fleet.report(now, "a", &braked(512, 480));
            if decision.can_grow {
                held_until = now;
            }
            if decision.resize.is_some() {
                fleet.refused(now, "a");
            }
        }
        assert!((PATIENCE_MS..PATIENCE_MS + 1_000).contains(&held_until), "{held_until}");
        let given = (30_000..31_000).step_by(100).find_map(|now| fleet.report(now, "a", &sees(512, 480)).resize);
        let to = given.expect("asked for again").memory_mib;
        assert!(fleet.report(31_500, "a", &sees(to, 480)).can_grow);
    }
}
