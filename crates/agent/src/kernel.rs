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
    /// What virtax has given the machine, as it counts: with what the kernel keeps for itself and never shows.
    pub total_mib: u64,
    /// What cannot be reclaimed without killing: all but what is free and what the kernel can drop.
    pub needs_mib: u64,
}

/// `MemTotal` and `MemAvailable` of `/proc/meminfo`, in MiB. What is available leaves out shared memory and the part of
/// the page cache that has to stay.
#[must_use]
pub fn meminfo(text: &str) -> (u64, u64) {
    let of = table(text);
    let mib = |name| of.get(name).copied().unwrap_or(0) >> 10;
    (mib("MemTotal"), mib("MemAvailable"))
}

/// The size of the memory the machine started with. The firmware's map is made once, as the machine boots, and a
/// machine started from a point still has it: memory that a resize brings is never in it.
pub fn started_with(memmap: &Path) -> io::Result<u64> {
    let hex = |text: String| u64::from_str_radix(text.trim().trim_start_matches("0x"), 16).map_err(io::Error::other);
    let mut bytes = 0;
    for entry in std::fs::read_dir(memmap)? {
        let at = entry?.path();
        if read(at.join("type"))?.trim() == "System RAM" {
            bytes += hex(read(at.join("end"))?)? + 1 - hex(read(at.join("start"))?)?;
        }
    }
    // The map leaves out a few hundred KiB below the first MiB.
    Ok(bytes.div_ceil(1 << 20))
}

/// The memory the machine has now, as virtax counts it: what it started with, and the blocks that came since.
pub fn given(memory: &Path, base_mib: u64) -> io::Result<u64> {
    let size = u64::from_str_radix(read(memory.join("block_size_bytes"))?.trim(), 16).map_err(io::Error::other)? >> 20;
    let mut online = 0;
    for entry in std::fs::read_dir(memory)? {
        let state = entry?.path().join("state");
        online += u64::from(read(state).is_ok_and(|state| state.trim() == "online"));
    }
    Ok(base_mib + online.saturating_sub(base_mib.div_ceil(size.max(1))) * size)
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A directory of its own for one test, gone with it.
    struct Made(std::path::PathBuf);

    impl Made {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("headroom-{name}-{}", std::process::id()));
            for (path, text) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Self(root)
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn meminfo_is_read_in_mib() {
        assert_eq!(meminfo("MemTotal:  500000 kB\nMemFree:  1 kB\nMemAvailable:  400000 kB\n"), (488, 390));
    }

    #[test]
    fn what_it_started_with_is_the_ram_of_the_firmware_s_map() {
        let map = Made::new(
            "map",
            &[
                ("0/type", "System RAM\n"),
                ("0/start", "0x0\n"),
                ("0/end", "0x9fbff\n"),
                ("1/type", "Reserved\n"),
                ("1/start", "0x9fc00\n"),
                ("1/end", "0xfffff\n"),
                ("2/type", "System RAM\n"),
                ("2/start", "0x100000\n"),
                ("2/end", "0x1fffffff\n"),
            ],
        );
        assert_eq!(started_with(&map.0).unwrap(), 512);
    }

    #[test]
    fn blocks_that_came_since_are_added_to_what_it_started_with() {
        let mut files = vec![("block_size_bytes", "8000000\n"), ("memory9/state", "offline\n")];
        files.extend(["memory0/state", "memory1/state", "memory2/state", "memory3/state"].map(|at| (at, "online\n")));
        files.extend(["memory4/state", "memory32/state"].map(|at| (at, "online\n")));
        let memory = Made::new("blocks", &files);
        // 450 MiB fill four blocks, the last in part; two more came.
        assert_eq!(given(&memory.0, 450).unwrap(), 450 + 256);
        assert_eq!(given(&memory.0, 1024).unwrap(), 1024);
    }

    #[test]
    fn processors_add_up_what_ran_and_what_waited() {
        let text = "version 17\ntimestamp 4294\ncpu0 0 0 0 0 0 0 5000000 2000000 7\ndomain0 SMP 3 1 2 3\ncpu1 0 0 0 0 0 0 1000000 0 3\n";
        assert_eq!(processors(text), Processors { online: 2, busy_us: 6000, waiting_us: 2000 });
    }

    #[test]
    fn text_that_is_not_as_expected_reads_as_nothing() {
        assert_eq!(meminfo("what"), (0, 0));
        assert_eq!(processors("cpu0 1 2\n"), Processors::default());
    }
}
