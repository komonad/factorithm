//! Pool local and recovered production of the same material before placing
//! the distribution graph. Dedicated mixed-lane joins retain their geometry.
use super::*;
use crate::synthesis::Graph;
use std::collections::BTreeSet;

pub(super) fn expose(g: &mut Graph, plan: &Plan) -> Answer<()> {
    let pool = g
        .external
        .iter()
        .map(|&z| g.sink(z).name.clone())
        .filter(|k| {
            g.edges.iter().any(|&(a, _)| {
                let src = &g.blocks[a.owner];
                !matches!(src.kind, "join" | "fork") && g.source(a).name == *k
            })
        })
        .collect::<BTreeSet<_>>();
    if pool.is_empty() {
        return Ok(());
    }
    let mut map = Vec::with_capacity(g.blocks.len());
    let mut count = 0;
    for b in &g.blocks {
        let c = &b.cell;
        let first = c.inputs.first();
        let removable = matches!(b.kind, "join" | "fork")
            && first.is_some_and(|f| {
                pool.contains(&f.name)
                    && c.inputs.iter().chain(&c.outputs).all(|v| v.name == f.name)
            })
            && !c.outputs.is_empty();
        map.push((!removable).then_some(count));
        count += usize::from(!removable);
    }
    for (a, z) in std::mem::take(&mut g.edges) {
        if pool.contains(&g.source(a).name) {
            g.supply.push(a);
            g.external.push(z);
        } else {
            g.edges.push((a, z));
        }
    }
    for (a, z) in &mut g.edges {
        a.owner = map[a.owner].ok_or("供料合流端点无效")?;
        z.owner = map[z.owner].ok_or("供料分流端点无效")?;
    }
    for set in [&mut g.external, &mut g.supply] {
        set.retain_mut(|e| match map[e.owner] {
            Some(i) => {
                e.owner = i;
                true
            }
            None => false,
        });
    }
    let mut n = 0;
    g.blocks.retain(|_| {
        let keep = map[n].is_some();
        n += 1;
        keep
    });
    g.audit(plan)
}
