//! Which inspections a scan runs.
//!
//! Default: AbcSize + NeverUsed. UsedOnce is opt-in via `--used-once`
//! (additive) or `--only used-once` (exclusive).

#[derive(Debug)]
pub(crate) struct Checks {
    pub want_abc: bool,
    pub want_used: bool,
    pub want_never: bool,
}

impl Checks {
    /// `only` is exclusive (`--only`); `used_once` is additive (`--used-once`)
    /// and applies only when `only` is unset.
    pub fn new(only: Option<&str>, used_once: bool) -> Self {
        Self {
            want_abc: only.is_none_or(|o| o == "abc"),
            want_used: match only {
                Some("used-once") => true,
                Some(_) => false,
                None => used_once,
            },
            want_never: only.is_none_or(|o| o == "never-used"),
        }
    }

    /// Cache fingerprint for the selected check set.
    pub fn cache_tag(&self) -> &'static str {
        match (self.want_abc, self.want_used, self.want_never) {
            (true, false, true) => "",
            (true, true, true) => "+used-once",
            (true, false, false) => "abc",
            (false, true, false) => "used-once",
            (false, false, true) => "never-used",
            _ => "custom",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Checks;

    #[test]
    fn used_once_off_by_default() {
        let def = Checks::new(None, false);
        assert!(def.want_abc && def.want_never && !def.want_used);
        assert_eq!(def.cache_tag(), "");
    }

    #[test]
    fn used_once_flag_is_additive() {
        let on = Checks::new(None, true);
        assert!(on.want_abc && on.want_used && on.want_never);
        assert_eq!(on.cache_tag(), "+used-once");
    }

    #[test]
    fn only_used_once_is_exclusive() {
        let used = Checks::new(Some("used-once"), false);
        assert!(!used.want_abc && used.want_used && !used.want_never);
        let ignored_flag = Checks::new(Some("abc"), true);
        assert!(ignored_flag.want_abc && !ignored_flag.want_used);
    }
}
