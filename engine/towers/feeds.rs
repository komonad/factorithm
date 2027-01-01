//! Independent inlet belts constrain the rates of the machines they can reach.
//! Surplus capacity on a parallel belt cannot consume an isolated inlet.

use super::allocation::Row;
use super::{Cell, Model, EPS, P};
use crate::board::{Board, Flow, LOAD};
use crate::catalog::data;
use crate::fabric::Link;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(super) struct Branch {
    pub lanes: Vec<(Vec<usize>, f64)>,
    pub target: f64,
}

impl Branch {
    pub fn ratio(&self, m: &Model, counts: &[usize]) -> f64 {
        self.lanes
            .iter()
            .map(|(clients, limit)| {
                let speed = clients.iter().map(|&j| m.rate(j, counts[j])).sum::<f64>();
                speed.min(*limit)
            })
            .sum::<f64>()
            / self.target
    }
}

/// Raw sources and splitters can redistribute a surplus to a busier inlet.
/// A fixed upstream machine or forwarding cell offers its allocated output.
fn supply(f: &Flow, cell: &Cell, delta: P, network: Option<(&Board, &[Link])>) -> f64 {
    let mut physical = data().belt_rate(&f.name);
    if cell
        .board
        .get(f.pin.p)
        .is_some_and(|e| e.name.starts_with("express-"))
    {
        physical *= crate::inserters::tiers().auxiliary_fraction();
    }
    let Some((board, links)) = network else {
        return physical;
    };
    let Some(link) = links
        .iter()
        .find(|l| l.to.p == f.pin.p + delta && l.item == f.name)
    else {
        return physical.min(f.rate);
    };
    let mut p = link.from.p;
    let mut seen = BTreeSet::new();
    while seen.insert(p) {
        let Some(e) = board.get(p) else { break };
        if e.name == LOAD || e.name.ends_with("splitter") {
            return physical;
        }
        if !e.name.ends_with("belt") {
            break;
        }
        if e.name.starts_with("express-") {
            physical = physical.min(crate::fabric::express_lane_capacity(&f.name) * 2.);
        }
        if p.neighbors().iter().any(|&q| {
            board.get(q).is_some_and(|arm| {
                arm.name.ends_with("inserter")
                    && (arm.pos.step(arm.d, -1) == p || arm.pos.step(arm.d, 1) == p)
            })
        }) {
            break;
        }
        if let Some(u) = board.tunnels.iter().find(|u| u.b == p) {
            p = u.a;
            continue;
        }
        let next = p.step(e.d, -1);
        if !board.get(next).is_some_and(|v| {
            v.d == e.d
                && (v.name == LOAD || v.name.ends_with("belt") || v.name.ends_with("splitter"))
        }) {
            break;
        }
        p = next;
    }
    physical.min(f.rate)
}

pub(super) fn limits(
    m: &Model,
    cells: &[Cell],
    offsets: &[P],
    network: Option<(&Board, &[Link])>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let users = m
        .clients
        .iter()
        .enumerate()
        .map(|(i, c)| (c.pos, i))
        .collect::<BTreeMap<_, _>>();
    for (cell, &delta) in cells.iter().zip(offsets) {
        if cell.inputs.len() < 2 || !cell.services.iter().any(|s| s.centers.len() > 1) {
            continue;
        }
        let b = &cell.board;
        let mut arrivals = BTreeMap::new();
        for f in &cell.inputs {
            if f.rate > EPS && b.get(f.pin.p).is_some_and(|e| e.name.ends_with("belt")) {
                arrivals.entry(&f.name).or_insert_with(Vec::new).push(f);
            }
        }
        for inlets in arrivals.values().filter(|v| v.len() > 1) {
            let mut owners = BTreeMap::new();
            let mut merged = false;
            for (i, f) in inlets.iter().enumerate() {
                let mut p = f.pin.p;
                while let Some(e) = b.get(p).filter(|e| e.name.ends_with("belt")) {
                    if owners.insert(p, i).is_some() {
                        merged = true;
                        break;
                    }
                    if e.attrs["type"] == "input" {
                        let Some(t) = b.tunnels.iter().find(|t| t.a == p) else {
                            merged = true;
                            break;
                        };
                        p = t.b;
                    } else {
                        p = p.step(e.d, 1);
                    }
                }
            }
            if merged {
                continue;
            }
            let mut supplied = BTreeMap::new();
            for e in &b.entities {
                if !e.name.ends_with("inserter") {
                    continue;
                }
                let r = if e.name == "long-handed-inserter" {
                    2
                } else {
                    1
                };
                let Some(&k) = owners.get(&e.pos.step(e.d, r)) else {
                    continue;
                };
                let Some(recipient) = b.get(e.pos.step(e.d, -r)).filter(|e| !e.recipe.is_empty())
                else {
                    continue;
                };
                let Some(&j) = users.get(&(recipient.pos + delta)) else {
                    continue;
                };
                if supplied.insert(j, k).is_some_and(|other| other != k) {
                    merged = true;
                    break;
                }
            }
            if merged || supplied.is_empty() {
                continue;
            }
            let mut members = vec![Vec::new(); inlets.len()];
            let mut groups = BTreeSet::new();
            let mut steps = BTreeSet::new();
            for (&j, &k) in &supplied {
                let g = m.clients[j].group;
                groups.insert(g);
                steps.extend(m.groups[g].rates.iter().map(|r| r.0));
                members[k].push(j);
            }
            if steps.len() != 1
                || members.iter().any(Vec::is_empty)
                || groups
                    .iter()
                    .map(|&i| m.groups[i].positions.len())
                    .sum::<usize>()
                    != supplied.len()
                || !groups.iter().any(|&i| m.groups[i].positions.len() > 1)
            {
                continue;
            }
            let nominal = groups.iter().map(|&i| m.demand[i]).sum::<f64>();
            // An inlet can carry extra freight to a downstream cell. Only
            // the flow consumed on this branch contributes local demand.
            let mut consumed = inlets.iter().map(|f| f.rate).collect::<Vec<_>>();
            for f in &cell.outputs {
                if let Some(&j) = owners.get(&f.pin.p) {
                    if f.name == inlets[j].name {
                        consumed[j] -= f.rate;
                    }
                }
            }
            if consumed.iter().any(|&q| q <= EPS) {
                continue;
            }
            let total = consumed.iter().sum::<f64>();
            let lanes = members
                .into_iter()
                .zip(inlets)
                .zip(consumed)
                .map(|((clients, f), q)| {
                    let through = (f.rate - q).max(0.);
                    let cap = (supply(f, cell, delta, network) - through).max(0.);
                    (clients, nominal * cap / total)
                })
                .collect();
            rows.push(Row {
                lines: vec![groups.into_iter().collect()],
                ceilings:vec![],
                branch: Some(Branch {
                    lanes,
                    target: nominal,
                }),
            });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Pin, E, N, STACK};
    use crate::cell::Service;
    use crate::power::guard::Pads;
    use crate::towers::{allocation, Consumer, Group, Site, Speeds};

    fn fixture() -> (Model, Cell) {
        let mut board = Board::default();
        let centers = vec![P(3, 4), P(10, 4)];
        let item = "iron-plate";
        for &p in &centers {
            let i = board
                .add("assembling-machine-3", p, N, serde_json::json!({}))
                .unwrap();
            board.entities[i].recipe = "iron-gear-wheel".into();
            board
                .add(STACK, p.step(N, 2), N, serde_json::json!({}))
                .unwrap();
            board.belt(p.step(N, 3), E).unwrap();
        }
        let m = Model {
            groups: vec![Group {
            node:None,
                positions: centers.clone(),
                rates: vec![(0, 200.)],
            }],
            clients: centers
                .iter()
                .map(|&pos| Consumer {
                    pos,
                    size: P(3,3),
                    group: 0,
                    limit: f64::INFINITY,
                })
                .collect(),
            speeds: vec![Speeds(vec![80., 100., 110., 130.])],
            demand: vec![200.],
            fixed: vec![3, 0],
            pad_pairs: Vec::new(),
            sites: vec![Site {
                pos: P(14, 4),
                ids: vec![1],
                span: 0,
            }],
        };
        let cell = Cell {
            board,
            origin: P(0, 0),
            size: P(18, 8),
            step: 0,
            count: 2,
            required: 200.,
            services: vec![Service {
                step: 0,
                required: 200.,
                centers,
            }],
            inputs: vec![
                Flow::new(item, 230., P(3, 1), E),
                Flow::new(item, 200., P(10, 1), E),
            ],
            outputs: vec![Flow::new(item, 30., P(3, 1), E)],
        };
        (m, cell)
    }

    #[test]
    fn the_bus_can_redirect_surplus_but_cannot_exceed_a_belt() {
        let (m, cell) = fixture();
        let rows = limits(&m, &[cell], &[P(0, 0)], None);
        let rule = rows[0].branch.as_ref().unwrap();
        // Two plates per craft. The first belt forwards 30 of its 240/s.
        assert_eq!(rule.lanes, vec![(vec![0], 105.), (vec![1], 120.)]);
        assert!((rule.ratio(&m, &[0, 3]) - 1.).abs() < EPS);
        assert!((rule.ratio(&m, &[3, 0]) - 0.925).abs() < EPS);
    }

    #[test]
    fn a_dedicated_supplier_limits_the_branch_to_its_offered_flow() {
        let (m, cell) = fixture();
        let mut b = Board::default();
        b.belt(P(1, 1), E).unwrap();
        b.port(P(0, 6), "iron-plate", false).unwrap();
        let links = [P(1, 1), P(0, 6)]
            .into_iter()
            .zip(&cell.inputs)
            .map(|(p, f)| Link {
                item: f.name.clone(),
                from: Pin::new(p, E),
                to: f.pin,
                rate: f.rate,
            })
            .collect::<Vec<_>>();
        let rows = limits(&m, &[cell], &[P(0, 0)], Some((&b, &links)));
        let rule = rows[0].branch.as_ref().unwrap();
        assert_eq!(rule.lanes, vec![(vec![0], 100.), (vec![1], 120.)]);
    }

    #[test]
    fn only_violated_branches_change_the_allocation() {
        let (mut m, cell) = fixture();
        let mut rows = vec![Row::single(0)];
        rows.extend(limits(&m, &[cell], &[P(0, 0)], None));
        let none = Pads {
            side: 1,
            needs: Vec::new(),
        };
        let assign = |m: &Model, rows: &[Row]| {
            allocation::solve(m, rows, &BTreeMap::new(), &none, 0., 7, &BTreeSet::new())
        };
        assert!(assign(&m, &rows[..1]).anchors.is_empty());
        let repaired = assign(&m, &rows);
        assert!(repaired.valid());
        assert_eq!(repaired.anchors, BTreeSet::from([P(14, 4)]));
        m.fixed = vec![2, 1];
        let uncut = assign(&m, &rows[..1]);
        let valid = assign(&m, &rows);
        assert_eq!(valid.anchors, uncut.anchors);
        assert_eq!(valid.cost, uncut.cost);
        assert_eq!(valid.minimum, uncut.minimum);
    }
}
