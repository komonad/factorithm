//! Shorten resolved fluid paths without joining independent pressure domains.
use crate::board::*;
use crate::plan::Job;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

mod graph;
mod surface;
pub(crate) use surface::expose;
mod reconnect;
pub(crate) use reconnect::Detours;
#[cfg(test)]
mod tests;

const END: &str = "pipe-to-ground";
const REACH: i32 = 10;

struct Edit<'a> {
    // Keep both ends and delete the interior. A source edit moves the first
    // boundary onto the row of the last, preserving the inlet column.
    path: &'a [P],
    tube: Option<Tunnel>,
    ends: usize,
}

fn source(b: &Board, p: P) -> bool {
    let Some(e) = b.get(p).filter(|e| e.name == FLUID) else {
        return false;
    };
    let Some((_, name, _)) = b.ports.iter().find(|(q, _, out)| *q == p && !*out) else {
        return false;
    };
    p.0 == 0
        && b.ports
            .iter()
            .filter(|(_, k, out)| !out && k == name)
            .count()
            == 1
        && e.attrs["infinity_settings"]["mode"] == "at-least"
        && !b.openings.contains_key(&p)
        && ![N, S]
            .into_iter()
            .any(|d| b.get(p.step(d, 1)).is_some_and(|a| a.name == FLUID))
        && !b
            .wires
            .iter()
            .any(|w| [w[0], w[2]].contains(&(b.occ[&p] + 1)))
}

fn offers<'a>(b: &Board, path: &'a [P], pairs: &BTreeMap<P, P>, edits: &mut Vec<Edit<'a>>) {
    let inlet = source(b, path[0]);
    let mut counts = vec![0];
    for (i, &p) in path.iter().enumerate() {
        let ends = counts[i] + usize::from(pairs.contains_key(&p));
        counts.push(ends);
        if inlet
            && i >= 2
            && p.0 == 1
            && b.get(p)
                .is_some_and(|e| e.name == "pipe" && e.cargo == b.get(path[0]).unwrap().cargo)
        {
            edits.push(Edit {
                path: &path[..=i],
                tube: None,
                ends,
            });
        }
    }
    if counts[path.len()] < 2 {
        return;
    }
    let indices = path
        .iter()
        .enumerate()
        .skip(1)
        .take(path.len() - 2)
        .map(|(i, &q)| (q, i))
        .collect::<BTreeMap<_, _>>();
    for i in 1..path.len().saturating_sub(2) {
        let a = path[i];
        let Some(d) = [N, E, S, W]
            .into_iter()
            .find(|&d| path[i - 1].step(d, 1) == a)
        else {
            continue;
        };
        // Both remaining surface edges must still face the two mouths.
        // A chord may bypass a bend but cannot introduce an extra pair.
        for n in 2..=REACH {
            let q = a.step(d, n);
            let Some(&j) = indices.get(&q).filter(|&&j| j >= i + 2) else {
                continue;
            };
            let ends = counts[j + 1] - counts[i];
            if ends >= 2 && q.step(d, 1) == path[j + 1] {
                edits.push(Edit {
                    path: &path[i..=j],
                    tube: Some(Tunnel {
                        a,
                        b: q,
                        d,
                        layer: 3,
                    }),
                    ends,
                });
            }
        }
    }
}

#[derive(Default)]
struct Space {
    pairs: BTreeMap<P, P>,
    axis: BTreeMap<(P, u8), P>,
    belts: BTreeMap<P, Vec<usize>>,
    heat: BTreeMap<P, usize>,
}

impl Space {
    fn read(b: &Board) -> Option<Self> {
        let mut map = Self::default();
        for (i, t) in b.tunnels.iter().enumerate() {
            if t.layer != 3 {
                for p in t.inside() {
                    if b.get(p)
                        .is_some_and(|e| matches!(e.name.as_str(), END | "pipe"))
                    {
                        map.belts.entry(p).or_default().push(i);
                    }
                }
                continue;
            }
            let n = t.a.distance(t.b);
            if !(2..=REACH).contains(&n) || t.a.step(t.d, n) != t.b {
                return None;
            }
            for (p, q, d) in [(t.a, t.b, (t.d + 2) % 4), (t.b, t.a, t.d)] {
                if !b.get(p).is_some_and(|e| e.name == END && e.d == d)
                    || map.pairs.insert(p, q).is_some()
                {
                    return None;
                }
            }
            for p in t.inside().chain([t.a, t.b]) {
                if map.axis.insert((p, t.d % 2), t.a).is_some() {
                    return None;
                }
            }
        }
        if map.pairs.len() != b.entities.iter().filter(|e| e.name == END).count() {
            return None;
        }
        map.heat = graph::heaters(b);
        Some(map)
    }

    fn allowed(&self, b: &Board, edit: &Edit, removed: &BTreeSet<P>) -> bool {
        let middle = &edit.path[1..edit.path.len() - 1];
        // A belt may span several corridors edited in this pass. Count
        // only obstructions that remain on the final surface.
        if middle
            .iter()
            .flat_map(|p| self.belts.get(p).into_iter().flatten())
            .any(|&i| {
                !b.tunnels[i].inside().any(|p| {
                    b.occ.contains_key(&p) && !middle.contains(&p) && !removed.contains(&p)
                })
            })
        {
            return false;
        }
        let Some(t) = &edit.tube else { return true };
        // Underground pipes pair along one axis. A perpendicular crossing
        // is independent, but a parallel mouth could intercept either end.
        if t.inside().chain([t.a, t.b]).any(|p| {
            b.tunnel_barriers.get(&p).is_some_and(|mask|mask&(1<<3)!=0) || self.axis
                .get(&(p, t.d % 2))
                .is_some_and(|owner| !edit.path.contains(owner))
        }) {
            return false;
        }
        if !self.heat.is_empty() {
            let contacts = |p| {
                square(p, 3)
                    .filter_map(|q| self.heat.get(&q).copied())
                    .collect::<BTreeSet<_>>()
            };
            let mut old = edit
                .path
                .iter()
                .filter(|p| self.pairs.contains_key(p))
                .map(|&p| contacts(p))
                .collect::<Vec<_>>();
            for p in [t.a, t.b] {
                let zones = contacts(p);
                let Some(i) = old
                    .iter()
                    .position(|set| *set == zones && !zones.is_empty())
                else {
                    return false;
                };
                old.swap_remove(i);
            }
        }
        true
    }
}

fn trim(b: &mut Board, map: &Space, pins: &BTreeMap<P, u8>, budget: usize) -> bool {
    let leaves = graph::unused_branches(b, map, pins, budget, false);
    if leaves.is_empty() {
        return false;
    }
    b.tunnels.retain(|t| t.layer != 3 || !leaves.contains(&t.a));
    refresh(b, &BTreeMap::new(), &leaves);
    true
}

/// Final routing owns both the surface and the bores. Removing a pipe
/// can expose several underground spans. Reopen them in the same draft,
/// leaving lane selectors and occupied crossings intact.
pub(crate) fn resolved(b: &Board) -> Option<(Board, usize)> {
    let map = Space::read(b)?;
    let leaves = graph::unused_branches(b, &map, &graph::outlets(b), usize::MAX, true);
    if leaves.is_empty() {
        return None;
    }
    let mut draft = b.clone();
    draft.tunnels.retain(|t| t.layer != 3 || !leaves.contains(&t.a));
    refresh(&mut draft, &BTreeMap::new(), &leaves);
    draft.finish_spans().ok()?;
    draft.check_belt_spans().ok()?;
    crate::pipeline::check(&draft, crate::pipeline::LIMIT).ok()?;
    Some((draft, leaves.len()))
}

/// Moving a junction during service placement may detach its previous lead.
pub(crate) fn trim_leads(b: &mut Board) -> bool {
    let Some(map) = Space::read(b) else { return false };
    trim(b, &map, &graph::outlets(b), usize::MAX)
}

fn pass(b: &mut Board, budget: usize, job: &Job) -> bool {
    let Some(mut map) = Space::read(b) else {
        return false;
    };
    let pins = graph::outlets(b);
    if trim(b, &map, &pins, budget) {
        return true;
    }
    let paths = graph::paths(b, &map.pairs, &pins);
    let mut edits = Vec::new();
    for path in &paths {
        offers(b, path, &map.pairs, &mut edits)
    }
    edits.sort_by_key(|e| Reverse((e.path.len(), e.ends)));
    let mut removed = BTreeSet::new();
    let mut touched = BTreeSet::new();
    let mut add = Vec::new();
    let mut moved = BTreeMap::new();
    for edit in edits {
        if edit.path.len() - 2 > budget - removed.len()
            || edit.path.iter().any(|p| touched.contains(p))
            || !map.allowed(b, &edit, &removed)
        {
            continue;
        }
        if let Some(t) = edit.tube {
            for p in t.inside().chain([t.a, t.b]) {
                map.axis.insert((p, t.d % 2), t.a);
            }
            for (p, d) in [(t.a, (t.d + 2) % 4), (t.b, t.d)] {
                let e = &mut b.entities[b.occ[&p]];
                e.name = END.into();
                e.d = d;
            }
            add.push(t);
        } else {
            let origin = edit.path[0];
            let p = edit.path.last().unwrap().step(W, 1);
            if b.occ.contains_key(&p)
                || b.openings.contains_key(&p)
                || b.heat_clearance.contains(&p)
                || [N, S].into_iter().any(|d| {
                    let q = p.step(d, 1);
                    q != origin && b.get(q).is_some_and(|e| e.name == FLUID)
                })
            {
                continue;
            }
            let id = b.occ.remove(&origin).unwrap();
            b.occ.insert(p, id);
            b.entities[id].pos = p;
            moved.insert(origin, p);
        }
        touched.extend(edit.path.iter().copied());
        removed.extend(edit.path[1..edit.path.len() - 1].iter().copied());
    }
    if removed.is_empty() {
        return reconnect::pass(b, budget, job, map, paths, &pins);
    }
    b.tunnels
        .retain(|t| t.layer != 3 || !touched.contains(&t.a));
    b.tunnels.extend(add);
    refresh(b, &moved, &removed);
    true
}

fn refresh(b: &mut Board, moved: &BTreeMap<P, P>, removed: &BTreeSet<P>) {
    for (p, _, _) in &mut b.ports {
        if let Some(&q) = moved.get(p) {
            *p = q
        }
    }
    for map in [&mut b.pipes, &mut b.terminals] {
        for points in map.values_mut() {
            points.retain_mut(|p| {
                if let Some(&q) = moved.get(p) {
                    *p = q
                }
                !removed.contains(p)
            });
        }
    }
    b.faces.retain(|(p,_,_)|!removed.contains(p));
    b.remove_unwired(removed);
}

pub(crate) fn compact(b: &mut Board, job: &Job) {
    if !b
        .entities
        .iter()
        .any(|e| matches!(e.name.as_str(), "pipe" | END))
    {
        return;
    }
    let floor = job
        .constraints
        .get("min_occupancy")
        .and_then(|v| v.as_f64())
        .filter(|&v| v > 0.);
    // A shortened inlet can free an outer row. Reassess the occupancy
    // budget on each smaller footprint. Every approved edit reduces the
    // number of pipe pieces, tunnel pairs, occupied length, or bends.
    loop {
        let budget = floor.map_or(usize::MAX, |min| {
            let metrics = crate::report::body(b, &job.build_prices, job.platform());
            let used = metrics["used"].as_u64().unwrap() as usize;
            let area = metrics["area"].as_f64().unwrap();
            used.saturating_sub((min * area).ceil() as usize)
        });
        if budget == 0 || !pass(b, budget, job) {
            break;
        }
    }
}
