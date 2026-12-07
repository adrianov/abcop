//! Per-file analysis pipeline: scope resolution feeding the backend
//! dispatch (`backends`), cache round-trip, changeset narrowing
//! (`narrow`), and the HEAD edit filter (`increased`).

use crate::abc::Limits;
use crate::cache;
use crate::git_changes;
use crate::paths::{Lang, is_code_path, lang_for, parse_file_lang};
use crate::srcbuf::{SrcBuf, load_src};
mod backends;
mod baseline;
mod increased;
mod narrow;
mod non_clike;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fs;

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
            want_used: only.is_none_or(|o| o == "used-once"),
            want_never: only.is_none_or(|o| o == "never-used"),
        }
    }
}

fn blank_with(path: &std::path::Path) -> crate::output::FileResult {
    crate::output::FileResult {
        path: path.display().to_string(),
        abc: Vec::new(),
        used_once: Vec::new(),
        never_used: Vec::new(),
        module_abc: None,
        module_score: 0.0,
        units: Vec::new(),
    }
}

fn reparsed<'a>(src_bytes: &'a [u8], lang: Lang) -> Option<crate::model::FileModel<'a>> {
    let tree = parse_file_lang(src_bytes, lang)?;
    Some(crate::model::build(src_bytes, tree))
}

pub(crate) fn analyze_one(
    path: &std::path::Path,
    only: Option<&str>,
    limits: Limits,
    changeset: Option<&git_changes::Changeset>,
    cache: Option<&cache::Cache>,
) -> crate::output::FileResult {
    // Explicit CLI/MCP paths bypass the walker filter; still refuse unknown
    // extensions so random markup is not mis-scored as Ruby — and never cache
    // them. HTML/template hosts are code paths via `embed`.
    if !is_code_path(path) {
        return blank_with(path);
    }
    let Some((mut r, src_buf)) = loaded_result(path) else {
        return blank_with(path);
    };
    // Cache stores raw per-file results; scope narrowing is per-run and
    // must also apply when the analysis itself comes from the cache.
    let hit = cache.and_then(|c| cache_hit(c, path, &src_buf, only, limits));
    if let Some(mut hit) = hit {
        apply_scope(changeset, limits, path, &src_buf, cache, &mut hit);
        return hit;
    }

    if !analyze_src_into(&mut r, path, &src_buf, only, limits) {
        return r;
    }
    store_result(cache, path, &src_buf, only, limits, &r);
    apply_scope(changeset, limits, path, &src_buf, cache, &mut r);
    r
}

/// Narrow to the changeset (or drop ModuleAbcSize on test trees when
/// unscoped), then apply the HEAD edit filter. Shared by `analyze_one`
/// and MCP inline `analyze_src`.
fn apply_scope(
    changeset: Option<&git_changes::Changeset>,
    limits: Limits,
    path: &std::path::Path,
    src: &[u8],
    cache: Option<&cache::Cache>,
    r: &mut crate::output::FileResult,
) {
    narrow::apply(changeset, r);
    increased::apply(limits.increased, path, src, cache, r);
}

/// Analyse in-memory source (MCP inline `source_code`); `path` selects language.
pub(crate) fn analyze_src(
    path: &std::path::Path,
    src: &[u8],
    only: Option<&str>,
    limits: Limits,
) -> crate::output::FileResult {
    let mut r = blank_with(path);
    // Path is a language hint: refuse unknown extensions, but keep
    // extensionless probes (they fall through to Ruby via `lang_for`).
    // HTML/template hosts are analysed via `embed`.
    if path.extension().is_some() && !is_code_path(path) {
        return r;
    }
    let _ = analyze_src_into(&mut r, path, src, only, limits);
    apply_scope(None, limits, path, src, None, &mut r);
    r
}

/// Run backends into `r`. False when the tree is unusable (e.g. Ruby reparse).
/// Every `only` mode records `r.units`; the filter skips a rule's offenses, not the spans.
fn analyze_src_into(
    r: &mut crate::output::FileResult,
    path: &std::path::Path,
    src: &[u8],
    only: Option<&str>,
    limits: Limits,
) -> bool {
    if crate::embed::is_host(path) {
        crate::embed::analyze(r, path, src, only, limits);
        return true;
    }
    let file_lang = lang_for(path);
    let Some(tree) = parse_file_lang(src, file_lang) else {
        return true;
    };
    let checks = Checks::new(only);
    if file_lang.is_clike() {
        backends::clike_arm(r, file_lang, src, &tree, &checks, limits);
        true
    } else {
        backends::non_clike_arm(r, file_lang, src, tree, &checks, limits)
    }
}

/// Blank result plus source bytes; None when the file cannot be read.
fn loaded_result(path: &std::path::Path) -> Option<(crate::output::FileResult, SrcBuf)> {
    let r = blank_with(path);
    let src_buf = load_src(path).ok()?;
    Some((r, src_buf))
}

/// Cached FileResult rebuilt from the store; None on a miss.
fn cache_hit(
    cache: &cache::Cache,
    path: &std::path::Path,
    src: &[u8],
    only: Option<&str>,
    limits: Limits,
) -> Option<crate::output::FileResult> {
    let hit = cache.get(&cache.file_key(path, src, only, limits))?;
    Some(crate::output::FileResult {
        path: path.display().to_string(),
        abc: hit.abc,
        used_once: hit.used_once,
        never_used: hit.never_used,
        module_abc: hit.module_abc,
        module_score: hit.module_score,
        units: hit.units,
    })
}

fn store_result(
    cache: Option<&cache::Cache>,
    path: &std::path::Path,
    src: &[u8],
    only: Option<&str>,
    limits: Limits,
    r: &crate::output::FileResult,
) {
    if let Some(cache) = cache {
        cache.store(
            &cache.file_key(path, src, only, limits),
            &cache::CachedDiags {
                abc: r.abc.clone(),
                used_once: r.used_once.clone(),
                never_used: r.never_used.clone(),
                module_abc: r.module_abc.clone(),
                units: r.units.clone(),
                module_score: r.module_score,
            },
        );
    }
}
