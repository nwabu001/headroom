//! The cgroup that holds the machine's workload, and so carries the brake.
//!
//! virtax's init runs everything in the root cgroup, which takes no limits, and mounts no cgroup file system. So the
//! agent mounts one of its own and moves the workload into a group under the root. Init, the kernel's threads and the
//! guest services stay outside: if the agent could be stalled by its own brake, nobody would be left to release it.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::kernel::{read, table};

const GROUP: &str = "headroom";

pub struct Workload {
    root: PathBuf,
    group: PathBuf,
}

/// Processes that stay outside: init, the kernel's threads (which descend from process 2) and the guest services with
/// all they started. `parents` is every process with its parent; `services` are the guest services themselves.
#[must_use]
pub fn outsiders(parents: &[(u32, u32)], services: &HashSet<u32>) -> HashSet<u32> {
    let mut outside: HashSet<u32> = services.iter().copied().chain([1, 2]).collect();
    loop {
        let before = outside.len();
        for &(pid, parent) in parents {
            if parent != 1 && outside.contains(&parent) {
                outside.insert(pid);
            }
        }
        if outside.len() == before {
            return outside;
        }
    }
}

/// The parent in `/proc/PID/stat`, whose second field is a name that may hold spaces and brackets.
#[must_use]
pub fn parent(stat: &str) -> Option<u32> {
    stat.rsplit_once(')')?.1.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// From `memory.stat`: what cannot be reclaimed, in MiB, and the pages read back. The guest has no swap unless its
/// owner gave it some, so anonymous and shared memory stay.
#[must_use]
pub fn held_and_refaults(stat: &str) -> (u64, u64) {
    let of = table(stat);
    let get = |name| of.get(name).copied().unwrap_or(0);
    let held = get("anon") + get("shmem") + get("kernel").saturating_sub(get("slab_reclaimable"));
    (held >> 20, get("workingset_refault_anon") + get("workingset_refault_file"))
}

impl Workload {
    /// Finds or makes the group in the cgroup file system mounted at `root`.
    pub fn open(root: &Path) -> io::Result<Self> {
        std::fs::write(root.join("cgroup.subtree_control"), "+memory")?;
        let group = root.join(GROUP);
        match std::fs::create_dir(&group) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        Ok(Self { root: root.to_owned(), group })
    }

    /// Moves what runs in the root group into the workload's. A process that forks while it is moved leaves a child
    /// behind, so this is done again and again; one that is moved takes all its later children along. What the
    /// workload has put in groups of its own is left there.
    pub fn gather(&self) -> io::Result<usize> {
        let here: Vec<u32> =
            read(self.root.join("cgroup.procs"))?.lines().filter_map(|line| line.parse().ok()).collect();
        let parents: Vec<(u32, u32)> =
            here.iter().filter_map(|&pid| Some((pid, parent(&read(format!("/proc/{pid}/stat")).ok()?)?))).collect();
        let services = here
            .iter()
            .copied()
            .filter(|pid| {
                std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe.starts_with("/virtax/services"))
            })
            .collect();
        let outside = outsiders(&parents, &services);
        let mut moved = 0;
        for (pid, _) in parents.iter().filter(|(pid, _)| !outside.contains(pid)) {
            // One that has ended meanwhile is no failure.
            moved += usize::from(std::fs::write(self.group.join("cgroup.procs"), pid.to_string()).is_ok());
        }
        Ok(moved)
    }

    /// What the workload has that cannot be reclaimed, in MiB, and how many pages it has read back after they were:
    /// the sign that it misses what was taken.
    pub fn stat(&self) -> io::Result<(u64, u64)> {
        Ok(held_and_refaults(&read(self.group.join("memory.stat"))?))
    }

    /// How often the brake held it back, and how many of its processes were killed for want of memory.
    pub fn events(&self) -> io::Result<(u64, u64)> {
        let text = read(self.group.join("memory.events"))?;
        let of = table(&text);
        Ok((of.get("high").copied().unwrap_or(0), of.get("oom_kill").copied().unwrap_or(0)))
    }

    pub fn brake(&self, at_mib: Option<u64>) -> io::Result<()> {
        let value = at_mib.map_or_else(|| "max".to_owned(), |mib| (mib << 20).to_string());
        std::fs::write(self.group.join("memory.high"), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_spaces_and_brackets_hides_no_parent() {
        assert_eq!(parent("42 (a (b) c) S 7 42 42 0"), Some(7));
        assert_eq!(parent("nonsense"), None);
    }

    #[test]
    fn the_page_cache_is_not_held() {
        let stat = "anon 104857600\nfile 943718400\nkernel 3145728\nshmem 10485760\nslab_reclaimable 2097152\nworkingset_refault_anon 1\nworkingset_refault_file 41\n";
        assert_eq!(held_and_refaults(stat), (111, 42));
    }

    #[test]
    fn init_the_kernel_and_the_services_stay_outside() {
        // 1 init, 2 kthreadd, 9 a kernel thread, 20 the agent, 21 its child, 30 the workload, 31 its child.
        let parents = [(1, 0), (2, 0), (9, 2), (20, 1), (21, 20), (30, 1), (31, 30)];
        let outside = outsiders(&parents, &HashSet::from([20]));
        assert_eq!(outside, HashSet::from([1, 2, 9, 20, 21]));
    }
}
