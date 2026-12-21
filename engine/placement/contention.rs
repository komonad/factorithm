//! Estimate excess draw when independently supplied lanes meet at a pickup.
//! A passive merge constrains aggregate consumption, not the share of each
//! producer. Size its shared upstream work for one saturated outlet at a time.

use super::{Board, Endpoint, Graph, Placement, Plan, P};
use crate::{catalog::data, inserters::extract_capacity, plan::EPS};
use std::collections::BTreeMap;

pub(super) fn reserve(g: &Graph) -> BTreeMap<usize, f64> {
    let mut sources = BTreeMap::<usize, Vec<Endpoint>>::new();
    for &(a, z) in &g.edges {
        if g.blocks[z.owner].kind == "join" {
            sources.entry(z.owner).or_default().push(a);
        }
    }
    let mut extra = BTreeMap::new();
    for src in sources.values() {
        let &[a, b] = src.as_slice() else { continue };
        let first = g.source(a);
        let second = g.source(b);
        if a.owner == b.owner || first.name != second.name || first.name.contains('|') {
            continue;
        }
        let total = first.rate + second.rate;
        let hand = extract_capacity(data().stack(&first.name).min(16));
        let lane = data().belt_rate(&first.name) * 0.5;
        for port in [a, b] {
            let block = &g.blocks[port.owner];
            if block.kind != "row"
                || block.details["branches"]
                    .as_array()
                    .is_none_or(|v| v.len() < 2)
                || !block.cell.inputs.is_empty()
                || !block.details["switch"].is_null()
                || block.cell.outputs.iter().any(|out| out.name != first.name)
            {
                continue;
            }
            let q = g.source(port).rate;
            let excess = total.min(lane).min(hand) - q;
            if excess > EPS {
                let delta = extra.entry(port.owner).or_insert(0f64);
                *delta = delta.max(excess);
            }
        }
    }
    extra
}

pub(super) fn protect(g: &mut Graph) {
    for (i, extra) in reserve(g) {
        let b = &mut g.blocks[i];
        let nominal = b.cell.outputs.iter().map(|o| o.rate).sum::<f64>();
        if nominal <= EPS {
            continue;
        }
        // The commodity plan and every routed edge retain their nominal rates.
        // The producer and its direct suppliers share the same speed reserve.
        for work in &mut b.cell.services {
            work.required *= 1. + extra / nominal;
        }
    }
}

struct Stage {
    recipe: usize,
    pos: P,
    stressed: f64,
}

/// Each chain discharges a single product to several consumers. One peer can
/// draw from both lanes, whereas a dedicated outlet has no alternate source.
pub(crate) struct Exposure {
    anchor: P,
    chains: Vec<(Stage, Vec<Stage>)>,
}

fn anchor(b: &Board) -> Option<P> {
    b.entities
        .iter()
        .filter(|e| !e.recipe.is_empty())
        .map(|e| e.pos)
        .min()
}

impl Exposure {
    pub(crate) fn capture(g: &Graph, p: &Placement) -> Option<Self> {
        let mut chains = Vec::new();
        for (i, extra) in reserve(g) {
            let c = &g.blocks[i].cell;
            let nominal = c.outputs.iter().map(|f| f.rate).sum::<f64>();
            if nominal <= EPS || c.services.len() < 2 {
                continue;
            }
            let mut stages = c
                .services
                .iter()
                .filter_map(|s| {
                    let &[site] = s.centers.as_slice() else {
                        return None;
                    };
                    Some(Stage {
                        recipe: s.step,
                        pos: site + p.offsets[i],
                        stressed: s.required * (1. + extra / nominal),
                    })
                })
                .collect::<Vec<_>>();
            if let Some(j) = stages.iter().position(|s| s.recipe == c.step) {
                let root = stages.swap_remove(j);
                if !stages.is_empty() {
                    chains.push((root, stages));
                }
            }
        }
        if chains.is_empty() {
            return None;
        }
        Some(Self {
            anchor: anchor(&p.b)?,
            chains,
        })
    }

    // A downstream bottleneck by itself is compatible with unequal lane
    // shares. A simultaneous bottleneck at its direct source warrants a
    // second allocation before comparing the routed alternatives.
    pub(crate) fn tight(&self, b: &Board, plan: &Plan) -> Option<usize> {
        let shift = anchor(b)? - self.anchor;
        let short = |s: &Stage| -> Option<bool> {
            let pos = s.pos + shift;
            let op = plan.processes.get(s.recipe)?;
            let e = b.get(pos)?;
            if e.pos != pos || e.recipe != op.recipe {
                return None;
            }
            Some(crate::towers::commissioned_capacity(b, op, pos) + EPS < s.stressed)
        };
        let mut count = 0;
        for (root, feed) in &self.chains {
            if !short(root)? {
                continue;
            }
            for other in feed {
                if short(other)? {
                    count += 1;
                    break;
                }
            }
        }
        Some(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        board::{Pin, E, P},
        cell::Service,
        synthesis::Block,
    };
    use serde_json::json;

    fn pair() -> Graph {
        let mut row = Block::new("row", 0);
        row.details = json!({"branches":[20.,30.]});
        row.outlet("iron-plate", 20., Pin::new(P(1, 0), E));
        row.outlet("iron-plate", 30., Pin::new(P(1, 1), E));
        row.cell.services.push(Service {
            step: 0,
            centers: vec![P(0, 0)],
            required: 50.,
        });
        let join = Block::new("join", 0);
        let endpoint = |owner, port| Endpoint { owner, port };
        Graph {
            blocks: vec![row.clone(), row, join],
            edges: vec![
                (endpoint(0, 0), endpoint(2, 0)),
                (endpoint(1, 0), endpoint(2, 1)),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn shared_pickup_preserves_the_commodity_contract() {
        let mut g = pair();
        let risk = reserve(&g);
        assert_eq!(risk.len(), 2);
        protect(&mut g);
        let c = &g.blocks[0].cell;
        assert_eq!(c.services[0].required, 50. + risk[&0]);
        assert_eq!(c.outputs[0].rate, 20.);
        assert_eq!(c.outputs[1].rate, 30.);
    }

    #[test]
    fn two_lanes_from_one_producer_have_no_competing_supply() {
        let mut g = pair();
        g.edges[1].0 = Endpoint { owner: 0, port: 1 };
        assert!(reserve(&g).is_empty());
    }

    #[test]
    fn mixed_materials_cannot_substitute_for_one_another() {
        let mut g = pair();
        g.blocks[1].cell.outputs[0].name = "copper-plate".into();
        assert!(reserve(&g).is_empty());
    }
}
