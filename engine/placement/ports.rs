//! Match unordered product slots and exchangeable feeds by directed distance.

use super::topology::{junction, Origin};
use super::{Answer, Board, Endpoint, Graph, Pin, Settings, Topology, P};
use std::collections::BTreeMap;

fn mixed_source(g: &Graph, id: usize) -> bool {
    g.edges
        .iter()
        .any(|(a, z)| z.owner == id && g.blocks[a.owner].details["mix"].as_bool() == Some(true))
}

fn meter_length(g: &Graph, id: usize) -> i32 {
    let block = &g.blocks[id];
    if block.cell.inputs.len() == 2 && !mixed_source(g, id) && block.details["settle"] != true {
        1
    } else {
        2
    }
}

// The approach to a product belt may be on either side. A belt pointing
// into that strip from an adjacent pickup row would also discharge into it.
fn fits_meter(b: &Board, size: P, y: i32, length: i32, product: &str) -> bool {
    use crate::board::{E, N, S};
    (size.0 - 1 - length..size.0 - 1).all(|x| {
        let p = P(x, y);
        x > 0
            && b.get(p).is_none()
            && !b.reserved.contains(&p)
            && [E, N, S].into_iter().all(|d| {
                b.get(p.step(d, -1)).is_none_or(|e| {
                    e.d != d
                        || e.attrs["type"] == "input"
                        || !(e.name.ends_with("belt") || e.name.ends_with("splitter"))
                        || e.cargo.iter().all(|v| v.split('|').all(|k| k == product))
                })
            })
    })
}

pub(super) fn fold(g: &mut Graph, id: usize, width: i32, offsets: &mut [P]) -> Answer<()> {
    let mixed = mixed_source(g, id);
    let run = meter_length(g, id);
    let block = &mut g.blocks[id];
    let c = &mut block.cell;
    if !c.board.terminals.is_empty() {
        return Ok(());
    }
    let item = c.inputs.first().ok_or("出口缺少来料")?.name.clone();
    match c.inputs.as_mut_slice() {
        [a, z] => {
            a.pin = Pin::new(P(0, 0), crate::board::S);
            z.pin = Pin::new(P(0, 0), crate::board::N);
            if mixed {
                block.details["settle"] = serde_json::json!(true);
            }
        }
        [a] => {
            a.pin = Pin::new(P(0, 0), crate::board::E);
        }
        _ => return Err("出口需要一条整带或两条单车道".to_owned()),
    };
    c.board = Board::default();
    for x in 0..run {
        let p = P(x, 0);
        c.board.belt(p, crate::board::E)?;
        c.board.tag(p, &item);
    }
    c.board.port(P(run, 0), &item, true)?;
    c.origin = P::default();
    c.size = P(run + 1, 1);
    offsets[id].0 = width - run - 1;
    Ok(())
}

pub(super) fn estimate(a: Pin, z: Pin) -> i32 {
    let delta = z.p - a.p;
    let dot = |d| {
        let dir = P::default().step(d, 1);
        dir.0 * delta.0 + dir.1 * delta.1
    };
    let bend = if a.d != z.d {
        2
    } else if dot((a.d + 1) % 4) != 0 {
        4
    } else {
        0
    };
    a.p.distance(z.p) + 7 * i32::from(dot(a.d) <= 0) + 5 * i32::from(dot(z.d) <= 0) + bend
}

/// Rectangular assignment by shortest augmenting paths. Visiting free slots
/// last on equal costs makes symmetric pin groups deterministic.
pub(super) fn assign(cost: &[Vec<i64>]) -> Option<Vec<usize>> {
    let n = cost.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let m = cost[0].len();
    if m < n || cost.iter().any(|row| row.len() != m) {
        return None;
    }
    let mut u = vec![0i64; n];
    let mut v = vec![0i64; m];
    let mut assigned = vec![None; n];
    let mut owner = vec![None; m];
    for start in 0..n {
        let mut remain = (0..m).rev().collect::<Vec<_>>();
        let mut pred = vec![start; m];
        let mut dist = vec![i64::MAX; m];
        let mut seen = Vec::new();
        let mut row = start;
        let mut price = 0i64;
        let mut col = loop {
            let mut next = None;
            let mut best = i64::MAX;
            for (i, &j) in remain.iter().enumerate() {
                let d = price + cost[row][j] - u[row] - v[j];
                if d < dist[j] {
                    dist[j] = d;
                    pred[j] = row;
                }
                if dist[j] < best || dist[j] == best && owner[j].is_none() {
                    best = dist[j];
                    next = Some(i);
                }
            }
            price = best;
            let j = remain.swap_remove(next?);
            seen.push(j);
            if let Some(i) = owner[j] {
                row = i;
            } else {
                break j;
            }
        };
        u[start] += price;
        for j in seen {
            let delta = price - dist[j];
            v[j] -= delta;
            if let Some(i) = owner[j] {
                u[i] += delta;
            }
        }
        loop {
            let i = pred[col];
            owner[col] = Some(i);
            if let Some(old) = assigned[i].replace(col) {
                col = old;
            } else {
                break;
            }
        }
    }
    assigned.into_iter().collect()
}

pub(super) fn goals(
    t: &Topology,
    f: &Settings,
    b: &mut Board,
    size: P,
    offsets: &mut [P],
) -> Answer<()> {
    assign_slots(t, f, b, size, offsets)?;
    for &id in &t.goals {
        b.append(&t.g.blocks[id].cell.board, offsets[id])?;
    }
    Ok(())
}

pub(super) fn assign_slots(
    t: &Topology,
    f: &Settings,
    b: &Board,
    size: P,
    offsets: &mut [P],
) -> Answer<()> {
    if t.goals.is_empty() {
        return Ok(());
    }
    let g = t.g;
    // A single compact belt meter occupies one row. A vertical source
    // needs its next tile for the elbow, including a turn on the boundary.
    if let &[id] = t.goals.as_slice() {
        let goal = &g.blocks[id].cell;
        if f.free_outputs
            && f.compact_sinks
            && goal.inputs.len() == 1
            && goal.board.terminals.is_empty()
        {
            if let Some(&(a, _)) = g.edges.iter().find(|(_, z)| z.owner == id) {
                let start = g.source(a).pin.shift(offsets[a.owner]);
                let exit = start.next();
                if g.blocks[a.owner].quarter_turns != 0
                    && start.d.is_multiple_of(2)
                    && exit.inside(size)
                    && exit.0 < size.0 - 3
                    && fits_meter(b, size, exit.1, meter_length(g, id), &goal.inputs[0].name)
                    && (exit.0..size.0).all(|x| {
                        let p = P(x, exit.1);
                        b.get(p).is_none() && !b.reserved.contains(&p)
                    })
                {
                    offsets[id] = P(size.0 - 1, exit.1);
                    return Ok(());
                }
            }
        }
    }
    let mut ranks = Vec::new();
    let mut anchors = Vec::new();
    let mut meters = Vec::new();
    for (i, &id) in t.goals.iter().enumerate() {
        let mut profile = Vec::new();
        let cell = &g.blocks[id].cell;
        let &(end, _, _) = cell
            .board
            .ports
            .iter()
            .find(|(_, _, out)| *out)
            .ok_or("目标单元缺少输出口")?;
        anchors.push(P(size.0 - 1, 0) - end);
        meters.push(if f.compact_sinks && cell.board.terminals.is_empty() {
            Some((
                meter_length(g, id),
                cell.inputs.first().ok_or("出口缺少来料")?.name.as_str(),
            ))
        } else {
            None
        });
        if f.free_outputs {
            for path in &t.paths {
                if path.end.owner != id {
                    continue;
                }
                if let Origin::Local(a) = path.start {
                    profile.push(
                        g.source(a).pin.p.1 + offsets[a.owner].1 - g.sink(path.end).pin.p.1 + end.1,
                    );
                }
            }
            for k in cell.board.terminals.keys() {
                if let Some(pipes) = b.terminals.get(k) {
                    profile.extend(pipes.iter().map(|p| p.1));
                }
            }
        }
        if profile.is_empty() {
            profile.push(((2 * i + 1) * size.1 as usize / (2 * t.goals.len())) as i32);
        }
        ranks.push(profile);
    }
    const BLOCKED: i64 = 1 << 40;
    let cost = |i: usize, y: i32| {
        if meters[i].is_some_and(|(n, k)| !fits_meter(b, size, y, n, k)) {
            return BLOCKED;
        }
        let profile = &ranks[i];
        let d = profile.iter().map(|v| i64::from(*v - y));
        let sum = d.clone().sum::<i64>().abs();
        100 * d.map(i64::abs).sum::<i64>() + 18 * sum / profile.len() as i64
    };
    let mut best: Option<(i64, Vec<i32>)> = None;
    for shift in 0..4 {
        let slots = (2 + shift..size.1 - 2).step_by(4).collect::<Vec<_>>();
        if slots.len() < t.goals.len() {
            continue;
        }
        let costs = (0..t.goals.len())
            .map(|i| slots.iter().map(|&y| cost(i, y)).collect())
            .collect::<Vec<_>>();
        let Some(assignment) = assign(&costs) else {
            continue;
        };
        let mut rows = assignment.iter().map(|&j| slots[j]).collect::<Vec<_>>();
        let mut indices = (0..rows.len()).collect::<Vec<_>>();
        indices.sort_by_key(|&i| ranks[i].len());
        for i in indices {
            let Some(row) = (2..size.1 - 2)
                .filter(|&y| {
                    rows.iter()
                        .enumerate()
                        .all(|(j, &v)| i == j || y.abs_diff(v) >= 4)
                })
                .min_by_key(|&y| (cost(i, y), y.abs_diff(rows[i])))
            else {
                continue;
            };
            rows[i] = row;
        }
        let score = rows.iter().enumerate().map(|(i, &y)| cost(i, y)).sum();
        if score >= BLOCKED {
            continue;
        }
        if best.as_ref().is_none_or(|s| s.0 > score) {
            best = Some((score, rows));
        }
    }
    let (_, rows) = best.ok_or("出口边没有足够空间")?;
    for (i, &id) in t.goals.iter().enumerate() {
        offsets[id] = anchors[i] + P(0, rows[i]);
    }
    Ok(())
}

/// Outputs of equal material and rate may exchange consumers. On one physical
/// machine, equal groups of discharge inserters may also exchange pin positions.
pub(super) fn match_pins(g: &mut Graph, offsets: &[P], use_fraction: f64) -> Answer<()> {
    let mut sources = BTreeMap::<(String, u64), Vec<usize>>::new();
    let mut pads = BTreeMap::<(usize, String, usize), Vec<usize>>::new();
    let mut starts = BTreeMap::new();
    let speed = crate::inserters::throughput(crate::board::STACK, "extract") * use_fraction;
    for (i, &(src, dst)) in g.edges.iter().enumerate() {
        let cell = &g.blocks[src.owner];
        let output = g.source(src);
        if junction(cell.kind) || output.name.contains('|') {
            continue;
        }
        starts.insert(src, dst);
        let rate = (output.rate * 1e9).round() as u64;
        sources
            .entry((output.name.clone(), rate))
            .or_default()
            .push(i);
        if cell.details["branches"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        {
            let count = ((output.rate / speed - 1e-12).ceil() as usize).max(1);
            pads.entry((src.owner, output.name.clone(), count))
                .or_default()
                .push(i);
        }
    }
    let mut targets = BTreeMap::<Endpoint, Vec<Pin>>::new();
    for path in Topology::new(g)?.paths {
        if let Origin::Local(src) = path.start {
            if let Some(&dst) = starts.get(&src) {
                targets
                    .entry(dst)
                    .or_default()
                    .push(g.sink(path.end).pin.shift(offsets[path.end.owner]));
            }
        }
    }
    for _ in 0..4 {
        let mut changed = false;
        for (group, swap_pin) in sources
            .values()
            .map(|v| (v, false))
            .chain(pads.values().map(|v| (v, true)))
        {
            if group.len() < 2 {
                continue;
            }
            let links = group.iter().map(|&i| g.edges[i]).collect::<Vec<_>>();
            let pins = links
                .iter()
                .map(|&(src, _)| g.source(src).pin)
                .collect::<Vec<_>>();
            let mut matrix = Vec::with_capacity(links.len());
            for (i, &(a, _)) in links.iter().enumerate() {
                let start = pins[i].shift(offsets[a.owner]);
                let mut costs = Vec::with_capacity(links.len());
                for &(_, z) in &links {
                    let leaves = targets.get(&z).ok_or("交换料带时没有可达的取料口")?;
                    let total: i64 = leaves.iter().map(|&p| i64::from(estimate(start, p))).sum();
                    costs.push((1_000_000 * total) / (leaves.len() as i64));
                }
                matrix.push(costs);
            }
            let permutation = assign(&matrix).ok_or("无法匹配料带目标")?;
            let gain = permutation
                .iter()
                .enumerate()
                .map(|(i, &j)| matrix[i][i] - matrix[i][j])
                .sum::<i64>();
            if gain <= 1 {
                continue;
            }
            for (i, &j) in permutation.iter().enumerate() {
                if swap_pin {
                    let a = links[j].0;
                    g.blocks[a.owner].cell.outputs[a.port].pin = pins[i];
                } else {
                    g.edges[group[i]].1 = links[j].1;
                }
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
    Ok(())
}

pub(super) fn rematch(t: &Topology, offsets: &[P], edges: &mut [(Endpoint, Endpoint)]) {
    let g = t.g;
    let mut groups = BTreeMap::<(&str, u64), Vec<usize>>::new();
    let mut targets = BTreeMap::<Endpoint, Vec<(Pin, f64)>>::new();
    for path in &t.paths {
        if let Origin::Local(a) = path.start {
            targets.entry(a).or_default().push((
                g.sink(path.end).pin.shift(offsets[path.end.owner]),
                path.share,
            ));
        }
    }
    for (i, &(a, _)) in edges.iter().enumerate() {
        let src = g.source(a);
        if !junction(g.blocks[a.owner].kind) && !src.name.contains('|') && targets.contains_key(&a)
        {
            groups
                .entry((&src.name, src.rate.to_bits()))
                .or_default()
                .push(i);
        }
    }
    for group in groups.into_values().filter(|v| v.len() > 1) {
        let starts = group.iter().map(|&i| edges[i].0).collect::<Vec<_>>();
        let ends = group.iter().map(|&i| edges[i].1).collect::<Vec<_>>();
        let costs = starts
            .iter()
            .map(|&a| {
                let start = g.source(a).pin.shift(offsets[a.owner]);
                starts
                    .iter()
                    .map(|id| {
                        let price = targets[id]
                            .iter()
                            .map(|&(pin, weight)| weight * f64::from(estimate(start, pin)))
                            .sum::<f64>();
                        (price * 1000.).round() as i64
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let Some(index) = assign(&costs) else {
            continue;
        };
        if index
            .iter()
            .enumerate()
            .map(|(i, &j)| costs[i][j] - costs[i][i])
            .sum::<i64>()
            < 0
        {
            for (i, &j) in index.iter().enumerate() {
                edges[group[i]].1 = ends[j];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn product_slots_exclude_foreign_end_feeds_and_side_feeds() {
        use crate::board::{E, S, W};
        for (p, d) in [(P(6, 4), E), (P(7, 3), S)] {
            let mut b = Board::default();
            b.belt(p, d).unwrap();
            b.tag(p, "iron-plate");
            let size = P(10, 10);
            assert!(!fits_meter(&b, size, 4, 2, "copper-plate"));
            assert!(fits_meter(&b, size, 4, 2, "iron-plate"));
            assert!(fits_meter(&b, size, 6, 2, "copper-plate"));
            b.tag(p, "coal");
            assert!(!fits_meter(&b, size, 4, 2, "iron-plate"));
            b.entities[b.occ[&p]].d = W;
            assert!(fits_meter(&b, size, 4, 2, "iron-plate"));
        }
    }
    #[test]
    fn fewer_outlets_than_slots() {
        let matrix = vec![vec![10, 9, 8], vec![30, 20, 4]];
        assert_eq!(assign(&matrix), Some(vec![1, 2]));
        assert_eq!(assign(&[vec![0], vec![1]]), None);
    }
}
