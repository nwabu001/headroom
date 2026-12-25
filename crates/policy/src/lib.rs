//! How large each machine should be. Everything here is a pure function of what it is given, or a small state machine
//! that is told the time, so that every decision Headroom makes can be tested without a cluster.
//!
//! * [`brake`]: where the guest holds its workload back while more memory is on its way.
//! * [`sizing`]: what size one machine should have.
//! * [`arbiter`]: who gets what when a worker cannot give every machine what it asks for.
//! * [`fleet`]: all machines of a worker together, over time.

pub mod arbiter;
pub mod brake;
pub mod fleet;
pub mod sizing;

/// virtax changes a running machine's memory in steps of this many MiB, counted from what it started with.
pub const STEP_MIB: u64 = 128;

/// The smallest size virtax can give a machine started with `base` that holds `mib`.
#[must_use]
pub fn round_up(mib: u64, base: u64) -> u64 {
    base + mib.saturating_sub(base).div_ceil(STEP_MIB) * STEP_MIB
}

/// The largest size virtax can give a machine started with `base` that is no more than `mib`; `base` at the least.
#[must_use]
pub fn round_down(mib: u64, base: u64) -> u64 {
    base + mib.saturating_sub(base) / STEP_MIB * STEP_MIB
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_whole_steps_above_what_the_machine_started_with() {
        assert_eq!(round_up(513, 512), 640);
        assert_eq!(round_up(640, 512), 640);
        assert_eq!(round_up(100, 512), 512);
        assert_eq!(round_down(767, 512), 640);
        assert_eq!(round_down(100, 512), 512);
        assert_eq!(round_up(1000, 600), 1112);
    }
}
