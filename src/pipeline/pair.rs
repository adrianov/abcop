//! Pair working-tree units with HEAD units of the same name.
//!
//! Copies pair with the most similar unused HEAD body, so an insert,
//! delete, or reorder cannot shift a later copy onto the wrong baseline.
//! A repeated name pairs only when the bodies still resemble each other;
//! otherwise the current copy is new. A unique name still pairs after a
//! rewrite. Closer copies win ties.

use crate::abc::Unit;

/// HEAD unit for each current unit.
pub(super) fn pair_base<'a>(
    src: &[u8],
    head: &[u8],
    current: &[Unit],
    base: &'a [Unit],
) -> Vec<Option<&'a Unit>> {
    let cur_bodies: Vec<Vec<u8>> = current.iter().map(|u| unit_bytes(src, u)).collect();
    let base_bodies: Vec<Vec<u8>> = base.iter().map(|u| unit_bytes(head, u)).collect();
    assign_pairs(
        current,
        base,
        &cur_bodies,
        &base_bodies,
        ranked_pairs(current, base, &cur_bodies, &base_bodies),
    )
}

fn ranked_pairs(
    current: &[Unit],
    base: &[Unit],
    cur_bodies: &[Vec<u8>],
    base_bodies: &[Vec<u8>],
) -> Vec<(usize, std::cmp::Reverse<usize>, usize, usize)> {
    let mut cands = Vec::new();
    for (i, unit) in current.iter().enumerate() {
        push_name_pairs(&mut cands, unit, i, base, &cur_bodies[i], base_bodies);
    }
    cands.sort_by(|a, b| b.cmp(a));
    cands
}

fn push_name_pairs(
    cands: &mut Vec<(usize, std::cmp::Reverse<usize>, usize, usize)>,
    unit: &Unit,
    i: usize,
    base: &[Unit],
    body: &[u8],
    base_bodies: &[Vec<u8>],
) {
    for (j, old) in base.iter().enumerate() {
        if unit.name == old.name {
            cands.push((
                body_similarity(body, &base_bodies[j]),
                std::cmp::Reverse(i.abs_diff(j)),
                i,
                j,
            ));
        }
    }
}

fn assign_pairs<'a>(
    current: &[Unit],
    base: &'a [Unit],
    cur_bodies: &[Vec<u8>],
    base_bodies: &[Vec<u8>],
    cands: Vec<(usize, std::cmp::Reverse<usize>, usize, usize)>,
) -> Vec<Option<&'a Unit>> {
    let mut paired = vec![None; current.len()];
    let mut used = vec![false; base.len()];
    for (_, _, i, j) in cands {
        if paired[i].is_some() || used[j] {
            continue;
        }
        if copy_name(&current[i].name, current, base)
            && !similar_enough(&cur_bodies[i], &base_bodies[j])
        {
            continue;
        }
        used[j] = true;
        paired[i] = Some(&base[j]);
    }
    paired
}

fn copy_name(name: &str, current: &[Unit], base: &[Unit]) -> bool {
    current.iter().filter(|u| u.name == name).count() > 1
        || base.iter().filter(|u| u.name == name).count() > 1
}

fn similar_enough(a: &[u8], b: &[u8]) -> bool {
    let n = a.len().max(b.len());
    n == 0 || body_similarity(a, b) * 2 >= n
}

/// True when the unit is new or its body differs from the paired HEAD unit.
pub(super) fn span_changed(src: &[u8], head: &[u8], unit: &Unit, old: Option<&Unit>) -> bool {
    let Some(old) = old else {
        return true;
    };
    if unit.end_byte > unit.start_byte && old.end_byte > old.start_byte {
        return src.get(unit.start_byte..unit.end_byte) != head.get(old.start_byte..old.end_byte);
    }
    line_text(src, unit.line, unit.end_line) != line_text(head, old.line, old.end_line)
}

/// Pair on the unit's source lines, including a multi-line `it` header
/// that sits above the tree-sitter `do` span.
fn unit_bytes(src: &[u8], unit: &Unit) -> Vec<u8> {
    line_text(src, header_line(src, unit.line), unit.end_line).into_bytes()
}

fn header_line(src: &[u8], line: usize) -> usize {
    let text = String::from_utf8_lossy(src);
    let lines: Vec<&str> = text.lines().collect();
    let mut start = line;
    while start > 1 {
        let prev = lines.get(start - 2).map(|s| s.trim()).unwrap_or("");
        if !(prev.ends_with(',') || prev.ends_with('(') || prev.ends_with('\\')) {
            break;
        }
        start -= 1;
    }
    start
}

fn body_similarity(a: &[u8], b: &[u8]) -> usize {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    pre + suf
}

/// Line text for a span that is not a byte slice of the host (a
/// reconstructed template block). The common path compares byte slices.
fn line_text(src: &[u8], start: usize, end: usize) -> String {
    if start == 0 || end < start {
        return String::new();
    }
    String::from_utf8_lossy(src)
        .lines()
        .skip(start - 1)
        .take(end - start + 1)
        .collect::<Vec<_>>()
        .join("\n")
}
