//! The brake: `memory.high` of the cgroup that holds the machine's workload.
//!
//! A resize takes far longer than a program needs to fill the memory that is left. Past `memory.high` the kernel makes
//! the program that allocates reclaim and sleep instead of killing it, so the brake buys the time the resize takes.
//! It is set from the memory the guest sees, so it lifts by itself the moment new memory is online, with no round trip.
//!
//! A brake that nobody releases is worse than none. It is let go when the machine cannot grow (the kernel's ordinary
//! behaviour is then the right one) and when no controller has answered for [`LEASE_MS`].

/// How long the brake outlives the last answer of the controller.
pub const LEASE_MS: u64 = 5_000;

/// What the agent knows when it places the brake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Memory the guest has now, `MemTotal`.
    pub total_mib: u64,
    /// Memory in use outside the workload's cgroup: the kernel, init and the agent.
    pub outside_mib: u64,
    /// The machine may still be given more memory.
    pub can_grow: bool,
    /// Since the controller last answered; none when it never has.
    pub answered_ms_ago: Option<u64>,
}

/// Memory kept free between the brake and the end of memory. The throttle works as a program returns from the kernel,
/// so a large fault or several programs at once overshoot it.
#[must_use]
pub fn cushion(total_mib: u64) -> u64 {
    (total_mib / 10).clamp(48, 512)
}

/// `memory.high` in MiB, or none for `max`: no brake.
#[must_use]
pub fn place(seen: Seen) -> Option<u64> {
    let led = seen.answered_ms_ago.is_some_and(|ago| ago <= LEASE_MS);
    if !seen.can_grow || !led {
        return None;
    }
    let kept = seen.outside_mib + cushion(seen.total_mib);
    // Never below a quarter of the memory: an odd reading must not stall the machine.
    Some(seen.total_mib.saturating_sub(kept).max(seen.total_mib / 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEEN: Seen = Seen { total_mib: 1024, outside_mib: 60, can_grow: true, answered_ms_ago: Some(100) };

    #[test]
    fn it_keeps_the_cushion_and_what_is_used_outside_free() {
        assert_eq!(place(SEEN), Some(1024 - 60 - 102));
    }

    #[test]
    fn it_lifts_with_the_memory_the_guest_sees() {
        assert!(place(Seen { total_mib: 2048, ..SEEN }) > place(SEEN));
    }

    #[test]
    fn it_lets_go_of_a_machine_that_cannot_grow() {
        assert_eq!(place(Seen { can_grow: false, ..SEEN }), None);
    }

    #[test]
    fn it_lets_go_when_the_controller_is_silent_or_was_never_there() {
        assert_eq!(place(Seen { answered_ms_ago: Some(LEASE_MS + 1), ..SEEN }), None);
        assert_eq!(place(Seen { answered_ms_ago: None, ..SEEN }), None);
    }

    #[test]
    fn an_odd_reading_never_stalls_the_machine() {
        assert_eq!(place(Seen { outside_mib: 5000, ..SEEN }), Some(256));
    }
}
