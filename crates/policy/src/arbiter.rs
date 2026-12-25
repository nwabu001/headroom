//! Who gets what when a worker cannot give every machine what it asks for.
//!
//! Every machine keeps its floor. What is left is filled like water, by weight: a machine that asks for less than its
//! share gets all it asks for, and what it leaves goes to the others.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub id: String,
    /// It is never given less than this.
    pub floor_mib: u64,
    /// What it would have if there were room for everyone.
    pub wants_mib: u64,
    /// Its part of what is short, against the others'. Zero counts as one.
    pub weight: u32,
}

/// What each machine gets, in the order given. The sum is at most `budget_mib`, unless the floors alone are more.
#[must_use]
pub fn share(budget_mib: u64, asks: &[Ask]) -> Vec<u64> {
    let mut given: Vec<u64> = asks.iter().map(|ask| ask.floor_mib).collect();
    let mut left = budget_mib.saturating_sub(given.iter().sum());
    let mut open: Vec<usize> = (0..asks.len()).filter(|&i| asks[i].wants_mib > given[i]).collect();
    while left > 0 && !open.is_empty() {
        let weights: u64 = open.iter().map(|&i| u64::from(asks[i].weight.max(1))).sum();
        let round = left;
        let mut filled = false;
        open.retain(|&i| {
            let part = round * u64::from(asks[i].weight.max(1)) / weights;
            let lacks = asks[i].wants_mib - given[i];
            if lacks <= part {
                given[i] += lacks;
                left -= lacks;
                filled = true;
                return false;
            }
            true
        });
        if !filled {
            // Nobody left can be filled: each takes its part, and what the division leaves over is less than one MiB each.
            for &i in &open {
                given[i] += round * u64::from(asks[i].weight.max(1)) / weights;
            }
            break;
        }
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(floor_mib: u64, wants_mib: u64, weight: u32) -> Ask {
        Ask { id: String::new(), floor_mib, wants_mib, weight }
    }

    #[test]
    fn with_room_for_everyone_each_gets_what_it_asks_for() {
        assert_eq!(share(8192, &[ask(512, 2048, 1), ask(512, 1024, 1)]), [2048, 1024]);
    }

    #[test]
    fn what_a_small_ask_leaves_goes_to_the_others() {
        assert_eq!(share(4096, &[ask(512, 640, 1), ask(512, 9000, 1), ask(512, 9000, 1)]), [640, 1728, 1728]);
    }

    #[test]
    fn a_heavier_machine_gets_more_of_what_is_short() {
        assert_eq!(share(4096, &[ask(512, 9000, 3), ask(512, 9000, 1)]), [512 + 2304, 512 + 768]);
    }

    #[test]
    fn floors_are_kept_even_beyond_the_budget() {
        assert_eq!(share(500, &[ask(512, 4096, 1), ask(512, 4096, 1)]), [512, 512]);
    }

    /// A small generator, so that the test needs no crate and fails the same way every time.
    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn it_never_gives_more_than_there_is_nor_leaves_room_unused() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..20_000 {
            let asks: Vec<Ask> = (0..next(&mut seed) % 12)
                .map(|_| {
                    let floor = 128 + next(&mut seed) % 1024;
                    ask(floor, floor + next(&mut seed) % 8192, (next(&mut seed) % 5) as u32)
                })
                .collect();
            let floors: u64 = asks.iter().map(|a| a.floor_mib).sum();
            let wants: u64 = asks.iter().map(|a| a.wants_mib).sum();
            let budget = next(&mut seed) % 40_000;
            let given = share(budget, &asks);
            let sum: u64 = given.iter().sum();
            assert!(sum <= budget.max(floors));
            for (ask, given) in asks.iter().zip(&given) {
                assert!((ask.floor_mib..=ask.wants_mib).contains(given));
            }
            if budget >= wants {
                assert_eq!(sum, wants);
            } else if budget >= floors {
                assert!(budget - sum <= asks.len() as u64, "left {} of {budget} unused", budget - sum);
            }
        }
    }
}
