//! The model builder core: walks the tree-sitter tree, dispatching each node
//! to the scope / write / read handler groups, and records what it sees.

use std::collections::HashMap;

use tree_sitter::Node;

use super::{Entry, ScopeData, ScopeId, ScopeKind, Write};

pub(super) struct Builder<'m> {
    pub(super) src: &'m [u8],
    pub(super) scopes: &'m mut Vec<ScopeData>,
    pub(super) csend_sites: &'m mut Vec<(usize, Box<str>, ScopeId)>,
    pub(super) vcall_sites: &'m mut Vec<usize>,
    /// Start bytes of the enclosing loops and blocks, outermost first.
    pub(super) loops: Vec<usize>,
}

/// Constructs whose body may run repeatedly. A stabby lambda's inner block is
/// walked through `body_of`, so the `lambda` node itself stands for it.
const LOOPS: [&str; 8] = [
    "while",
    "until",
    "while_modifier",
    "until_modifier",
    "for",
    "block",
    "do_block",
    "lambda",
];

impl<'m> Builder<'m> {
    pub(super) fn text<'t>(&'t self, n: Node<'t>) -> &'t str {
        n.utf8_text(self.src).unwrap_or("")
    }

    pub(super) fn scope_for(
        &mut self,
        owner: Node,
        kind: ScopeKind,
        parent: Option<ScopeId>,
    ) -> ScopeId {
        self.scopes.push(ScopeData {
            parent,
            kind,
            entered_at: owner.start_byte(),
            entries: HashMap::new(),
        });
        self.scopes.len() - 1
    }

    pub(super) fn lookup(&self, scope: ScopeId, pos: usize, name: &str) -> Option<ScopeId> {
        super::lookup_scope(self.scopes, scope, pos, name)
    }

    /// Record a write; creates the binding if not visible yet.
    pub(super) fn record_write(
        &mut self,
        scope: ScopeId,
        name: &str,
        w: Write,
        intro_kind: super::IntroKind,
    ) {
        if name.starts_with('_') {
            return;
        }
        let pos = w.byte;
        match self.lookup(scope, pos, name) {
            Some(s) => {
                // The binding's own block re-creates it each call, so only
                // loops entered after the owner repeat the write.
                let mut w = w;
                w.loops = self
                    .loops
                    .iter()
                    .copied()
                    .filter(|&l| l > self.scopes[s].entered_at)
                    .collect();
                // Resolving into an ancestor entry means the write sits inside
                // a closure: it may run zero times, so it never surely
                // overwrites the outer binding (and removing the outer write
                // would change the inner write's binding).
                if s != scope {
                    w.unconditional = false;
                }
                self.scopes[s].entries.get_mut(name).unwrap().writes.push(w);
            }
            None => {
                let e = Entry {
                    intro_byte: pos,
                    intro_kind,
                    writes: vec![w],
                    reads: Vec::new(),
                };
                self.scopes[scope].entries.insert(name.into(), e);
            }
        }
    }

    pub(super) fn record_read(&mut self, scope: ScopeId, name: &str, r: super::Read) {
        let Some(s) = self.lookup(scope, r.byte, name) else {
            return;
        };

        self.scopes[s].entries.get_mut(name).unwrap().reads.push(r);
    }

    /// Bind a parameter-style entry only when no binding exists yet.
    pub(super) fn bind_entry(&mut self, scope: ScopeId, name: String, pos: usize) {
        self.scopes[scope]
            .entries
            .entry(name.into())
            .or_insert(Entry {
                intro_byte: pos,
                intro_kind: super::IntroKind::Binding,
                writes: Vec::new(),
                reads: Vec::new(),
            });
    }

    pub(super) fn walk(&mut self, n: Node, scope: ScopeId, under_defined: bool) {
        if LOOPS.contains(&n.kind()) {
            self.loops.push(n.start_byte());
            self.dispatch(n, scope, under_defined);
            self.loops.pop();
        } else {
            self.dispatch(n, scope, under_defined);
        }
    }

    fn dispatch(&mut self, n: Node, scope: ScopeId, under_defined: bool) {
        let kind = n.kind();
        if self.walk_scope_intro(n, kind, scope) {
            return;
        }
        if self.walk_write(n, kind, scope, under_defined) {
            return;
        }
        if self.walk_read(n, kind, scope, under_defined) {
            return;
        }
        self.walk_children(n, scope, under_defined);
    }

    /// Generic descent.
    fn walk_children(&mut self, n: Node, scope: ScopeId, under_defined: bool) {
        for child in n.children(&mut n.walk()) {
            if child.kind() == "method_parameters"
                || child.kind() == "block_parameters"
                || child.kind() == "lambda_parameters"
            {
                // stray parameter container outside a callable; descend into
                // default-value expressions only
                let mut sub = child.walk();
                for inner in child.children(&mut sub) {
                    if inner.child_by_field_name("value").is_some() {
                        self.walk(inner, scope, under_defined);
                    }
                }
                continue;
            }
            self.walk(child, scope, under_defined);
        }
    }
}

pub(super) fn declared_name(child: Node, src: &[u8]) -> Option<String> {
    match child.kind() {
        "identifier" => Some(child.utf8_text(src).unwrap_or("").to_string()),
        "optional_parameter" | "keyword_parameter" | "block_parameter" | "splat_parameter" => child
            .child_by_field_name("name")
            .or_else(|| {
                child
                    .children(&mut child.walk())
                    .find(|c| c.kind() == "identifier")
            })
            .map(|n| n.utf8_text(src).unwrap_or("").to_string()),
        _ => None,
    }
}

/// Body of a block-ish node regardless of brace/do form. A stabby lambda
/// wraps its body in a `block` / `do_block` child.
pub(super) fn body_of(n: Node) -> Option<Node> {
    n.children(&mut n.walk()).find_map(|c| match c.kind() {
        "body_statement" | "block_body" => Some(c),
        "block" | "do_block" if n.kind() == "lambda" => body_of(c),
        _ => None,
    })
}
