//! What the cluster's operator and each machine's owner may say.
//!
//! The operator's is the host service's `config` in `cluster.toml`; the owner's is the guest service's config for that
//! machine: `vx machine create … --service headroom --config 'headroom={"max":"4G"}'`.

use headroom_policy::sizing::Bounds;
use serde::{Deserialize, Deserializer};

/// The guest service's name in `cluster.toml`.
pub const SERVICE: &str = "headroom";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Operator {
    /// Memory all machines of a worker may have together. Three quarters of the worker's when not given.
    #[serde(deserialize_with = "size")]
    pub budget: Option<u64>,
    /// Seconds a machine has to need less before it is asked to give memory back.
    pub shrink_after: u64,
    /// Off, the workload is never held back: resizes alone. For measuring what the brake does.
    pub brake: bool,
}

impl Default for Operator {
    fn default() -> Self {
        Self { budget: None, shrink_after: 30, brake: true }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Owner {
    #[serde(deserialize_with = "size")]
    pub min: Option<u64>,
    #[serde(deserialize_with = "size")]
    pub max: Option<u64>,
    pub min_cpus: Option<u32>,
    pub max_cpus: Option<u32>,
    /// Its part of what is short, against the others'.
    pub weight: Option<u32>,
}

impl Owner {
    /// The bounds of a machine that started with `base_mib` and that virtax lets grow to `most`.
    #[must_use]
    pub fn bounds(&self, base_mib: u64, most_mib: u64, most_cpus: u32) -> Bounds {
        let max_mib = self.max.unwrap_or(most_mib).min(most_mib).max(base_mib);
        let max_cpus = self.max_cpus.unwrap_or(most_cpus).clamp(1, most_cpus.max(1));
        Bounds {
            base_mib,
            min_mib: self.min.unwrap_or(base_mib).clamp(base_mib, max_mib),
            max_mib,
            min_cpus: self.min_cpus.unwrap_or(1).clamp(1, max_cpus),
            max_cpus,
        }
    }
}

/// No config, an empty one and `null` are all the defaults.
pub fn parse<T: Default + for<'a> Deserialize<'a>>(json: Option<&str>) -> Result<T, serde_json::Error> {
    match json.map(str::trim) {
        None | Some("" | "null") => Ok(T::default()),
        Some(json) => serde_json::from_str(json),
    }
}

/// `"512M"`, `"3G"`, or a number of MiB.
fn size<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Said {
        Mib(u64),
        Text(String),
    }
    let text = match Option::<Said>::deserialize(from)? {
        None => return Ok(None),
        Some(Said::Mib(mib)) => return Ok(Some(mib)),
        Some(Said::Text(text)) => text,
    };
    mib(&text).map(Some).ok_or_else(|| serde::de::Error::custom(format!("{text:?} is no size such as 512M or 3G")))
}

fn mib(text: &str) -> Option<u64> {
    let text = text.trim().trim_end_matches('B').trim_end_matches('i');
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit())?);
    let times = match unit {
        "M" => 1,
        "G" => 1024,
        "T" => 1024 * 1024,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(times)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_as_vx_writes_them() {
        assert_eq!(["512M", "3G", "3GiB", "1T"].map(mib), [Some(512), Some(3072), Some(3072), Some(1 << 20)]);
        assert_eq!(["", "G", "3", "3K", "-1G"].map(mib), [None; 5]);
    }

    #[test]
    fn nothing_said_is_the_defaults() {
        assert!(parse::<Operator>(Some("null")).unwrap().brake);
        assert_eq!(parse::<Owner>(None).unwrap().bounds(512, 4096, 2).max_mib, 4096);
    }

    #[test]
    fn a_word_it_does_not_know_is_refused_and_not_passed_over() {
        assert!(parse::<Owner>(Some(r#"{"maximum":"4G"}"#)).is_err());
        assert!(parse::<Operator>(Some(r#"{"budget":"lots"}"#)).is_err());
    }

    #[test]
    fn an_owner_cannot_leave_what_virtax_allows() {
        let owner: Owner = parse(Some(r#"{"min":"64M","max":"64G","max_cpus":99,"min_cpus":0}"#)).unwrap();
        let bounds = owner.bounds(512, 4096, 2);
        assert_eq!((bounds.min_mib, bounds.max_mib, bounds.min_cpus, bounds.max_cpus), (512, 4096, 1, 2));
    }
}
