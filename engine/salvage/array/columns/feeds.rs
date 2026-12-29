//! Cut the raw feeds and the mixed collectors independently. Each input
//! serves consecutive pickups on one face. Only a shared input has a fork.

use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug)]
struct Feed {
    from: usize,
    to: usize,
    shared: bool,
}

impl Feed {
    fn belts(self) -> i32 {
        if self.shared {
            1
        } else {
            2
        }
    }
}

fn partition(rows: usize, inputs: i32, middle: bool) -> Vec<Feed> {
    let mut used = 0;
    let mut from = 0;
    let mut cuts = Vec::new();
    let count = (inputs + 1) / 2;
    for i in 0..count {
        let shared = inputs % 2 != 0 && i == if middle { count / 2 } else { 0 };
        used += if shared { 1 } else { 2 };
        let ideal = (rows * used as usize + inputs as usize / 2) / inputs as usize;
        let to = ideal.clamp(from + 1, rows - (count - i - 1) as usize);
        cuts.push(Feed { from, to, shared });
        from = to;
    }
    cuts
}

fn front(
    b: &mut Board,
    row: i32,
    left: i32,
    right: i32,
    crossing: Option<(i32, i32)>,
    shared: bool,
    material: &str,
) -> Answer<()> {
    // The right-hand service belt passes the collector in a single span.
    let start = if shared {
        let p = P(-1, row + 1);
        b.add(crate::salvage::junction::SPLITTER, p, E, json!({}))?;
        b.tag(p, material);
        0
    } else {
        -1
    };
    east(b, row + 1, start, left, material)?;
    if let Some((entrance, exit)) = crossing {
        let a = P(entrance, row);
        let z = P(exit, row);
        east(b, row, start, a.0, material)?;
        b.underground(a, z, E, 1)?;
        b.tag(a, material);
        b.tag(z, material);
        east(b, row, z.0 + 1, right, material)?;
    } else {
        east(b, row, start, right, material)?;
    }
    Ok(())
}

fn towers(b: &mut Board, machines: &[Machine], x: i32, y: i32) -> Answer<()> {
    let reach = crate::catalog::data().beacon.reach;
    let mut sites = (y - reach - 2..=y + reach + 2)
        .map(|level| P(x, level))
        .filter(|&p| square(p, 3).all(|q| b.get(q).is_none() && !b.reserved.contains(&q)))
        .filter(|&p| {
            machines.iter().all(|m| {
                m.footprint()
                    .any(|tile| (tile.0 - p.0).abs().max((tile.1 - p.1).abs()) <= reach + 1)
            })
        })
        .collect::<Vec<_>>();
    sites.sort_by_key(|p| ((p.1 - y).abs(), p.1));
    if let Some(p) = sites.first() {
        b.beacon(*p)?;
        return Ok(());
    }
    Err("跨排进料带旁的插件塔无法覆盖整列回收机".into())
}

/// Independent cuts leave a single crossing at each interior boundary.
/// The product turns east once and the input always faces south at a hand.
pub(super) fn place(
    rack: &mut Rack,
    net: &Network<'_>,
    spec: &Columns,
    groups: &[Vec<usize>],
    inputs: i32,
) -> Answer<(Vec<P>, i32)> {
    let banks = groups.len();
    let op = net.root;
    let P(w, h) = crate::catalog::data().machines[&op.machine].size_at(E);
    if w != 4 || h != 2 || spec.underpass || inputs < 1 {
        return Err("跨排进料需要独立的混料带出口".into());
    }
    let n = spec.pairs as usize;
    let count = n * banks;
    let feeds = partition(count, inputs, spec.phase % 2 == 1);
    let hands = super::super::super::production::pickups(op, spec.beacons, h);
    let intake = crate::catalog::data().belt_rate(net.feed);
    let supply = feeds
        .iter()
        .map(|f| ((f.to - f.from) as f64 * hands.rate).min(f64::from(f.belts()) * intake))
        .sum::<f64>();
    if supply + EPS < op.runs_s || feeds.iter().any(|f| f.from == f.to) {
        return Err("跨排进料不足以供应全部回收机".into());
    }
    let common = i32::from(spec.common_output);
    let arm = i32::from(spec.output_arms);
    let b = &mut rack.board;
    let center = w + 2 + 3 * spec.beacons as i32 + arm;
    let left = center - w - 2 - arm;
    let right = center + w + 2 + 2 * arm + common;
    let mut y = common;
    let mut rows = Vec::new();
    let mut ports = Vec::new();
    let mut cuts = Vec::new();
    for i in 0..count {
        if i != 0 && i % n == 0 {
            cuts.push(y);
            y += 1 + i32::from(spec.separates(i / n - 1));
        }
        if let Some(f) = feeds.iter().find(|f| f.from == i) {
            // Automatic discharge on a split-width rack runs along both
            // outer lanes. The raw inlet must cross the entire interval.
            let crossing = (i % n != 0 || spec.common_output).then(|| {
                if spec.output_arms && !spec.separates(i / n) {
                    (center - 2, center + 3)
                } else {
                    (center - 1, center + 1 + arm + common)
                }
            });
            front(b, y, left, right, crossing, f.shared, net.feed)?;
            ports.push(y);
            rack.slots.push(y);
            if !f.shared {
                rack.slots.push(y + 1);
            }
            y += 1;
        }
        rows.push(y);
        y += h;
    }
    cuts.push(y);
    let mut ends = Vec::new();
    if spec.common_output {
        ends.push(P(center + 1, 0));
    }
    for (bank, &edge) in cuts.iter().enumerate() {
        let tip = P(center + arm, edge);
        let split = spec
            .separates(bank)
            .then(|| output::Split::pair(net, groups, bank, spec))
            .transpose()?;
        let mut lefts = Vec::new();
        let mut rights = Vec::new();
        let mut mouths = BTreeSet::new();
        for (j, &row) in rows[bank * n..(bank + 1) * n].iter().enumerate() {
            let first = P(center - w / 2 - arm, row + h / 2);
            let other = first + P(w + 1 + 3 * arm + common, 0);
            let [a, z] = if let Some([l, r]) = &split {
                let a = Machine {
                    pos: first,
                    direction: E,
                    mirrored: false,
                };
                let z = Machine {
                    pos: other,
                    direction: W,
                    mirrored: true,
                };
                l.install(b, a, op, false)?;
                r.install(b, z, op, !spec.common_output)?;
                mouths.insert(P(center + 1, row));
                [a, z]
            } else if spec.output_arms {
                let a = Machine {
                    pos: first,
                    direction: E,
                    mirrored: true,
                };
                let z = Machine {
                    pos: other,
                    direction: W,
                    mirrored: false,
                };
                if a.outlet().lane(S) != crate::contacts::Lane::Right {
                    return Err("自动落料与汇流车道重合".into());
                }
                mouths.insert(a.process(b, op)?);
                mouths.insert(z.process(b, op)?);
                [a, z]
            } else {
                let [a, z] = opposed(b, first, other, tip, row).ok_or("跨排回收机出料口错位")?;
                mouths.insert(a.process(b, op)?);
                mouths.insert(z.process(b, op)?);
                [a, z]
            };
            if spec.balance_feeds {
                let index = bank * n + j;
                let (id, feed) = feeds
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.from <= index && index < f.to)
                    .ok_or("回收列缺少进料分配")?;
                for (side, pose) in [a, z].iter().enumerate() {
                    let rail = 2 * id + side;
                    let arm_limit_s =
                        split
                            .as_ref()
                            .map(|p| p[side].capacity(op))
                            .unwrap_or_else(|| {
                                super::super::super::production::lane_rate()
                                    / op.outputs.values().sum::<f64>()
                            });
                    let i = b.occ[&pose.pos];
                    b.entities[i].recovery =
                        Some(std::sync::Arc::new(crate::salvage::Role::Rail {
                            rail,
                            order: index - feed.from,
                            inlet_s: intake * f64::from(feed.belts()) / 2.,
                            arm_limit_s,
                            installed: op.speed,
                            capacity_s: op.capacity(spec.beacons).min(arm_limit_s),
                        }));
                }
            }
            lefts.push(a);
            rights.push(z);
        }
        let start = mouths.first().unwrap().1;
        if spec.common_output {
            // Each short arm owns one outer lane. After the right turn the
            // eastern stream occupies the southern lane, leaving the northern
            // side open for the western stream to enter at the next tile.
            down(b, center, start + 1, edge, "")?;
            down(b, center + 2, start + 1, edge + 1, "")?;
            b.belt(P(center, edge), E)?;
            b.underground(P(center + 1, edge), P(center + 3, edge), E, 1)?;
            b.belt(P(center + 4, edge), S)?;
            east(b, edge + 1, center + 2, center + 5, "")?;
            if bank + 1 < banks {
                b.underground(P(center + 1, edge + 1), P(center + 1, edge - 1), N, 1)?;
            }
        } else if spec.output_arms && split.is_none() {
            // Preserve the feed rails on both sides. The west stream uses
            // the outside lane of the turn before the east bank side-loads.
            down(b, center - 1, start, edge, "")?;
            down(b, center + 2, start, edge, "")?;
            east(b, edge, center - 1, center + 3, "")?;
        } else {
            down(b, tip.0, start, edge, "")?;
        }
        if split.is_some() && !spec.common_output {
            rack.bypass.insert(edge);
            down(b, center, start + 1, edge + 1, "")?;
            east(b, edge + 1, center, center + 1, "")?;
            let marks = b
                .entities
                .iter()
                .filter(|e| {
                    e.pos.1 >= start
                        && e.pos.1 < edge
                        && [center - 1, center + 2].contains(&e.pos.0)
                })
                .filter_map(|e| Some((e.stroke()?.drop.tile, e.cargo.clone())))
                .collect::<Vec<_>>();
            for (point, items) in marks {
                if b.get(point).is_none_or(|e| !e.name.ends_with("belt")) {
                    return Err("双臂分料缺少落点".into());
                }
                for k in items {
                    b.tag(point, &k);
                }
            }
        } else if !spec.common_output {
            for p in mouths {
                for k in op.outputs.keys() {
                    b.tag(p, k);
                }
            }
        }
        if spec.beacons > 0 {
            let level = (rows[bank * n] + rows[(bank + 1) * n - 1] + h) / 2;
            towers(b, &lefts, left - 2, level)?;
            towers(b, &rights, right + 2, level)?;
        }
        ends.push(if spec.common_output {
            P(center + 5, edge + 1)
        } else if spec.output_arms && split.is_none() {
            P(center + 3, edge)
        } else {
            tip
        });
    }
    if spec.common_output {
        for y in 1..=rows[count - 1] {
            let at = P(center + 1, y);
            if b.get(at).is_none() {
                b.belt(at, N)?;
            }
        }
        let labels = b
            .entities
            .iter()
            .filter(|e| [center - 1, center + 3].contains(&e.pos.0))
            .filter_map(|e| Some((e.stroke()?.drop.tile, e.cargo.clone())))
            .collect::<Vec<_>>();
        for (p, items) in labels {
            if b.get(p).is_none_or(|e| !e.name.ends_with("belt")) {
                return Err("共用出料带缺少落点".into());
            }
            for k in items {
                b.tag(p, &k);
            }
        }
    }
    for (f, &lead) in feeds.iter().zip(&ports) {
        for (x, direction, step) in [(left, W, 1), (right, E, -1)] {
            let mut domains = Vec::new();
            for (j, &row) in rows[f.from..f.to].iter().enumerate() {
                let spare = if f.from + j + 1 == f.to {
                    0
                } else {
                    h - hands.count
                };
                for k in 0..hands.count {
                    domains.push(
                        (0..=spare)
                            .map(|offset| P(x + step, row + k + offset))
                            .collect(),
                    );
                }
            }
            let pivots = crate::inserters::adjacent(&domains);
            let end = pivots.last().ok_or("跨排进料缺少机械臂")?.1 + 1;
            if b.get(P(x, end)).is_some() {
                return Err("进料带末端不能向下一条进料带侧装".into());
            }
            down(b, x, lead + i32::from(x == left), end, net.feed)?;
            b.reserved.insert(P(x, end));
            for at in pivots {
                b.add(BULK, at, direction, json!({}))?;
                b.tag(at, net.feed);
            }
        }
    }
    // Cross the rail with the mixed belt to preserve every pickup tile.
    for end in &mut ends {
        let edge = right + if spec.beacons > 0 { 4 } else { 1 };
        for y in end.1..=end.1 + i32::from(rack.bypass.contains(&end.1)) {
            if (right..edge).any(|x| b.get(P(x, y)).is_some() || b.reserved.contains(&P(x, y))) {
                east(b, y, end.0, right - 1, "")?;
                b.underground(P(right - 1, y), P(edge, y), E, 1)?;
            } else if spec.output_arms {
                east(b, y, end.0, edge + 1, "")?;
            }
        }
        if spec.output_arms
            || b.get(P(edge, end.1))
                .is_some_and(|e| e.name.ends_with("underground-belt"))
        {
            end.0 = edge + 1;
        }
    }
    for e in b.entities.iter().filter(|e| e.recipe == op.recipe) {
        if crate::towers::coverage_on(b, e.pos, e.size) < spec.beacons {
            return Err("回收列缺少插件塔覆盖".into());
        }
    }
    Ok((ends, y + 1 + i32::from(spec.separates(banks - 1))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_feed_owns_disjoint_complete_faces() {
        for rows in 2..=40 {
            for inputs in 1..=2 * rows as i32 {
                for mid in [true, false] {
                    let feeds = partition(rows, inputs, mid);
                    assert_eq!(feeds.iter().map(|f| f.belts()).sum::<i32>(), inputs);
                    assert!(feeds.iter().all(|f| f.from < f.to));
                    assert_eq!(
                        feeds.iter().flat_map(|f| f.from..f.to).collect::<Vec<_>>(),
                        (0..rows).collect::<Vec<_>>()
                    );
                }
            }
        }
    }
}
