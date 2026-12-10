//! JavaScript embedded in HTML and template hosts (ERB, Slim, Jinja, …).
//!
//! Host files are not scored as markup: script slices are extracted, template
//! holes blanked, then the usual JS/TS clike metrics run with positions
//! remapped back to the host.

mod attrs;
mod blank;
mod extract;
mod filter;
mod host;
#[cfg(test)]
mod tests;

use crate::abc::{AbcOffense, Limits};
use crate::checks::Checks;
use crate::directives::{self, Directives};
use crate::never_used::NeverUsedOffense;
use crate::output::FileResult;
use crate::paths::{Lang, parse_file_lang};
use crate::used_once::UsedOnceOffense;

pub(crate) use host::is_host;

/// Analyse JS/TS embedded in a template host into `r`.
pub(crate) fn analyze(
    r: &mut FileResult,
    path: &std::path::Path,
    src: &[u8],
    only: Option<&str>,
    used_once: bool,
    limits: Limits,
) {
    let checks = Checks::new(only, used_once);
    finish(
        r,
        src,
        &directives::parse(&String::from_utf8_lossy(src)),
        &checks,
        limits,
        score_all(path, src, &checks),
    );
}

fn finish(
    r: &mut FileResult,
    src: &[u8],
    dirs: &Directives,
    checks: &Checks,
    limits: Limits,
    scored: (Vec<AbcOffense>, Vec<UsedOnceOffense>, Vec<NeverUsedOffense>),
) {
    let (all_scores, used, never) = scored;
    r.record_module(src, &all_scores, limits.module);
    if checks.want_abc {
        r.abc = keep_abc(dirs, all_scores, limits.method);
    }
    if checks.want_used {
        r.used_once = used
            .into_iter()
            .filter(|o| !dirs.suppresses_all(o.line))
            .collect();
    }
    if checks.want_never {
        r.never_used = never;
    }
}

fn score_all(
    path: &std::path::Path,
    src: &[u8],
    checks: &Checks,
) -> (Vec<AbcOffense>, Vec<UsedOnceOffense>, Vec<NeverUsedOffense>) {
    let mut all_scores = Vec::new();
    let mut used = Vec::new();
    let mut never = Vec::new();
    for frag in extract::fragments(path, src) {
        score_one(&frag, checks, &mut all_scores, &mut used, &mut never);
    }
    (all_scores, used, never)
}

fn score_one(
    frag: &extract::Fragment,
    checks: &Checks,
    all_scores: &mut Vec<AbcOffense>,
    used: &mut Vec<UsedOnceOffense>,
    never: &mut Vec<NeverUsedOffense>,
) {
    let Some(tree) = parse_file_lang(&frag.code, frag.lang) else {
        return;
    };
    all_scores.extend(
        crate::clike::all_scores(&frag.code, &tree, frag.lang)
            .into_iter()
            .map(|o| remap_abc(frag, o)),
    );
    collect_usage(frag, &tree, checks, used, never);
}

fn collect_usage(
    frag: &extract::Fragment,
    tree: &tree_sitter::Tree,
    checks: &Checks,
    used: &mut Vec<UsedOnceOffense>,
    never: &mut Vec<NeverUsedOffense>,
) {
    if !(checks.want_used || checks.want_never) || !js_family(frag.lang) {
        return;
    }
    let scopes = crate::clike::collect_scopes(&frag.code, tree, frag.lang);
    if checks.want_used {
        used.extend(
            usage_once(frag, &scopes)
                .into_iter()
                .map(|o| remap_used(frag, o)),
        );
    }
    if checks.want_never {
        never.extend(
            usage_never(frag, &scopes)
                .into_iter()
                .map(|o| remap_never(frag, o)),
        );
    }
}

fn js_family(lang: Lang) -> bool {
    matches!(lang, Lang::Js | Lang::Ts | Lang::Tsx)
}

fn usage_once(frag: &extract::Fragment, scopes: &crate::clike::JsScopes) -> Vec<UsedOnceOffense> {
    if frag.report_root {
        crate::clike::used_once_offenses_embed(scopes)
    } else {
        crate::clike::used_once_offenses(scopes, frag.lang)
    }
}

fn usage_never(frag: &extract::Fragment, scopes: &crate::clike::JsScopes) -> Vec<NeverUsedOffense> {
    if frag.report_root {
        crate::clike::never_used_offenses_embed(scopes)
    } else {
        crate::clike::never_used_offenses(scopes, frag.lang)
    }
}

fn keep_abc(dirs: &Directives, all: Vec<AbcOffense>, max: f64) -> Vec<AbcOffense> {
    all.into_iter()
        .filter(|o| o.score > max && !dirs.suppresses_abc(o.line))
        .collect()
}

fn remap_pos(frag: &extract::Fragment, line: usize, column: usize) -> (usize, usize) {
    if line <= 1 {
        (frag.start_line, frag.start_col.saturating_add(column))
    } else {
        (frag.start_line + line - 1, column)
    }
}

fn remap_abc(frag: &extract::Fragment, mut o: AbcOffense) -> AbcOffense {
    let (line, column) = remap_pos(frag, o.line, o.column);
    o.end_line = if o.end_line <= 1 {
        frag.start_line
    } else {
        frag.start_line + o.end_line - 1
    };
    shift_bytes(frag, &mut o);
    o.line = line;
    o.column = column;
    o
}

fn shift_bytes(frag: &extract::Fragment, o: &mut AbcOffense) {
    match frag.start_byte {
        Some(base) => {
            o.start_byte += base;
            o.end_byte += base;
        }
        None => {
            o.start_byte = 0;
            o.end_byte = 0;
        }
    }
}

fn remap_used(frag: &extract::Fragment, mut o: UsedOnceOffense) -> UsedOnceOffense {
    let (line, column) = remap_pos(frag, o.line, o.column);
    o.line = line;
    o.column = column;
    o
}

fn remap_never(frag: &extract::Fragment, mut o: NeverUsedOffense) -> NeverUsedOffense {
    let (line, column) = remap_pos(frag, o.line, o.column);
    o.line = line;
    o.column = column;
    o
}
