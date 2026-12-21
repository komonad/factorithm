//! Distances between production blocks coupled by a fluid conversion.
//! A group follows the recipe graph across changes of fluid identity.
use super::{anneal::Cell, Graph, Plan};
use crate::catalog::data;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct Connections {
    edges: Vec<(usize, usize, f64)>,
    components: Vec<Vec<usize>>,
    weight: f64,
}

impl Connections {
    pub(super) fn build(plan: &Plan, g: &Graph, weight: f64) -> Self {
        let mut producers = BTreeMap::<&str, BTreeSet<usize>>::new();
        let mut consumers = BTreeMap::<&str, BTreeSet<usize>>::new();
        for (id, block) in g.blocks.iter().enumerate() {
            for svc in &block.cell.services {
                let op = &plan.processes[svc.step];
                if !op
                    .inputs
                    .keys()
                    .chain(op.outputs.keys())
                    .any(|k| data().is_fluid(k))
                {
                    continue;
                }
                for k in op
                    .inputs
                    .keys()
                    .filter(|k| !plan.inputs_s.contains_key(*k) || data().is_fluid(k))
                {
                    consumers.entry(k).or_default().insert(id);
                }
                for k in op.outputs.keys() {
                    producers.entry(k).or_default().insert(id);
                }
            }
        }
        let mut edges = BTreeMap::<(usize, usize), f64>::new();
        let mut neighbors = BTreeMap::<usize, BTreeSet<usize>>::new();
        for (k, a) in producers {
            let Some(z) = consumers.get(k) else { continue };
            let load = 1. / (a.len() * z.len()) as f64;
            for &i in &a {
                for &j in z {
                    if i == j {
                        continue;
                    }
                    *edges.entry((i.min(j), i.max(j))).or_default() += load.sqrt();
                    neighbors.entry(i).or_default().insert(j);
                    neighbors.entry(j).or_default().insert(i);
                }
            }
        }
        let mut components = Vec::new();
        while let Some(&i) = neighbors.keys().next() {
            let mut todo = vec![i];
            let mut group = Vec::new();
            while let Some(j) = todo.pop() {
                if let Some(v) = neighbors.remove(&j) {
                    group.push(j);
                    todo.extend(v);
                }
            }
            if group.len() > 2 {
                components.push(group);
            }
        }
        Self {
            edges: edges.into_iter().map(|((i, j), w)| (i, j, w)).collect(),
            components,
            weight,
        }
    }
    pub(super) fn price(&self, cells: &[Cell], positions: &[(i32, i32)]) -> f64 {
        let bounds = |i: usize| {
            let c = cells[i];
            let (u, v) = positions[i];
            let x = u + c.left;
            let y = v + c.top;
            (x, y, x + c.width, y + c.height)
        };
        let mut total = 0.;
        for &(i, j, w) in &self.edges {
            let (a, b, c, d) = bounds(i);
            let (e, f, g, h) = bounds(j);
            let x = (a - g).max(e - c).max(0);
            let y = (b - h).max(f - d).max(0);
            let gap = (x + y) as f64;
            total += w * (gap + 0.02 * gap * gap);
        }
        for owners in &self.components {
            let (mut l, mut t, mut r, mut b) = bounds(owners[0]);
            for &i in &owners[1..] {
                let (x, y, u, v) = bounds(i);
                l = l.min(x);
                t = t.min(y);
                r = r.max(u);
                b = b.max(v);
            }
            total += ((r - l) + (b - t)) as f64 + 0.035 * (r - l) as f64 * (b - t) as f64;
        }
        self.weight * total
    }
}
