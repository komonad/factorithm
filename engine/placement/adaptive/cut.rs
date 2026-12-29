//! Integer compaction along one axis with fixed orthogonal coordinates.
//! A threshold vertex denotes displacement >= k. Infinite-capacity arcs
//! enforce separations. A net pays once per grid line it crosses.
use super::super::{topology::Origin, Topology};
use super::{Answer, Plan};
use crate::board::P;
use std::collections::BTreeMap;
use crate::solver::shift::{Axis, Cut};

struct Window<'a, 'b> {
    topology: &'a Topology<'b>,
    plan: &'a Plan,
    radius: i32,
    friction: i64,
}

impl Window<'_, '_> {
    fn compact(
        &self,
        axis: Axis,
        offsets: &mut [P],
        size: P,
        shrink: i32,
        beacons: &mut [P],
    ) -> bool {
        let t = self.topology;
        let along = |p| axis.along(p);
        let horizontal = matches!(axis, Axis::X);
        let mut g = Cut::new(t.shelves.len() + beacons.len(), self.radius);
        let mut index = vec![None; t.g.blocks.len()];
        let mut profiles = Vec::<BTreeMap<i32, (i32, i32)>>::new();
        let mut fluids = BTreeMap::<&str, Vec<(Option<usize>, i32)>>::new();
        let limit = along(size) - shrink;
        for (i, &id) in t.shelves.iter().enumerate() {
            let c = &t.g.blocks[id].cell;
            index[id] = Some(i);
            let mut profile = BTreeMap::<i32, (i32, i32)>::new();
            for p in c
                .board
                .occ
                .keys()
                .chain(&c.board.reserved)
                .copied()
                .chain(c.inputs.iter().map(|f| f.pin.before()))
                .chain(c.outputs.iter().map(|f| f.pin.next()))
                .chain(
                    c.board
                        .terminals
                        .values()
                        .flatten()
                        .flat_map(|p| p.neighbors()),
                )
            {
                let point = p + offsets[id];
                let x = along(point);
                let e = profile.entry(axis.other(point)).or_insert((x, x));
                e.0 = e.0.min(x);
                e.1 = e.1.max(x);
            }
            let left = profile.values().map(|r| r.0).min().unwrap();
            let right = profile.values().map(|r| r.1).max().unwrap();
            let (start, end) = if horizontal { (3, 4) } else { (2, 2) };
            let lower = (start - left).min(0);
            let upper = (along(size) - end - 1 - right).max(0) - shrink;
            g.restrict(i, lower, upper);
            g.net(&[(Some(i), 0), (None, 0)], self.friction);
            for (j, prior) in profiles.iter().enumerate() {
                let mut forward = i32::MAX;
                let mut backward = i32::MAX;
                for (&line, &(a, z)) in &profile {
                    if let Some(&(l, h)) = prior.get(&line) {
                        forward = forward.min(a - h - 1);
                        backward = backward.min(l - z - 1);
                    }
                }
                if forward == i32::MAX {
                    continue;
                }
                let keep = if horizontal { 1 } else { 3 };
                if forward >= 0 {
                    g.separate(j, i, (forward - keep).max(0));
                } else if backward >= 0 {
                    g.separate(i, j, (backward - keep).max(0));
                } else {
                    g.separate(i, j, 0);
                    g.separate(j, i, 0);
                }
            }
            profiles.push(profile);
            for (name, points) in &c.board.terminals {
                for &p in points {
                    fluids
                        .entry(name)
                        .or_default()
                        .push((Some(i), along(p + offsets[id])));
                }
            }
        }
        // Retain the relative reach of each witnessed machine/beacon pair.
        // The beacon variables can move with the rows that depend on them.
        for (k, &p) in beacons.iter().enumerate() {
            let j = t.shelves.len() + k;
            let center = along(p);
            let edge = i32::from(horizontal);
            g.restrict(j, 1 + edge - center, limit - 2 - edge - center);
            g.net(&[(Some(j), 0), (None, 0)], 1);
            for (i, &id) in t.shelves.iter().enumerate() {
                let c = &t.g.blocks[id].cell;
                for m in c.board.entities.iter().filter(|e| !e.recipe.is_empty()) {
                    let origin = m.pos + offsets[id] - P(m.size.0 / 2, m.size.1 / 2) - P(4, 4);
                    let end = origin + m.size + P(7, 7);
                    if (origin.0..=end.0).contains(&p.0) && (origin.1..=end.1).contains(&p.1) {
                        g.separate(i, j, center - along(origin));
                        g.separate(j, i, along(end) - center);
                    }
                }
                for line in axis.other(p) - 1..=axis.other(p) + 1 {
                    if let Some(&(lo, hi)) = profiles[i].get(&line) {
                        if hi < center - 1 {
                            g.separate(i, j, center - 2 - hi);
                        } else if lo > center + 1 {
                            g.separate(j, i, lo - 2 - center);
                        } else {
                            g.separate(i, j, 0);
                            g.separate(j, i, 0);
                        }
                    }
                }
            }
            for (k2, &q) in beacons[..k].iter().enumerate() {
                if (axis.other(q) - axis.other(p)).abs() >= 3 {
                    continue;
                }
                let i = t.shelves.len() + k2;
                let gap = (along(q) - center).abs() - 3;
                if gap < 0 {
                    return false;
                }
                if along(q) < center {
                    g.separate(i, j, gap);
                } else {
                    g.separate(j, i, gap);
                }
            }
        }
        for path in &t.paths {
            let source = match path.start {
                Origin::Local(a) => (
                    index[a.owner],
                    along(t.g.source(a).pin.next() + offsets[a.owner]),
                ),
                Origin::External(_) => {
                    if horizontal {
                        (None, 1)
                    } else {
                        continue;
                    }
                }
            };
            let z = path.end;
            let target = if let Some(i) = index[z.owner] {
                (Some(i), along(t.g.sink(z).pin.before() + offsets[z.owner]))
            } else if horizontal {
                (None, limit - 2)
            } else {
                continue;
            };
            g.net(
                &[source, target],
                (12. * path.weight).round().max(1.) as i64,
            );
        }
        for (name, mut pts) in fluids {
            if horizontal && self.plan.inputs_s.contains_key(name) {
                pts.push((None, 0));
            }
            if horizontal && self.plan.outputs_s.contains_key(name) {
                pts.push((None, limit - 1));
            }
            g.net(&pts, 12);
        }
        let Some(shifts) = g.solve() else {
            return false;
        };
        for (p, &x) in beacons.iter_mut().zip(&shifts[t.shelves.len()..]) {
            *p = *p + axis.delta(x);
        }
        for (&id, x) in t.shelves.iter().zip(shifts) {
            offsets[id] = offsets[id] + axis.delta(x);
        }
        true
    }
}

pub(in crate::placement) fn refine(
    t: &Topology,
    plan: &Plan,
    offsets: &mut [P],
    size: &mut P,
    config: &serde_json::Value,
) -> Answer<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Spec {
        radius: i32,
        friction: i64,
        shrink: bool,
        vertical: bool,
        beacons: Vec<[i32; 2]>,
    }
    let spec: Spec = serde_json::from_value(config.clone()).map_err(|_| "单元移动参数无效")?;
    let mut beacons = spec
        .beacons
        .into_iter()
        .map(|[x, y]| P(x, y))
        .collect::<Vec<_>>();
    if !(1..=4).contains(&spec.radius)
        || !(1..=32).contains(&spec.friction)
        || t.shelves.len() > 128
        || beacons.len() > 640
        || beacons.iter().any(|p| !p.inside(*size))
    {
        return Err("单元移动超出布局窗口".into());
    }
    let w = Window {
        topology: t,
        plan,
        radius: spec.radius,
        friction: spec.friction,
    };
    let before = offsets.to_vec();
    let old = *size;
    let shrink = i32::from(spec.shrink);
    if w.compact(Axis::X, offsets, *size, shrink, &mut beacons) {
        size.0 -= shrink;
    } else if shrink > 0 {
        w.compact(Axis::X, offsets, *size, 0, &mut beacons);
    }
    if spec.vertical {
        w.compact(Axis::Y, offsets, *size, 0, &mut beacons);
    }
    if before == offsets && *size == old {
        return Err("分离约束下单元位置未变化".into());
    }
    Ok(())
}
