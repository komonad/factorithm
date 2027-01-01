//! Compare production centres while their blocks are still movable. The
//! network also retains port directions and the estimated routing length.
use super::{Topology, Workspace, P};
use crate::{catalog::data, plan::Plan};
use std::collections::BTreeMap;

struct Site {
    owner: usize,
    // Doubled centres preserve the grid phase of even-sized buildings.
    center: [P; 4],
    side: i32,
    mine: Option<(usize, i32)>,
}

#[derive(Default)]
pub(super) struct Proximity {
    sites: Vec<Site>,
    // Endpoint and all interchangeable suppliers or consumers.
    neighbours: Vec<(usize, Vec<usize>)>,
    axes: Vec<(usize, Vec<usize>)>,
    deposits: Vec<(usize, usize, i32)>,
}

impl Proximity {
    pub(super) fn new(t: &Topology, plan: &Plan, boxes: &[(P, P)]) -> Self {
        let mut sites = Vec::new();
        let mut materials = BTreeMap::<&str, (Vec<usize>, Vec<usize>)>::new();
        let mut families = BTreeMap::<i32, Vec<usize>>::new();
        let mut ores = BTreeMap::new();
        for (owner, &index) in t.shelves.iter().enumerate() {
            let block = &t.g.blocks[index];
            for e in &block.cell.board.entities {
                let node = e.attrs["tags"]["factorithm_node"]
                    .as_str()
                    .and_then(|id| plan.nodes.iter().find(|n| n.id == id));
                if !e.production_site() && node.is_none() {
                    continue;
                }
                let i = sites.len();
                let side = e.size.0.min(e.size.1);
                let mut mine = None;
                if let Some(n) = node {
                    for k in n.inputs_s.keys() {
                        materials.entry(k).or_default().1.push(i);
                    }
                    for k in n.outputs_s.keys() {
                        materials.entry(k).or_default().0.push(i);
                    }
                    if let Some(ore) = n.details["deposit"].as_str() {
                        let id = ores.len();
                        let radius =
                            n.details["mining_radius"].as_f64().unwrap_or(0.).floor() as i32;
                        mine = Some((*ores.entry(ore).or_insert(id), radius));
                    }
                } else if let Some(rec) = data().recipes.get(&e.recipe) {
                    for (k, _) in &rec.inputs {
                        materials.entry(k).or_default().1.push(i);
                    }
                    for (k, _) in &rec.outputs {
                        materials.entry(k).or_default().0.push(i);
                    }
                }
                if side > 1 {
                    families.entry(side).or_default().push(i);
                }
                let (lo, s) = boxes[owner];
                let anchor = e.pos - lo;
                let P(x, y) = anchor + anchor + P(e.size.0 % 2, e.size.1 % 2);
                let (w, h) = (2 * s.0, 2 * s.1);
                sites.push(Site {
                    owner,
                    center: [P(x, y), P(h - y, x), P(w - x, h - y), P(y, w - x)],
                    side,
                    mine,
                });
            }
        }
        let mut neighbours = Vec::new();
        for (k, (a, z)) in materials {
            if crate::plan::nodes::utility(k) {
                continue;
            }
            for (ends, others) in [(&a, &z), (&z, &a)] {
                if others.is_empty() {
                    continue;
                }
                for &i in ends {
                    if others.iter().any(|&j| sites[j].owner == sites[i].owner) {
                        continue;
                    }
                    neighbours.push((i, others.clone()));
                }
            }
        }
        let mut axes = Vec::new();
        for family in families.into_values().filter(|v| v.len() > 1) {
            for &i in &family {
                axes.push((i, family.iter().copied().filter(|&j| i != j).collect()));
            }
        }
        let mut deposits = Vec::new();
        for (i, a) in sites.iter().enumerate() {
            let Some((ore, radius)) = a.mine else {
                continue;
            };
            for (j, b) in sites.iter().enumerate() {
                if let Some((other, r)) = b.mine {
                    if other != ore && radius > 0 && r > 0 && i < j {
                        deposits.push((i, j, (radius + b.side / 2).max(r + a.side / 2) + 1));
                    }
                }
            }
        }
        Self {
            sites,
            neighbours,
            axes,
            deposits,
        }
    }

    pub(super) fn score(&self, w: &Workspace, angles: &[u8]) -> f64 {
        if self.sites.is_empty() {
            return 0.;
        }
        let points = self
            .sites
            .iter()
            .map(|s| {
                let p = w.pos[s.owner];
                s.center[angles[s.owner] as usize] + p + p
            })
            .collect::<Vec<_>>();
        let mut cost = 0.;
        for (i, others) in &self.neighbours {
            let P(x, y) = points[*i];
            let mut gap = i32::MAX;
            for &j in others {
                let P(u, v) = points[j];
                let span = self.sites[*i].side + self.sites[j].side;
                gap = gap.min(((x - u).abs() - span).max(0) + ((y - v).abs() - span).max(0));
            }
            cost += 0.25 * f64::from(gap);
        }
        for (i, peers) in &self.axes {
            let P(x, y) = points[*i];
            let s = self.sites[*i].side;
            let mut best = 2 * s;
            for &j in peers {
                let P(u, v) = points[j];
                best = best.min((x - u).abs().min((y - v).abs()));
                if best == 0 {
                    break;
                }
            }
            cost += 0.5 * f64::from(best * s);
        }
        for &(i, j, d) in &self.deposits {
            let P(x, y) = points[i] - points[j];
            let missing = (2 * d - x.abs().max(y.abs())).max(0);
            cost += f64::from(missing * self.sites[i].side);
        }
        cost
    }
}
