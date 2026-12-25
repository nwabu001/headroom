//! What the kernel says, read from its files. Each parser takes text, so that it is tested without a kernel.

use std::collections::HashMap;
use std::io;
use std::path::Path;

/// `/proc/meminfo`, `memory.stat` and the like: a name and a number on each line.
#[must_use]
pub fn table(text: &str) -> HashMap<&str, u64> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            Some((words.next()?.trim_end_matches(':'), words.next()?.parse().ok()?))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total_mib: u64,
    /// What cannot be reclaimed without killing: all but what is free and what the kernel can drop.
    pub needs_mib: u64,
}

/// From `/proc/meminfo`. `MemAvailable` leaves out shared memory and what must stay of the page cache, so what is not
/// available is what the machine needs.
#[must_use]
pub fn memory(meminfo: &str) -> Memory {
    let of = table(meminfo);
    let kib = |name| of.get(name).copied().unwrap_or(0);
    Memory { total_mib: kib("MemTotal") >> 10, needs_mib: kib("MemTotal").saturating_sub(kib("MemAvailable")) >> 10 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Processors {
    pub online: u32,
    pub busy_us: u64,
    pub waiting_us: u64,
}

/// From `/proc/schedstat`: for each processor, how long tasks ran on it and how long runnable ones waited for it, in
/// nanoseconds. This kernel is built without PSI; the scheduler's run delay says the same of processors, and exactly.
#[must_use]
pub fn processors(schedstat: &str) -> Processors {
    let mut seen = Processors::default();
    for line in schedstat.lines().filter(|line| line.starts_with("cpu")) {
        let numbers: Vec<u64> = line.split_ascii_whitespace().skip(1).filter_map(|word| word.parse().ok()).collect();
        // Seven to nine numbers, by version; run time, run delay and the count of slices are always the last three.
        let [.., ran, waited, _slices] = numbers[..] else { continue };
        seen.online += 1;
        seen.busy_us += ran / 1000;
        seen.waiting_us += waited / 1000;
    }
    seen
}

pub fn read(path: impl AsRef<Path>) -> io::Result<String> {
    std::fs::read_to_string(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_available_is_needed() {
        let seen = memory("MemTotal:         500000 kB\nMemFree:    1 kB\nMemAvailable:     400000 kB\nShmem: 9 kB\n");
        assert_eq!(seen, Memory { total_mib: 488, needs_mib: 97 });
    }

    #[test]
    fn processors_add_up_what_ran_and_what_waited() {
        let text = "version 17\ntimestamp 4294\ncpu0 0 0 0 0 0 0 5000000 2000000 7\ndomain0 SMP 3 1 2 3\ncpu1 0 0 0 0 0 0 1000000 0 3\n";
        assert_eq!(processors(text), Processors { online: 2, busy_us: 6000, waiting_us: 2000 });
    }

    #[test]
    fn text_that_is_not_as_expected_reads_as_nothing() {
        assert_eq!(memory("what"), Memory::default());
        assert_eq!(processors("cpu0 1 2\n"), Processors::default());
    }
}
