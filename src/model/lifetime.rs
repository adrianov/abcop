//! Write lifetime and observation: which assignments always run, and which
//! values are read before the next sure overwrite. Shared by NeverUsed and
//! UsedOnce.

use tree_sitter::Node;

use super::{Entry, Write, WriteKind};

impl Write {
    /// Record a local write at `ident`, marking whether it always executes.
    pub(crate) fn at(ident: Node<'_>, kind: WriteKind, rhs: Option<(usize, usize)>) -> Self {
        let guard = guard_of(ident);
        Self {
            byte: ident.start_byte(),
            node_id: ident.id(),
            kind,
            rhs,
            unconditional: guard.is_none_or(|g| OWNERS.contains(&g.kind())),
            guard: guard.map_or(0, |g| g.start_byte()),
            loops: Vec::new(),
        }
    }

    /// Where the new value takes over: after a plain RHS (it still reads the
    /// old value), else at the target.
    fn value_end(&self) -> usize {
        self.rhs.map_or(self.byte, |(_, end)| end)
    }
}

impl Entry {
    /// Whether write `idx` is observed before the next sure overwrite (or ever, if last).
    ///
    /// A following unconditional `op=` consumes the previous value. Reads inside
    /// the RHS of the next plain assignment also see the previous value (`x = x + 1`).
    /// Conditional later writes do not end the lifetime — the prior value may still
    /// be read when the condition is false. Inside a loop, reads above the write
    /// see its value on the next pass.
    pub fn write_is_read(&self, idx: usize) -> bool {
        let Some(w) = self.writes.get(idx) else {
            return false;
        };
        if self
            .next_unconditional(idx)
            .is_some_and(|n| n.kind == WriteKind::OpAssign)
        {
            return true;
        }
        let end = self
            .next_unconditional(idx)
            .map_or(usize::MAX, Write::value_end);
        self.reads_in(w.byte + 1, end) || self.read_next_pass(w)
    }

    /// Whether some enclosing loop reads `w` on its next pass: a read from the
    /// loop start up to the first write that runs on every pass, unless that
    /// write is an `op=` consuming the value.
    fn read_next_pass(&self, w: &Write) -> bool {
        w.loops.iter().any(|&start| {
            let kill = self
                .writes
                .iter()
                .filter(|o| o.guard == start && o.byte < w.byte)
                .min_by_key(|o| o.byte);
            kill.is_some_and(|k| k.kind == WriteKind::OpAssign)
                || self.reads_in(start, kill.map_or(w.byte, Write::value_end))
        })
    }

    fn reads_in(&self, from: usize, to: usize) -> bool {
        self.reads
            .iter()
            .any(|r| !r.under_defined && r.byte >= from && r.byte < to)
    }

    /// Writes whose value is never observed (dead overwrite or trailing unused).
    pub fn unread_writes(&self) -> impl Iterator<Item = &Write> {
        self.writes
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.write_is_read(*i))
            .map(|(_, w)| w)
    }

    /// The only write whose value is read, when it is plain; dead overwrites ignored.
    pub fn single_live_plain(&self) -> Option<&Write> {
        let mut live = self
            .writes
            .iter()
            .enumerate()
            .filter(|(i, _)| self.write_is_read(*i));
        let (_, w) = live.next()?;
        (w.kind == WriteKind::Plain && live.next().is_none()).then_some(w)
    }

    /// Any read that observes the binding's value (not merely `defined?`).
    pub fn has_value_read(&self) -> bool {
        self.reads.iter().any(|r| !r.under_defined)
    }

    /// Next overwrite that surely runs; conditional writes are skipped.
    fn next_unconditional(&self, idx: usize) -> Option<&Write> {
        self.writes.iter().skip(idx + 1).find(|w| w.unconditional)
    }
}

const OWNERS: [&str; 8] = [
    "method",
    "singleton_method",
    "class",
    "module",
    "singleton_class",
    "block",
    "do_block",
    "lambda",
];

/// Nearest conditional, loop or rescue around `node`, else its owning scope node.
fn guard_of(node: Node<'_>) -> Option<Node<'_>> {
    const VETO: [&str; 14] = [
        "if",
        "unless",
        "if_modifier",
        "unless_modifier",
        "conditional",
        "while",
        "until",
        "while_modifier",
        "until_modifier",
        "for",
        "rescue",
        "rescue_modifier",
        "in_clause",
        "when",
    ];
    std::iter::successors(Some(node), |n| n.parent())
        .find(|n| VETO.contains(&n.kind()) || OWNERS.contains(&n.kind()))
}
