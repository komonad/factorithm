//! Reverse traversal of physical contacts stops at the first producing recipe.

use crate::board::{Board, P};
use std::collections::BTreeSet;

// A free output buffer on one branch gives no evidence about the
// producers serving a different outlet of the same material.
pub(crate) struct Supply<'a> {
    b: &'a Board,
    upstream: Vec<Vec<usize>>,
}

impl<'a> Supply<'a> {
    pub(crate) fn new(b: &'a Board) -> Self {
        let (_, mut upstream) = crate::belts::tracks(b);
        for (i, arm) in b
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.ends_with("inserter"))
        {
            let Some(stroke)=arm.stroke() else {continue};
            if let Some(&src) = b.occ.get(&stroke.pickup.tile) {
                upstream[i].push(src);
            }
            if let Some(&dst) = b.occ.get(&stroke.drop.tile) {
                upstream[dst].push(i);
            }
        }
        for (i, e) in b
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name == "recycler")
        {
            if let Some(&j) = b.occ.get(&e.recycler_drop())
                .filter(|&&j| !b.entities[j].name.ends_with("inserter")) {
                upstream[j].push(i);
            }
        }
        Self { b, upstream }
    }

    pub(crate) fn producers(&self, item: &str, start: usize) -> BTreeSet<P> {
        let mut found = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut open = self.upstream[start].clone();
        while let Some(i) = open.pop() {
            if !visited.insert(i) {
                continue;
            }
            let e = &self.b.entities[i];
            if !e.recipe.is_empty() || e.name == "recycler" {
                if e.cargo.iter().any(|k| k == item)
                    || crate::catalog::data()
                        .recipes
                        .get(&e.recipe)
                        .is_some_and(|op| op.outputs.iter().any(|(k, _)| k == item))
                {
                    found.insert(e.pos);
                }
                continue;
            }
            if !e.cargo.is_empty() && !e.cargo.iter().flat_map(|v| v.split('|')).any(|k| k == item)
            {
                continue;
            }
            if e.name.ends_with("inserter") && !crate::inserters::accepts(e, item) {
                continue;
            }
            open.extend(&self.upstream[i]);
        }
        found
    }
}
