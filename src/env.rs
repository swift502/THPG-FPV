//! The `THPG_*` environment variables (listed in AGENTS.md), read one way everywhere. A value that doesn't parse
//! counts as unset. `paths` and `fpv` read the ones that are paths.

use std::str::FromStr;

pub fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

/// A switch: on when set to anything but 0.
pub fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !matches!(v.trim(), "" | "0"))
}

pub fn parse<T: FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Exactly `N` comma-separated numbers.
pub fn numbers<const N: usize>(name: &str) -> Option<[f32; N]> {
    let text = std::env::var(name).ok()?;
    let values: Option<Vec<f32>> = text.split(',').map(|v| v.trim().parse().ok()).collect();
    values?.try_into().ok()
}
