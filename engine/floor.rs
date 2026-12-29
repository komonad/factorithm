//! Place production rows, reserve the interface banks and distribute demand.

use crate::board::*;
use crate::catalog::{data, Rates};
use crate::cell::Cell;
use crate::fabric::Link;
use crate::flow::{self, Bus};
use crate::plan::{Answer, Job, Plan, EPS};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq)]
pub struct Draft {
    pub b: Board,
    pub size: P,
    pub links: Vec<Link>,
    pub offsets: Vec<P>,
}

fn port_count(k: &str, rate: f64) -> usize {
    if data().is_fluid(k) {
        1
    } else {
        (rate / data().belt_rate(k) - EPS).ceil().max(1.) as usize
    }
}

pub(crate) fn outlet_lanes(k: &str, rate: f64) -> usize {
    let n = port_count(k, rate);
    if !data().is_fluid(k) && rate / n as f64 > data().belt_rate(k) * 0.5 + EPS {
        2 * n
    } else {
        n
    }
}

pub(crate) fn depth(plan: &Plan) -> Vec<usize> {
    let mut order = vec![usize::MAX; plan.processes.len()];
    let mut have = plan.inputs_s.keys().collect::<BTreeSet<_>>();
    for level in 0..plan.processes.len() {
        let mut added = Vec::new();
        for (i, s) in plan.processes.iter().enumerate() {
            if order[i] == usize::MAX && s.inputs.keys().all(|k| have.contains(k)) {
                added.extend(s.outputs.keys());
                order[i] = level;
            }
        }
        if added.is_empty() {
            break;
        }
        have.extend(added);
    }
    order
}

fn pack(job: &Job, plan: &Plan, cells: &[Cell], trial: usize) -> Answer<(Vec<P>, P)> {
    let cold = data().heating.contains(&plan.surface);
    let factor = trial % 6;
    let pad = if cold { 5 } else { 3 } + ((trial % 5) / 2) as i32;
    let dx = pad + 2;
    let distributed =
        cold && crate::heat::source_count(cells.iter().map(|c| &c.board), plan.processes.len()) > 2;
    let spacing = if distributed {
        crate::heat::spacing(trial)
    } else {
        crate::heat::Spacing::Free
    };
    let shared = spacing == crate::heat::Spacing::Shared;
    let central = shared || spacing == crate::heat::Spacing::Central;
    let dy = match spacing {
        crate::heat::Spacing::Shared => 2,
        crate::heat::Spacing::Close => 3,
        crate::heat::Spacing::Central => 5,
        _ => pad,
    };
    let aisle = if shared {
        10
    } else if central {
        6
    } else {
        dy
    };
    let pad = if central { 3 } else { pad };
    let width = if cold { 9 } else { 5 } + trial as i32 % 3;
    let area = cells
        .iter()
        .map(|c| (c.size + P(dx, dy)).area())
        .sum::<i32>();
    let ratio = if matches!(job.objective.as_str(), "area" | "compact" | "entities") {
        1.2
    } else {
        1.8
    };
    let target =
        ((area as f64 / (ratio * [1., 1.3, 0.7, 1.8, 1.1, 0.9][factor])).sqrt()).round() as i32;
    let port_min = |rates: &Rates, outputs: bool| {
        rates
            .iter()
            .map(|(k, &rate)| {
                let n = port_count(k, rate) as i32;
                if outputs && rate > data().belt_rate(k) / 2. + EPS || data().is_fluid(k) {
                    n * 3
                } else {
                    n
                }
            })
            .sum::<i32>()
            + 2
    };
    let height = job
        .max_interface
        .map_or(target, |limit| target.min(limit))
        .max(cells.iter().map(|c| c.size.1).max().unwrap_or_default())
        .max(port_min(&plan.inputs_s, false))
        .max(port_min(&plan.outputs_s, true))
        .max(5);
    // For a heated band, a single column of similarly wide rows keeps
    // both heat and material paths short. Cap elongation and respect the
    // interface limit before extending the packing target.
    let single = cells.iter().map(|c| c.size.1 + dy).sum::<i32>() - dy + aisle - dy;
    let widest = cells.iter().map(|c| c.size.0).max().unwrap_or(0);
    let height = if spacing != crate::heat::Spacing::Free
        && single <= widest * 3 / 2
        && job.max_interface.is_none_or(|h| single + 2 * pad <= h)
    {
        height.max(single)
    } else {
        height
    };
    let levels = depth(plan);
    let mut order = (0..cells.len()).collect::<Vec<_>>();
    let salt = job.seed.wrapping_add(trial as u32);
    order.sort_by_key(|&i| {
        let c = &cells[i];
        let jitter = ((c.step as u32 + salt % 131).wrapping_mul(0x9e3779b9)).rotate_left(salt % 23);
        (
            levels[c.step],
            if trial.is_multiple_of(3) {
                -c.size.0
            } else {
                0
            },
            jitter,
            i,
        )
    });
    let mut offsets = vec![P(0, 0); cells.len()];
    let mut columns: Vec<Vec<usize>> = Vec::new();
    let mut y = height;
    for i in order {
        if y + cells[i].size.1 > height {
            columns.push(Vec::new());
            y = 0;
        }
        columns.last_mut().unwrap().push(i);
        y += cells[i].size.1 + dy;
    }
    let mut x = width;
    let mut max_h = 0;
    for (col, ids) in columns.iter().enumerate() {
        let w = ids.iter().map(|&i| cells[i].size.0).max().unwrap();
        let used = ids.iter().map(|&i| cells[i].size.1 + dy).sum::<i32>() - dy;
        let mut y = pad
            + if columns.len() == 1 {
                0
            } else {
                (height - used) / 2
            };
        let mut ids = ids.clone();
        if trial % 2 == 1 && col % 2 == 1 {
            ids.reverse();
        }
        let middle = ids.len() / 2;
        let mut available = None;
        for (rank, i) in ids.into_iter().enumerate() {
            if central && rank == middle && rank != 0 {
                y += aisle - dy;
                available = None;
            }
            let c = &cells[i];
            let left = if c.inputs.is_empty() {
                x + w - c.size.0
            } else {
                x + (w - c.size.0) / 2
            };
            if shared {
                // Keep one open service face per pair. Across the central
                // aisle both faces remain accessible to the heated feeder.
                let overlap = dimensions(BEACON, N).1;
                let candidate = P(left, y - dy - overlap) - c.origin;
                if available.is_some_and(|j: usize| {
                    c.size.1 > overlap
                        && cells[j].size.1 > overlap
                        && crate::heat::can_overlap(
                            &cells[j].board,
                            &c.board,
                            candidate - offsets[j],
                        )
                }) {
                    y -= dy + overlap;
                    available = None;
                } else {
                    available = Some(i);
                }
            }
            offsets[i] = P(left, y) - c.origin;
            max_h = max_h.max(y + c.size.1);
            y += c.size.1 + dy;
        }
        x += w + dx;
    }
    let size = P(
        x - dx + width.min(7) + 1,
        (max_h + pad)
            .max(port_min(&plan.inputs_s, false))
            .max(port_min(&plan.outputs_s, true)),
    );
    crate::fabric::check_grid(size)?;
    Ok((offsets, size))
}

pub(crate) fn banks(
    plan: &Plan,
    b: &mut Board,
    size: P,
    bus: &mut Bus,
    out: bool,
    individual: bool,
) -> Answer<()> {
    allocate_banks(plan, b, size, bus, out, individual, false)
}

fn allocate_banks(
    plan: &Plan,
    b: &mut Board,
    size: P,
    bus: &mut Bus,
    out: bool,
    individual: bool,
    heated: bool,
) -> Answer<()> {
    let rates = if out { &plan.outputs_s } else { &plan.inputs_s };
    let db = data();
    let x = if out { size.0 - 1 } else { 0 };
    let h = size.1;
    let mut occupied: BTreeSet<_> = b
        .ports
        .iter()
        .filter_map(|(p, _, _)| (p.0 == x).then_some(p.1))
        .collect();
    let mut wet = BTreeSet::new();
    let mut approaches = BTreeMap::new();
    for (groups, source) in [(&bus.sources, true), (&bus.sinks, false)] {
        for f in groups.values().flatten() {
            let contact = if source { f.pin.next() } else { f.pin.before() };
            approaches.insert(contact, (f.name.clone(), f.rate, source));
        }
    }
    let mut order = rates.iter().collect::<Vec<_>>();
    order.sort_by_key(|(k, rate)| (!db.is_fluid(k), std::cmp::Reverse(port_count(k, **rate))));
    for (k, &rate) in order {
        let fluid = db.is_fluid(k);
        let mut n = port_count(k, rate) as i32;
        let capacity = db.belt_rate(k);
        let mut rows = Vec::new();
        if !out && !fluid {
            if let Some(taps) = bus.sinks.get(k).filter(|_| !bus.sources.contains_key(k)) {
                if let Some(margin) = bus.margin {
                    let groups = flow::feeders(taps, capacity / margin);
                    if groups.len() >= n as usize
                        && groups.iter().all(|g| g.rate <= capacity + EPS)
                        && (groups.iter().map(|g| g.rate).sum::<f64>() - rate).abs() < EPS
                    {
                        rows = groups.into_iter().map(|g| (g.y, g.rate)).collect();
                        n = rows.len() as i32;
                    }
                }
            }
        }
        if individual && !out && !fluid && rows.is_empty() {
            if let Some(targets) = bus.sinks.get(k) {
                rows = targets.iter().map(|v| (v.pin.p.1, v.rate)).collect();
                rows.sort_by_key(|v| v.0);
                // Each contiguous inlet occupies its approach tile. Only the
                // two ends of a solid bank can touch an internal heat pipe.
                if heated && n <= 2 && rows.len() > 2 {
                    let loads = rows.iter().map(|v| v.1).collect::<Vec<_>>();
                    if (loads.iter().sum::<f64>() - rate).abs() < EPS {
                        if let Some(split) = crate::allocation::loads(&loads, 2, capacity) {
                            rows = split.into_iter().map(|rate| (0, rate)).collect();
                        }
                    }
                }
                if rows.len() >= n as usize && rows.iter().all(|v| v.1 <= capacity + EPS) {
                    n = rows.len() as i32;
                } else {
                    rows.clear();
                }
            }
        }
        if rows.is_empty() && !out && !fluid && n > 1 && !db.heating.contains(&plan.surface) {
            if let Some(taps) = bus.sinks.get(k) {
                let demands: Vec<_> = taps.iter().map(|t| t.rate).collect();
                if (demands.iter().sum::<f64>() - rate).abs() < EPS {
                    if let Some(split) = crate::allocation::loads(&demands, n as usize, capacity) {
                        rows.extend(split.into_iter().map(|q| (0, q)));
                    }
                }
            }
        }
        let part = rate / n as f64;
        let twin = out && outlet_lanes(k, rate) > n as usize;
        let stride = if twin { 3 } else { 1 };
        let margin = i32::from(twin);
        let mut ideal = bus.median(k, out, h);
        if let Some(ports) = b.pipes.get(k) {
            let mut ys = ports.iter().map(|p| p.1).collect::<Vec<_>>();
            ys.sort();
            ideal = ys[ys.len() / 2];
        }
        let first = (margin..h - margin - (n - 1) * stride)
            .filter(|&row| {
                if heated && !crate::heat::bank_access(b, size, &occupied, P(x, row), n, stride) {
                    return false;
                }
                (0..n).all(|i| {
                    let y = row + i * stride;
                    let q = rows.get(i as usize).map_or(part, |v| v.1);
                    let available = |p: P, transfer: f64| {
                        if b.occ.contains_key(&p) {
                            return false;
                        }
                        if let Some((item, load, source)) = approaches.get(&p) {
                            return !fluid
                                && *source == out
                                && item == k
                                && (transfer - load).abs() <= EPS;
                        }
                        !b.reserved.contains(&p)
                    };
                    let port = P(x, y);
                    let valid = if !out || fluid {
                        available(port.step(if out { W } else { E }, 1), q)
                    } else if twin {
                        let merge = port.step(W, 2);
                        [port.step(W, 1), merge, merge.step(W, 1)]
                            .iter()
                            .all(|&p| available(p, 0.))
                            && [S, N].iter().all(|&d| available(merge.step(d, 1), q / 2.))
                    } else {
                        available(port.step(W, 1), 0.) && available(port.step(W, 2), q)
                    };
                    let blocked = ((y - margin)..=(y + margin)).any(|v| occupied.contains(&v))
                        || fluid && [y + 1, y - 1].iter().any(|v| wet.contains(v));
                    valid && !blocked
                })
            })
            .min_by_key(|&row| ((2 * row + (n - 1) * stride - ideal * 2).abs(), row))
            .ok_or("接口边缘没有足够的连续空位")?;
        for i in 0..n {
            let y = first + stride * i;
            let p = P(x, y);
            let id = b.port(p, k, out)?;
            if !out && !fluid {
                crate::cell::limit_inventory(
                    b,
                    id,
                    k,
                    rows.get(i as usize).map_or(part, |v| v.1),
                    bus.sinks.get(k).map_or(&[], Vec::as_slice),
                );
            }
            occupied.extend(y - margin..=y + margin);
            if fluid {
                wet.insert(y);
                if !out && plan.processes.iter().any(|s| s.outputs.contains_key(k)) {
                    b.entities[id].attrs["infinity_settings"]["percentage"] =
                        serde_json::json!(0.5);
                }
            } else if out {
                let tail = p.step(W, 1);
                b.belt(tail, E)?;
                b.tag(tail, k);
                if twin {
                    let merge = tail.step(W, 1);
                    b.belt(merge, E)?;
                    b.reserved.insert(merge.step(W, 1));
                    for d in [S, N] {
                        bus.add(Flow::new(k, part * 0.5, merge, d), P(0, 0), false);
                    }
                } else {
                    bus.add(Flow::new(k, part, tail, E), P(0, 0), false);
                }
            } else {
                bus.add(
                    Flow::new(k, rows.get(i as usize).map_or(part, |v| v.1), p, E),
                    P(0, 0),
                    true,
                );
            }
        }
    }
    Ok(())
}

fn input_banks(plan: &Plan, b: &mut Board, size: P, bus: &mut Bus, individual: bool, heated: bool) -> Answer<()> {
    if individual {
        // Searching for a block of consecutive inlets can fail after earlier
        // materials have claimed ports. Retry from the original reservations.
        let mut candidate = b.clone();
        let mut dedicated = bus.clone();
        if allocate_banks(plan, &mut candidate, size, &mut dedicated, false, true, heated).is_ok() {
            *b = candidate;
            *bus = dedicated;
            return Ok(());
        }
    }
    allocate_banks(plan, b, size, bus, false, false, heated)
}

pub fn place(job: &Job, plan: &Plan, cells: &[Cell], trial: usize) -> Answer<Draft> {
    with_frontage(job, plan, cells, trial, false)
}

pub(crate) fn with_frontage(job: &Job, plan: &Plan, cells: &[Cell], trial: usize, heated: bool) -> Answer<Draft> {
    let mut b = Board::default();
    let mut bus = Bus {
        margin: crate::cell::branch_margin(job, plan, trial),
        ..Bus::default()
    };
    let joint = !data().heating.contains(&plan.surface) && trial % 8 != 7;
    let mut cores;
    let cells = if joint {
        cores = crate::pack::cores(cells);
        crate::discharge::prepare(&mut cores, plan, job)?;
        cores.as_slice()
    } else {
        cells
    };
    let (offsets, size) = if joint {
        let sockets = |rates: &Rates, out: bool| {
            rates
                .iter()
                .map(|(k, &rate)| {
                    let n = port_count(k, rate) as i32;
                    if out && rate > data().belt_rate(k) * 0.5 + EPS || data().is_fluid(k) {
                        n * 3
                    } else {
                        n
                    }
                })
                .sum::<i32>()
                + 2
        };
        let min_h = sockets(&plan.inputs_s, false)
            .max(sockets(&plan.outputs_s, true))
            .max(5);
        crate::pack::arrange(job, plan, cells, trial, min_h, &depth(plan))?
    } else {
        pack(job, plan, cells, trial)?
    };
    let shared = data().heating.contains(&plan.surface)
        && crate::heat::spacing(trial) == crate::heat::Spacing::Shared;
    for (c, &offset) in cells.iter().zip(&offsets) {
        if shared {
            crate::heat::append_shared(&mut b, &c.board, offset)?;
        } else {
            b.append(&c.board, offset)?;
        }
        for t in &c.inputs {
            bus.add(t.clone(), offset, false);
        }
        for t in &c.outputs {
            bus.add(t.clone(), offset, true);
        }
    }
    if data().heating.contains(&plan.surface) {
        crate::heat::reserve(&mut b, size, plan, trial, job)?;
    }
    let individual = trial % 4 >= 2
        && !job
            .constraints
            .get("minimum_input_belts")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        && data().heating.contains(&plan.surface);
    input_banks(plan, &mut b, size, &mut bus, individual, heated)?;
    allocate_banks(plan, &mut b, size, &mut bus, true, false, heated)?;
    if joint && trial.is_multiple_of(2) {
        crate::towers::assign(&mut b, size, &[], plan, cells, &offsets, trial)?;
    }
    let links = flow::connect(bus, &mut b, size)?;
    if joint && !trial.is_multiple_of(2) {
        crate::towers::assign(&mut b, size, &links, plan, cells, &offsets, trial)?;
    }
    if links.len() >= 256 && !data().heating.contains(&plan.surface) {
        crate::power::reserve(&mut b, size, job, &links)?;
    }
    Ok(Draft {
        b,
        size,
        links,
        offsets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_consumers_can_share_a_heated_pair_of_inlets() {
        let job = Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]}"#).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut b = Board::default();
        let mut bus = Bus::default();
        let demand = plan.inputs_s["iron-plate"];
        for y in [2, 3, 7, 8] {
            bus.add(Flow::new("iron-plate", demand / 4., P(8, y), E), P(0, 0), false);
        }
        input_banks(&plan, &mut b, P(12, 12), &mut bus, true, true).unwrap();
        let sources = &bus.sources["iron-plate"];
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].pin.p, sources[0].pin.p.step(S, 1));
        assert!(sources.iter().all(|v| (v.rate - demand / 2.).abs() < EPS));
    }

    #[test]
    fn crowded_edge_reuses_feeds_without_duplicating_previous_ports() {
        let job =
            Job::parse(r#"{"per_min":{"iron-gear-wheel":180},"raw":["iron-plate"]}"#).unwrap();
        let mut plan = crate::plan::for_layout(&job).unwrap();
        plan.inputs_s.insert("water".into(), 10.);
        let demand = plan.inputs_s["iron-plate"];
        let mut b = Board::default();
        let mut bus = Bus::default();
        for y in 0..3 {
            bus.add(
                Flow::new("iron-plate", demand / 3., P(5, y), E),
                P(0, 0),
                false,
            );
        }
        input_banks(&plan, &mut b, P(8, 3), &mut bus, true, false).unwrap();
        assert_eq!(b.ports.len(), 2);
        assert_eq!(bus.sources["iron-plate"].len(), 1);
        assert_eq!(bus.sources["iron-plate"][0].rate, demand);
        assert_eq!(bus.sinks["iron-plate"].len(), 3);
    }
}
