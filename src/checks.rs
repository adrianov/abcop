//! Which inspections a scan runs. UsedOnce is opt-in (`--only used-once`);
//! AbcSize and NeverUsed stay on unless `--only` selects something else.

#[derive(Debug)]
pub(crate) struct Checks {
    pub want_abc: bool,
    pub want_used: bool,
    pub want_never: bool,
}

impl Checks {
    pub fn new(only: Option<&str>) -> Self {
        Self {
            want_abc: only.is_none_or(|o| o == "abc"),
            want_used: only == Some("used-once"),
            want_never: only.is_none_or(|o| o == "never-used"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Checks;

    #[test]
    fn used_once_off_unless_only() {
        let def = Checks::new(None);
        assert!(def.want_abc && def.want_never && !def.want_used);
        let used = Checks::new(Some("used-once"));
        assert!(!used.want_abc && used.want_used && !used.want_never);
    }
}
