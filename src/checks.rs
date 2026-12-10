//! Which inspections a scan runs — one owned selection built at the CLI
//! or MCP boundary and passed through analysis and the cache key.
//!
//! Default: AbcSize + NeverUsed. Adjust with `--with`, `--without`, or
//! replace outright with `--only`.

use clap::ValueEnum;

/// Individual selectable check names accepted by `--only`, `--with`, `--without`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Check {
    Abc,
    UsedOnce,
    NeverUsed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Checks {
    pub want_abc: bool,
    pub want_used: bool,
    pub want_never: bool,
}

impl Default for Checks {
    fn default() -> Self {
        Self {
            want_abc: true,
            want_used: false,
            want_never: true,
        }
    }
}

impl Checks {
    /// Build from CLI flags. Non-empty `only` replaces the defaults; otherwise
    /// start from defaults, add `with`, then subtract `without`.
    pub fn from_cli(only: &[Check], with: &[Check], without: &[Check]) -> Self {
        if !only.is_empty() {
            return Self::none().apply(only, true);
        }
        Self::default().apply(with, true).apply(without, false)
    }

    /// Exclusive single-check selection.
    pub fn only(check: Check) -> Self {
        Self::none().apply(&[check], true)
    }

    /// Default selection plus one extra check (e.g. `Check::UsedOnce`).
    #[cfg(test)]
    pub fn with(check: Check) -> Self {
        Self::default().apply(&[check], true)
    }

    fn none() -> Self {
        Self {
            want_abc: false,
            want_used: false,
            want_never: false,
        }
    }

    fn apply(mut self, list: &[Check], on: bool) -> Self {
        for &c in list {
            match c {
                Check::Abc => self.want_abc = on,
                Check::UsedOnce => self.want_used = on,
                Check::NeverUsed => self.want_never = on,
            }
        }
        self
    }

    /// Bijective cache fingerprint for this selection — same value analysis uses.
    pub fn cache_tag(self) -> &'static str {
        match (self.want_abc, self.want_used, self.want_never) {
            (true, false, true) => "a-n",
            (true, true, true) => "aun",
            (true, false, false) => "a--",
            (false, true, false) => "-u-",
            (false, false, true) => "--n",
            (true, true, false) => "au-",
            (false, true, true) => "-un",
            (false, false, false) => "---",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Check, Checks};

    #[test]
    fn default_runs_abc_and_never_used_only() {
        let c = Checks::from_cli(&[], &[], &[]);
        assert_eq!(c, Checks::default());
        assert!(c.want_abc && !c.want_used && c.want_never);
    }

    #[test]
    fn with_and_without_compose_over_defaults() {
        let added = Checks::from_cli(&[], &[Check::UsedOnce], &[]);
        assert!(added.want_abc && added.want_used && added.want_never);

        let dropped = Checks::from_cli(&[], &[], &[Check::NeverUsed]);
        assert!(dropped.want_abc && !dropped.want_used && !dropped.want_never);

        let both = Checks::from_cli(&[], &[Check::UsedOnce], &[Check::NeverUsed]);
        assert!(both.want_abc && both.want_used && !both.want_never);

        let without_wins = Checks::from_cli(&[], &[Check::UsedOnce], &[Check::UsedOnce]);
        assert!(!without_wins.want_used);
    }

    #[test]
    fn only_replaces_defaults_and_supports_lists() {
        let single = Checks::from_cli(&[Check::UsedOnce], &[], &[]);
        assert!(!single.want_abc && single.want_used && !single.want_never);

        let pair = Checks::from_cli(&[Check::Abc, Check::UsedOnce], &[], &[]);
        assert!(pair.want_abc && pair.want_used && !pair.want_never);
    }

    #[test]
    fn cache_tags_are_unique_across_all_combinations() {
        let mut seen = HashSet::new();
        for a in [false, true] {
            for u in [false, true] {
                for n in [false, true] {
                    let c = Checks {
                        want_abc: a,
                        want_used: u,
                        want_never: n,
                    };
                    assert!(seen.insert(c.cache_tag()));
                }
            }
        }
        assert_eq!(seen.len(), 8);
    }
}
