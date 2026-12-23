//! Edit filter against HEAD.
//!
//! AbcSize is reported only when the working-tree score is strictly
//! higher than the same function in HEAD. NeverUsed (and opt-in UsedOnce) are
//! reported only inside a function whose text changed. Same names pair
//! with the HEAD copy whose body is most similar, so an insert, delete,
//! or reorder cannot shift a later copy onto the wrong baseline. A name
//! missing from HEAD counts as new. No HEAD blob
//! (untracked file, or not a git checkout) keeps the absolute hits.
//! Identical bytes clear all four rules. ModuleAbcSize is reported only
//! when the whole-module score is strictly higher than the same file in
//! HEAD. A file missing from HEAD is held to the ceiling.
//!
//! Pairing uses the unit inventory captured during the file's own
//! analysis (and cached with it). The HEAD inventory is cached by blob
//! id, so a later scan does not parse either side again.

use std::collections::HashMap;
use std::path::Path;

use super::baseline::{Head, head_baseline, load_head};
use super::pair::{pair_base, span_changed};
use crate::abc::Unit;
use crate::output::FileResult;

/// Drop edit-scoped hits when `enabled`: AbcSize and ModuleAbcSize that
/// did not rise, and locals that sit in a function whose text matches HEAD.
pub(super) fn apply(
    enabled: bool,
    path: &Path,
    src: &[u8],
    cache: Option<&crate::cache::Cache>,
    r: &mut FileResult,
) {
    if !enabled || edit_rules_empty(r) {
        return;
    }
    let Some(head) = load_head(path, src) else {
        return;
    };
    let Head::Diff { oid, bytes } = head else {
        r.abc.clear();
        r.used_once.clear();
        r.never_used.clear();
        r.module_abc = None;
        return;
    };
    let base = head_baseline(cache, path, oid, &bytes);
    let current = std::mem::take(&mut r.units);
    let paired = pair_base(src, &bytes, &current, &base.units);
    keep_risen(&current, &paired, r);
    keep_edited_locals(src, &bytes, &current, &paired, r);
    keep_module(&mut r.module_abc, base.module_score);
}

fn edit_rules_empty(r: &FileResult) -> bool {
    r.abc.is_empty() && r.used_once.is_empty() && r.never_used.is_empty() && r.module_abc.is_none()
}

fn keep_module(module_abc: &mut Option<crate::modulesize::ModuleAbc>, head_score: f64) {
    match module_abc.as_mut() {
        Some(m) if m.score > head_score => m.prior = Some(head_score),
        _ => *module_abc = None,
    }
}

fn keep_risen(current: &[Unit], paired: &[Option<&Unit>], r: &mut FileResult) {
    if r.abc.is_empty() {
        return;
    }
    let priors = risen_priors(current, paired);
    r.abc.retain(|o| priors.contains_key(&o.line));
    for o in &mut r.abc {
        o.prior = priors[&o.line];
    }
}

/// Locals outside every function stay. Locals inside a function stay only
/// when that function's text differs from HEAD or the function is new.
fn keep_edited_locals(
    src: &[u8],
    head: &[u8],
    current: &[Unit],
    paired: &[Option<&Unit>],
    r: &mut FileResult,
) {
    if r.used_once.is_empty() && r.never_used.is_empty() {
        return;
    }
    let edited = edited_spans(src, head, current, paired);
    r.used_once.retain(|o| local_kept(o.line, current, &edited));
    r.never_used
        .retain(|o| local_kept(o.line, current, &edited));
}

fn local_kept(line: usize, units: &[Unit], edited: &[(usize, usize)]) -> bool {
    !units.iter().any(|o| line >= o.line && line <= o.end_line)
        || edited
            .iter()
            .any(|&(start, end)| line >= start && line <= end)
}

fn edited_spans(
    src: &[u8],
    head: &[u8],
    current: &[Unit],
    paired: &[Option<&Unit>],
) -> Vec<(usize, usize)> {
    current
        .iter()
        .zip(paired)
        .filter(|(unit, old)| span_changed(src, head, unit, **old))
        .map(|(unit, _)| (unit.line, unit.end_line))
        .collect()
}

/// Start line → HEAD score. `None` means the function is new.
fn risen_priors(current: &[Unit], paired: &[Option<&Unit>]) -> HashMap<usize, Option<f64>> {
    let mut risen = HashMap::new();
    for (unit, old) in current.iter().zip(paired) {
        match old {
            Some(prev) if unit.score > prev.score => {
                risen.insert(unit.line, Some(prev.score));
            }
            None => {
                risen.insert(unit.line, None);
            }
            Some(_) => {}
        }
    }
    risen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abc::Limits;
    use crate::checks::{Check, Checks};
    use crate::modulesize;
    use crate::output::FileResult;

    fn limits(increased: bool) -> Limits {
        Limits {
            method: 17.0,
            module: modulesize::MAX_ABC,
            increased,
        }
    }

    fn method(name: &str, prefix: &str, n: usize) -> String {
        let body: String = (1..=n).map(|i| format!("  {prefix}{i} = {i}\n")).collect();
        format!("def {name}\n{body}end\n")
    }

    fn dense_it(title: &str, n: usize) -> String {
        let body: String = (1..=n).map(|i| format!("    a{i} = {i}\n")).collect();
        format!("  it '{title}' do\n{body}  end\n")
    }

    fn wrapped_it(title: &str, n: usize) -> String {
        let body: String = (1..=n).map(|i| format!("    a{i} = {i}\n")).collect();
        format!("  it '{title}',\n     :flag do\n{body}  end\n")
    }

    fn spec(examples: &str) -> String {
        format!("RSpec.describe 'x' do\n{examples}end\n")
    }

    fn write(dir: &Path, body: &str) {
        std::fs::write(dir.join("a.rb"), body).unwrap();
    }

    fn scan(dir: &Path, increased: bool) -> FileResult {
        scan_checks(dir, increased, Checks::default())
    }

    fn scan_checks(dir: &Path, increased: bool, checks: Checks) -> FileResult {
        analyze(&dir.join("a.rb"), checks, increased, None)
    }

    fn analyze(
        path: &Path,
        checks: Checks,
        increased: bool,
        cache: Option<&crate::cache::Cache>,
    ) -> FileResult {
        super::super::analyze_one(path, checks, limits(increased), None, cache)
    }

    fn cached(path: &Path, cache: &crate::cache::Cache) -> FileResult {
        analyze(path, Checks::default(), true, Some(cache))
    }

    /// Units from a used-once-only walk, before the edit filter takes them.
    fn units_of(name: &str, src: &str) -> Vec<Unit> {
        let path = Path::new(name);
        let mut r = super::super::blank_with(path);
        assert!(super::super::analyze_src_into(
            &mut r,
            path,
            src.as_bytes(),
            Checks::only(Check::UsedOnce),
            limits(true),
        ));
        assert!(r.abc.is_empty());
        r.units
    }

    fn commit_ruby(tag: &str, body: &str) -> std::path::PathBuf {
        let dir = crate::test_repo::temp_dir(tag);
        crate::test_repo::seed_repo_with_base_commit(&dir);
        write(&dir, body);
        crate::test_repo::commit_all(&dir, "base");
        dir
    }

    fn repo_with_legacy(tag: &str) -> std::path::PathBuf {
        commit_ruby(tag, &method("legacy", "a", 20))
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn same_name_consumes_baseline_in_order() {
        let dir = crate::test_repo::temp_dir("abc_order");
        crate::test_repo::seed_repo_with_base_commit(&dir);
        write(
            &dir,
            &format!(
                "{}{}{}",
                method("foo", "a", 1),
                method("foo", "b", 20),
                method("bar", "c", 20)
            ),
        );
        crate::test_repo::commit_all(&dir, "base");
        write(
            &dir,
            &format!(
                "{}{}{}{}",
                method("foo", "a", 3),
                method("foo", "b", 20),
                method("bar", "c", 20),
                method("baz", "d", 20)
            ),
        );
        let hit = scan(&dir, true);
        let names: Vec<_> = hit.abc.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, vec!["baz"]);
        cleanup(&dir);
    }

    #[test]
    fn under_ceiling_sibling_does_not_steal_a_later_slot() {
        let dir = crate::test_repo::temp_dir("abc_slot");
        crate::test_repo::seed_repo_with_base_commit(&dir);
        write(
            &dir,
            &format!("{}{}", method("foo", "a", 1), method("foo", "b", 20)),
        );
        crate::test_repo::commit_all(&dir, "base");
        write(
            &dir,
            &format!("{}{}", method("foo", "a", 3), method("foo", "b", 20)),
        );
        assert!(scan(&dir, true).abc.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn inserted_example_does_not_shift_later_baselines() {
        let first = dense_it("first", 20);
        let second = dense_it("second", 25);
        let dir = commit_ruby("abc_insert_it", &spec(&format!("{first}{second}")));
        write(
            &dir,
            &spec(&format!("{first}{}{second}", dense_it("new", 22))),
        );
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 1, "only the new example is a rise");
        assert!(hit.abc[0].prior.is_none());
        cleanup(&dir);
    }

    #[test]
    fn edited_example_still_rises_after_an_insert() {
        let first = dense_it("first", 20);
        let second = dense_it("second", 25);
        let dir = commit_ruby("abc_insert_edit", &spec(&format!("{first}{second}")));
        write(
            &dir,
            &spec(&format!(
                "{first}{}{}",
                dense_it("new", 22),
                dense_it("second", 26)
            )),
        );
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 2);
        assert!(hit.abc.iter().any(|o| o.prior.is_none()));
        assert!(hit.abc.iter().any(|o| o.prior.is_some()));
        cleanup(&dir);
    }

    #[test]
    fn replaced_example_is_new_not_paired_with_the_deleted_one() {
        let first = dense_it("first", 20);
        let second = dense_it("second", 20);
        let dir = commit_ruby("abc_replace_it", &spec(&format!("{first}{second}")));
        write(&dir, &spec(&format!("{first}{}", dense_it("new", 25))));
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 1);
        assert!(hit.abc[0].prior.is_none());
        cleanup(&dir);
    }

    #[test]
    fn replaced_wrapped_example_is_new() {
        let first = wrapped_it("first", 20);
        let second = wrapped_it("second", 20);
        let dir = commit_ruby("abc_replace_wrap", &spec(&format!("{first}{second}")));
        write(&dir, &spec(&format!("{first}{}", wrapped_it("new", 25))));
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 1);
        assert!(hit.abc[0].prior.is_none());
        cleanup(&dir);
    }

    #[test]
    fn rewritten_unique_method_still_uses_the_head_baseline() {
        let dir = repo_with_legacy("abc_rewrite");
        write(&dir, &method("legacy", "b", 21));
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 1);
        assert!(hit.abc[0].prior.is_some());
        cleanup(&dir);
    }

    #[test]
    fn deleted_example_does_not_shift_later_baselines() {
        let first = dense_it("first", 20);
        let second = dense_it("second", 25);
        let dir = commit_ruby("abc_delete_it", &spec(&format!("{first}{second}")));
        write(&dir, &spec(&second));
        assert!(scan(&dir, true).abc.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn reordered_examples_keep_their_own_baselines() {
        let first = dense_it("first", 20);
        let second = dense_it("second", 25);
        let dir = commit_ruby("abc_reorder_it", &spec(&format!("{first}{second}")));
        write(&dir, &spec(&format!("{second}{first}")));
        assert!(scan(&dir, true).abc.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn inserted_copy_does_not_shift_later_method_baseline() {
        let dir = crate::test_repo::temp_dir("abc_insert_foo");
        crate::test_repo::seed_repo_with_base_commit(&dir);
        write(
            &dir,
            &format!("{}{}", method("foo", "a", 1), method("foo", "b", 20)),
        );
        crate::test_repo::commit_all(&dir, "two foos");
        write(
            &dir,
            &format!(
                "{}{}{}",
                method("foo", "a", 1),
                method("foo", "c", 22),
                method("foo", "b", 20)
            ),
        );
        let hit = scan(&dir, true);
        assert_eq!(hit.abc.len(), 1);
        assert!(hit.abc[0].prior.is_none());
        cleanup(&dir);
    }

    #[test]
    fn inserted_example_leaves_untouched_locals_quiet() {
        let first = "  it 'first' do\n    stale = 1\n  end\n";
        let second = "  it 'second' do\n    kept = 1\n  end\n";
        let added = "  it 'new' do\n    fresh = 1\n  end\n";
        let dir = commit_ruby("abc_insert_locals", &spec(&format!("{first}{second}")));
        write(&dir, &spec(&format!("{first}{added}{second}")));
        let hit = scan(&dir, true);
        assert!(hit.never_used.iter().any(|o| o.name == "fresh"));
        assert!(hit.never_used.iter().all(|o| o.name != "stale"));
        assert!(hit.never_used.iter().all(|o| o.name != "kept"));
        cleanup(&dir);
    }

    #[test]
    fn committed_over_ceiling_stays_quiet() {
        let dir = repo_with_legacy("abc_quiet");
        assert!(
            scan(&dir, true).abc.is_empty(),
            "committed legacy stays quiet"
        );
        assert_eq!(scan(&dir, false).abc.len(), 1, "absolute still flags it");
        cleanup(&dir);
    }

    #[test]
    fn edit_that_keeps_the_score_stays_quiet() {
        let dir = repo_with_legacy("abc_same");
        write(&dir, &method("legacy", "a", 20).replace("a1 = 1", "a1 = 2"));
        assert!(scan(&dir, true).abc.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn score_rise_records_the_head_score() {
        let dir = repo_with_legacy("abc_rose");
        write(&dir, &method("legacy", "a", 21));
        let rose = scan(&dir, true);
        assert_eq!(rose.abc.len(), 1);
        assert_eq!(rose.abc[0].name, "legacy");
        assert!(rose.abc[0].prior.is_some_and(|was| rose.abc[0].score > was));
        cleanup(&dir);
    }

    #[test]
    fn lower_score_stays_quiet_while_still_over_ceiling() {
        let dir = repo_with_legacy("abc_down");
        write(&dir, &method("legacy", "a", 18));
        assert!(scan(&dir, true).abc.is_empty());
        assert!(scan(&dir, false).abc.iter().any(|o| o.score > 17.0));
        cleanup(&dir);
    }

    #[test]
    fn new_over_ceiling_method_reports() {
        let dir = repo_with_legacy("abc_new");
        write(
            &dir,
            &format!("{}{}", method("legacy", "a", 20), method("fresh", "b", 20)),
        );
        assert_eq!(
            scan(&dir, true)
                .abc
                .iter()
                .map(|o| o.name.as_str())
                .collect::<Vec<_>>(),
            vec!["fresh"]
        );
        cleanup(&dir);
    }

    #[test]
    fn used_once_stays_quiet_by_default() {
        let dir = repo_with_legacy("abc_used_off");
        write(
            &dir,
            &format!(
                "{}def extra\n  tmp = 1\n  tmp\nend\n",
                method("legacy", "a", 20)
            ),
        );
        let hit = scan(&dir, true);
        assert!(hit.abc.is_empty());
        assert!(hit.used_once.is_empty());
        cleanup(&dir);
    }

    #[test]
    fn used_once_flag_is_additive_with_defaults() {
        let dir = repo_with_legacy("abc_used");
        write(
            &dir,
            &format!(
                "{}def extra\n  tmp = 1\n  tmp\nend\n",
                method("legacy", "a", 20)
            ),
        );
        let hit = scan_checks(&dir, true, Checks::with(Check::UsedOnce));
        assert!(hit.abc.is_empty());
        assert!(hit.used_once.iter().any(|o| o.name == "tmp"));
        cleanup(&dir);
    }

    #[test]
    fn locals_in_an_untouched_function_stay_quiet() {
        let dir = commit_ruby(
            "abc_locals",
            "def legacy\n  stale = 1\n  tmp = 1\n  tmp\nend\ndef other\n  n = 1\nend\n",
        );
        write(
            &dir,
            "def legacy\n  stale = 1\n  tmp = 1\n  tmp\nend\ndef other\n  n = 1\n  m = 2\nend\n",
        );
        let hit = scan(&dir, true);
        assert!(hit.never_used.iter().all(|o| o.name != "stale"));
        assert!(hit.never_used.iter().any(|o| o.name == "m"));
        let absolute = scan(&dir, false);
        assert!(absolute.never_used.iter().any(|o| o.name == "stale"));
        let used = scan_checks(&dir, false, Checks::with(Check::UsedOnce));
        assert!(used.used_once.iter().any(|o| o.name == "tmp"));
        let used_increased = scan_checks(&dir, true, Checks::with(Check::UsedOnce));
        assert!(used_increased.used_once.iter().all(|o| o.name != "tmp"));
        cleanup(&dir);
    }

    #[test]
    fn disabled_legacy_method_locals_stay_quiet() {
        let dir = commit_ruby(
            "abc_disable",
            "def legacy # rubocop:disable Metrics/AbcSize\n  stale = 1\nend\ndef other\n  n = 1\nend\n",
        );
        write(
            &dir,
            "def legacy # rubocop:disable Metrics/AbcSize\n  stale = 1\nend\ndef other\n  n = 1\n  m = 2\nend\n",
        );
        let hit = scan(&dir, true);
        assert!(hit.never_used.iter().all(|o| o.name != "stale"));
        assert!(hit.never_used.iter().any(|o| o.name == "m"));
        cleanup(&dir);
    }

    #[test]
    fn used_once_only_skips_untouched_functions() {
        let dir = commit_ruby(
            "abc_only_used",
            "def legacy\n  tmp = 1\n  tmp\nend\ndef other\n  n = 1\nend\n",
        );
        write(
            &dir,
            "def legacy\n  tmp = 1\n  tmp\nend\ndef other\n  n = 1\n  k = 2\n  k\nend\n",
        );
        let hit = analyze(&dir.join("a.rb"), Checks::only(Check::UsedOnce), true, None);
        assert!(hit.used_once.iter().all(|o| o.name != "tmp"));
        assert!(hit.used_once.iter().any(|o| o.name == "k"));
        cleanup(&dir);
    }

    #[test]
    fn used_once_only_records_units() {
        let ruby = units_of("a.rb", "def legacy\n  tmp = 1\n  tmp\nend\n");
        assert!(ruby.iter().any(|u| u.name == "legacy"));
        let host = units_of(
            "page.html",
            "<script>\nfunction boot() {\n  const k = 1;\n  k;\n}\n</script>\n",
        );
        assert!(host.iter().any(|u| u.name == "boot"));
    }

    #[test]
    fn untracked_over_ceiling_method_reports() {
        let dir = repo_with_legacy("abc_untracked");
        let added = dir.join("b.rb");
        std::fs::write(&added, method("added", "c", 20)).unwrap();
        let hit = analyze(&added, Checks::only(Check::Abc), true, None);
        assert_eq!(hit.abc.len(), 1);
        assert_eq!(hit.abc[0].name, "added");
        cleanup(&dir);
    }

    #[test]
    fn redefined_name_compares_each_copy() {
        let dir = crate::test_repo::temp_dir("abc_redef");
        crate::test_repo::seed_repo_with_base_commit(&dir);
        write(
            &dir,
            &format!("{}{}", method("foo", "a", 1), method("foo", "b", 20)),
        );
        crate::test_repo::commit_all(&dir, "two foos");
        write(
            &dir,
            &format!("{}{}", method("foo", "a", 3), method("foo", "b", 20)),
        );
        assert!(
            scan(&dir, true).abc.is_empty(),
            "the untouched copy must not inherit the small copy's baseline"
        );
        cleanup(&dir);
    }

    #[test]
    fn cached_scan_keeps_the_rise() {
        let dir = repo_with_legacy("abc_cache");
        write(&dir, &method("legacy", "a", 21));
        let cache = crate::cache::Cache::open_at(&dir.join(".abcop-cache")).unwrap();
        let path = dir.join("a.rb");
        cached(&path, &cache);
        let hit = cached(&path, &cache);
        assert_eq!(hit.abc.len(), 1);
        assert!(hit.abc[0].prior.is_some());
        cleanup(&dir);
    }

    #[test]
    fn committed_over_ceiling_module_stays_quiet() {
        let dir = commit_ruby("mod_quiet", &method("legacy", "a", 121));
        assert!(scan(&dir, true).module_abc.is_none());
        assert!(scan(&dir, false).module_abc.is_some());
        cleanup(&dir);
    }

    #[test]
    fn module_edit_that_keeps_the_score_stays_quiet() {
        let dir = commit_ruby("mod_same", &method("legacy", "a", 121));
        write(
            &dir,
            &method("legacy", "a", 121).replace("a1 = 1", "a1 = 2"),
        );
        assert!(scan(&dir, true).module_abc.is_none());
        cleanup(&dir);
    }

    #[test]
    fn module_score_rise_records_the_head_score() {
        let dir = commit_ruby("mod_rose", &method("legacy", "a", 121));
        write(&dir, &method("legacy", "a", 122));
        let rose = scan(&dir, true).module_abc.expect("rise");
        assert_eq!(rose.prior, Some(121.0));
        assert!(rose.score > 121.0);
        cleanup(&dir);
    }

    #[test]
    fn lower_module_score_stays_quiet_while_still_over_ceiling() {
        let dir = commit_ruby("mod_down", &method("legacy", "a", 140));
        write(&dir, &method("legacy", "a", 121));
        assert!(scan(&dir, true).module_abc.is_none());
        assert!(scan(&dir, false).module_abc.is_some());
        cleanup(&dir);
    }

    #[test]
    fn growth_under_the_module_ceiling_stays_quiet() {
        let dir = commit_ruby("mod_under", &method("legacy", "a", 40));
        write(&dir, &method("legacy", "a", 80));
        assert!(scan(&dir, true).module_abc.is_none());
        cleanup(&dir);
    }

    #[test]
    fn module_crossing_the_ceiling_reports_the_head_score() {
        let dir = commit_ruby("mod_cross", &method("legacy", "a", 100));
        write(&dir, &method("legacy", "a", 121));
        let hit = scan(&dir, true).module_abc.expect("crossed");
        assert_eq!(hit.prior, Some(100.0));
        cleanup(&dir);
    }

    #[test]
    fn new_over_ceiling_module_reports_without_a_prior() {
        let dir = repo_with_legacy("mod_new");
        let added = dir.join("b.rb");
        std::fs::write(&added, method("added", "c", 121)).unwrap();
        let module = analyze(&added, Checks::default(), true, None)
            .module_abc
            .expect("new module");
        assert!(module.prior.is_none());
        assert!(module.score > modulesize::MAX_ABC);
        cleanup(&dir);
    }

    #[test]
    fn without_abc_drops_method_and_module_abc() {
        let dir = commit_ruby("mod_no_abc", &method("legacy", "a", 121));
        write(&dir, &method("legacy", "a", 122));
        let hit = scan_checks(&dir, false, Checks::from_cli(&[], &[], &[Check::Abc]));
        assert!(hit.abc.is_empty());
        assert!(hit.module_abc.is_none());
        cleanup(&dir);
    }

    #[test]
    fn cached_module_scan_keeps_the_head_score() {
        let dir = commit_ruby("mod_cache", &method("legacy", "a", 121));
        write(&dir, &method("legacy", "a", 122));
        let cache = crate::cache::Cache::open_at(&dir.join(".abcop-cache")).unwrap();
        let path = dir.join("a.rb");
        cached(&path, &cache);
        let hit = cached(&path, &cache);
        assert_eq!(hit.module_abc.and_then(|m| m.prior), Some(121.0));
        cleanup(&dir);
    }
}
