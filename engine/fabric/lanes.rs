//! Prove lane ownership before changing a two-sided merge. Corners preserve
//! left and right. A side feed targets the near lane, while an inserter
//! perpendicular to a straight belt drops on the far lane.
use super::*;
use crate::floor::Draft;
use crate::plan::EPS;
use serde_json::json;
use std::cmp::Reverse;

mod branch;
pub(crate) mod collector;
mod faces;
pub(crate) mod terminal;
mod upstream;
pub(crate) use faces::{dock, reconsider};
pub(crate) use upstream::{prepare, rewire};
pub(crate) mod paired;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum Lane {
    Left,
    Right,
}

impl Lane {
    fn at(direction: u8, side: u8) -> Option<Self> {
        match (4 + side - direction) % 4 {
            1 => Some(Self::Right),
            3 => Some(Self::Left),
            _ => None,
        }
    }
    fn deposited(trunk: u8, approach: u8) -> Option<Self> {
        Self::at(trunk, approach ^ 2)
    }
    // The uncovered half of an entrance is behind the hood. The uncovered
    // half of an exit is in front of it.
    fn admitted(approach: u8, tunnel: u8, entrance: bool) -> Option<Self> {
        Self::at(approach, if entrance { tunnel ^ 2 } else { tunnel })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Supply {
    Single(Lane),
    Uniform,
}

impl Supply {
    fn accepts(self, side: Lane) -> bool {
        self == Self::Uniform || self == Self::Single(side)
    }
}

const DIRS: [u8; 4] = [N, E, S, W];

pub(crate) fn flexible_feeds(job: &crate::plan::Job) -> bool {
    !job.beacons
        && !job.platform()
        && !job.recycle_overflow
        && !crate::inserters::allowed(STACK)
        && !job.allocation.get("turns").is_some_and(|v| v == false)
        && matches!(
            job.floor.get("packing").and_then(|v| v.as_str()),
            Some("front" | "dense_front")
        )
}

pub(crate) fn can_swap(draft: &Draft) -> bool {
    shareable(&draft.b, draft.size, &draft.links, 0)
        .iter()
        .any(|m| m.swappable)
}

pub(super) fn shareable(
    b: &Board,
    size: P,
    links: &[Link],
    base: usize,
) -> Vec<crate::router::Merge> {
    let Some(survey) = Survey::read(b, size, links) else {
        return vec![];
    };
    survey
        .incoming
        .iter()
        .filter_map(|(&p, indices)| {
            let &[a, z] = indices.as_slice() else {
                return None;
            };
            let e = b.get(p)?;
            let (left, right) = (&links[a], &links[z]);
            if survey.protected.contains(&p)
                || left.item == right.item
                || !e.name.ends_with("transport-belt")
                || e.attrs.get("control_behavior").is_some()
                || left.to.d != right.to.d ^ 2
                || left.to.d % 2 == e.d % 2
                || [left, right].iter().any(|l| {
                    l.item.contains('|')
                        || l.rate * 2. > data().belt_rate(&l.item) + EPS
                        || l.from.next() == p
                        || l.to.arrivals != 0
                })
                || DIRS.into_iter().any(|d| access::feeds(b, p.step(d, -1), d))
            {
                return None;
            }
            let far = survey
                .pickups(p, [a, z])
                .and_then(|line| line.row.last().copied())
                .filter(|&end| {
                    let gain = [left, right]
                        .into_iter()
                        .map(|l| l.from.next().distance(p) - l.from.next().distance(end))
                        .sum::<i32>();
                    gain >= 6 && end.inside(size)
                })
                .map(|end| end.index(size.0));
            Some(crate::router::Merge {
                far,
                swappable: far.is_some() || survey.pickup_line(p, [a, z]).is_some(),
                inputs: [a + base, z + base],
                heading: e.d as usize,
            })
        })
        .collect()
}

struct Survey<'a> {
    b: &'a Board,
    links: &'a [Link],
    size: P,
    incoming: BTreeMap<P, Vec<usize>>,
    exits: BTreeMap<P, P>,
    protected: BTreeSet<P>,
}

impl<'a> Survey<'a> {
    fn new(draft: &'a Draft) -> Option<Self> {
        Self::read(&draft.b, draft.size, &draft.links)
    }
    fn read(b: &'a Board, size: P, links: &'a [Link]) -> Option<Self> {
        let mut incoming = BTreeMap::<P, Vec<usize>>::new();
        for (i, l) in links.iter().enumerate() {
            incoming.entry(l.to.p).or_default().push(i);
        }
        if !incoming.values().any(|v| v.len() == 2) {
            return None;
        }
        let exits = b
            .tunnels
            .iter()
            .filter(|t| t.layer != 3)
            .map(|t| (t.b, t.a))
            .collect();
        let mut protected = b.reserved.clone();
        for &[a, _, z, _] in &b.wires {
            for id in [a, z] {
                protected.extend(b.entities[id - 1].tiles());
            }
        }
        for t in &b.tails {
            protected.extend(t.channel());
            protected.insert(t.drop);
        }
        Some(Self {
            b,
            size,
            links,
            incoming,
            exits,
            protected,
        })
    }

    fn homogeneous(e: &Entity, item: &str) -> bool {
        e.name == LOAD
            && e.attrs["type"] == "output"
            && e.attrs["filters"].as_array().is_some_and(|filters| {
                filters.len() == 2 && filters.iter().all(|f| f["name"] == item)
            })
    }

    // A splitter preserves lane identity. The total draw bound keeps a
    // blocked lane on one output from starving the other output.
    fn uniform_splitter(&self, splitter: &Entity, item: &str) -> bool {
        let b = self.b;
        if splitter.attrs.get("filter").is_some() || splitter.attrs.get("output_priority").is_some()
        {
            return false;
        }
        let mut feeds = 0;
        for p in splitter.tiles() {
            if let Some(ids) = self.incoming.get(&p) {
                for &i in ids {
                    let link = &self.links[i];
                    if link.item != item
                        || link.to.d != splitter.d
                        || !b
                            .get(link.from.p)
                            .is_some_and(|e| Self::homogeneous(e, item))
                    {
                        return false;
                    }
                    feeds += 1;
                }
            } else {
                let q = p.step(splitter.d, -1);
                if access::feeds(b, q, splitter.d) {
                    if !b.get(q).is_some_and(|e| Self::homogeneous(e, item)) {
                        return false;
                    }
                    feeds += 1;
                }
            }
            if b.get(p.step(splitter.d, 1)).is_some() {
                return false;
            }
        }
        let mut total = 0.;
        for link in self
            .links
            .iter()
            .filter(|l| splitter.tiles().any(|p| p == l.from.p))
        {
            if link.item != item {
                return false;
            }
            total += link.rate;
        }
        feeds == 1 && total > 0. && 2. * total <= data().belt_rate(item) + EPS
    }

    fn producer(&self, link: &Link) -> Option<Supply> {
        self.discharge(link, false)
    }

    fn discharge(&self, link: &Link, side_loads: bool) -> Option<Supply> {
        let b = self.b;
        let mut p = link.from.p;
        let mut lane = None;
        let mut seen = BTreeSet::new();
        while seen.insert(p) {
            let e = b.get(p)?;
            if self.protected.contains(&p) || e.attrs.get("control_behavior").is_some() {
                return None;
            }
            if lane.is_none()
                && (Self::homogeneous(e, &link.item)
                    || e.name.ends_with("splitter") && self.uniform_splitter(e, &link.item))
            {
                return Some(Supply::Uniform);
            }
            if self.incoming.contains_key(&p) || !e.name.ends_with("belt") {
                return None;
            }
            if e.cargo.iter().any(|k| *k != link.item) {
                return None;
            }
            let mut arrivals = DIRS
                .into_iter()
                .filter(|&d| access::feeds(b, p.step(d, -1), d));
            let mut incoming = arrivals.next();
            if let Some(second) = arrivals.next() {
                // A side load occupies the near lane. The through leg must
                // independently prove it carries material on that same lane.
                let first = incoming?;
                if !side_loads
                    || arrivals.next().is_some()
                    || !e.name.ends_with("transport-belt")
                    || (first != e.d && second != e.d)
                {
                    return None;
                }
                let side = if first == e.d { second } else { first };
                let occupied = Lane::deposited(e.d, side)?;
                if lane.is_some_and(|l| l != occupied) {
                    return None;
                }
                lane = Some(occupied);
                incoming = Some(e.d);
            }
            for side in DIRS {
                for reach in 1..=2 {
                    let Some(hand) = b.get(p.step(side, reach)) else {
                        continue;
                    };
                    if !hand.name.ends_with("inserter")
                        || hand.d != side
                        || (hand.name == crate::inserters::LONG) != (reach == 2)
                    {
                        continue;
                    }
                    if incoming.is_some_and(|d| d != e.d) || e.name.ends_with("underground-belt") {
                        return None;
                    }
                    let occupied = Lane::at(e.d, side ^ 2)?;
                    if lane.is_some_and(|l| l != occupied) {
                        return None;
                    }
                    lane = Some(occupied);
                }
            }
            if let Some(&entrance) = self.exits.get(&p) {
                if incoming.is_some() {
                    return None;
                }
                p = entrance;
            } else if let Some(d) = incoming {
                p = p.step(d, -1);
            } else {
                return lane.map(Supply::Single);
            }
        }
        None
    }

    fn free(&self, p: P) -> bool {
        p.inside(self.size)
            && p.0 > 0
            && p.0 < self.size.0 - 1
            && !self.protected.contains(&p)
            && self.b.get(p).is_none()
    }

    fn port(&self, index: usize, dest: Pin) -> bool {
        let link = &self.links[index];
        if link.from.next() == dest.p {
            return link.from.d == dest.d;
        }
        self.free(dest.before())
            && !self.links.iter().enumerate().any(|(i, v)| {
                i != index && (v.from.next() == dest.before() || v.to.before() == dest.before())
            })
    }

    fn options(&self, p: P, pair: [usize; 2], trial: usize) -> Option<Options> {
        let b = self.b;
        let trunk = b.get(p)?;
        let tier = BeltTier::by_name(&trunk.name)?;
        let d = trunk.d;
        let [first, second] = pair.map(|i| &self.links[i]);
        if trunk.name != tier.ground
            || self.protected.contains(&p)
            || trunk.attrs.get("control_behavior").is_some()
            || first.to.d != (second.to.d ^ 2)
            || first.to.d % 2 == d % 2
            || [first, second]
                .iter()
                .any(|l| l.rate * 2. > data().belt_rate(&l.item) + EPS || l.item.contains('|'))
            || DIRS.into_iter().any(|v| {
                access::feeds(b, p.step(v, -1), v)
                    && !pair.iter().any(|&i| self.links[i].from.p == p.step(v, -1))
            })
        {
            return None;
        }
        let mut through = Vec::new();
        let mut spans = Vec::new();
        let sources = pair.map(|i| self.producer(&self.links[i]));
        for side in 0..2 {
            let index = pair[side];
            let l = &self.links[index];
            let old = l.from.next().distance(l.to.before());
            let straight = Pin::new(p, d);
            if sources[side] == Some(Supply::Single(Lane::deposited(d, l.to.d)?))
                && self.port(index, straight)
            {
                through.push((l.from.next().distance(straight.before()) - old, index));
            }
            let Some(a) = sources[side] else { continue };
            let Some(z) = sources[side ^ 1] else { continue };
            let other = &self.links[pair[side ^ 1]];
            if l.from.next() == p
                || !a.accepts(Lane::admitted(l.to.d, d, true)?)
                || !z.accepts(Lane::admitted(other.to.d, d, false)?)
            {
                continue;
            }
            for n in 2..=tier.routing_reach() {
                let start = p.step(d, -n);
                let tap = Pin::new(start, l.to.d);
                if !self.free(start)
                    || !self.port(index, tap)
                    || access::feeds(b, start.step(d, -1), d)
                    || self.links.iter().enumerate().any(|(i, v)| {
                        i != index && (v.from.next() == start || v.to.before() == start)
                    })
                {
                    continue;
                }
                let tunnel = Tunnel {
                    a: start,
                    b: p,
                    d,
                    layer: tier.layer,
                };
                if !tunnel.inside().any(|q| b.get(q).is_some())
                    || tunnel.inside().any(|q| {
                        b.get(q)
                            .is_some_and(|e| e.name == tier.underground && e.d % 2 == d % 2)
                    })
                {
                    continue;
                }
                let gain = old - l.from.next().distance(tap.before());
                spans.push((Reverse(gain), n, index, start));
            }
        }
        through.sort_unstable();
        spans.sort_unstable();
        let direct = through.first().map(|&(_, i)| (i, d));
        let filter = (!spans.is_empty()).then(|| {
            let (_, _, index, a) = spans[(trial / 3) % spans.len().min(3)];
            (
                index,
                Tunnel {
                    a,
                    b: p,
                    d,
                    layer: tier.layer,
                },
            )
        });
        (direct.is_some() || filter.is_some()).then_some(Options { direct, filter })
    }
}

struct Options {
    direct: Option<(usize, u8)>,
    filter: Option<(usize, Tunnel)>,
}

fn bridge(draft: &mut Draft, index: usize, t: &Tunnel) -> Option<()> {
    let b = &mut draft.b;
    let tier = BeltTier::by_layer(t.layer)?;
    if b.tunnels.iter().any(|old| {
        old.layer == t.layer
            && old.d % 2 == t.d % 2
            && (old.inside().any(|p| p == t.a || p == t.b)
                || t.inside().any(|p| p == old.a || p == old.b))
    }) {
        return None;
    }
    let z = *b.occ.get(&t.b)?;
    b.add(tier.underground, t.a, t.d, json!({"type":"input"}))
        .ok()?;
    b.entities[z].name = tier.underground.to_string();
    b.entities[z].attrs["type"] = json!("output");
    draft.links[index].to.p = t.a;
    b.tag(t.b, &draft.links[index].item);
    b.tunnels.push(t.clone());
    Some(())
}

pub(crate) fn alternatives(draft: &Draft, trial: usize) -> Vec<Draft> {
    let Some(survey) = Survey::new(draft) else {
        return Vec::new();
    };
    let mut direct = None;
    let mut filtered = None;
    let mut branch = None;
    let mut redirected = false;
    for (&p, incoming) in &survey.incoming {
        let &[a, z] = incoming.as_slice() else {
            continue;
        };
        if let Some(split) = survey.branch(p, [a, z]) {
            let candidate = branch.get_or_insert_with(|| draft.clone());
            redirected |= split.install(candidate);
        }
        let Some(options) = survey.options(p, [a, z], trial) else {
            continue;
        };
        if let Some((i, d)) = options.direct {
            let candidate = direct.get_or_insert_with(|| draft.clone());
            let end = &mut candidate.links[i].to;
            end.arrivals = (1 << end.d) | (1 << d);
            end.d = d;
        }
        if let Some((i, t)) = options.filter {
            let candidate = filtered.get_or_insert_with(|| draft.clone());
            bridge(candidate, i, &t);
        }
    }
    direct
        .into_iter()
        .chain(filtered.filter(|v| v.b.tunnels.len() > draft.b.tunnels.len()))
        .chain(branch.filter(|_| redirected))
        .collect()
}
