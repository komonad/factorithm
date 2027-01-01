//! A path may carry both lanes. Its boundaries keep the same position and
//! arrival direction, so bends inside the path cannot change the receiving lane.
use super::*;
use crate::catalog::Rates;

mod bundle;
pub(crate) use bundle::transpose;
mod crossings;
mod corridor;
pub(crate) use corridor::exchange;
mod tandem;
pub(crate) use tandem::collect;
mod series;
pub(crate) use series::forward;
mod path;
pub(crate) use crossings::straighten;
mod tips;
pub(crate) use tips::trim as trim_tips;
mod ports;
mod boundary;
mod perimeter;
pub(crate) use perimeter::contract_row;
mod pads;
pub(crate) use pads::Corridors;
mod incidence;
mod separation;
pub(crate) use separation::separate;
pub(crate) use incidence::isolate;
pub(crate) use boundary::{contract,contract_grid};
pub(crate) use ports::{align, curved_meter, trim_edges};
#[cfg(test)]
mod tests;
mod transaction;

use path::Bores;
use transaction::commit;

const DIRS: [u8; 4] = [N, E, S, W];

fn tier(name: &str) -> Option<&'static str> {
    BeltTier::by_name(name).map(|t| t.ground)
}

pub(crate) fn feeds(b: &Board, p: P, d: u8) -> bool {
    b.feeds_belt(p, d)
}

fn receive(b: &Board, p: P, d: u8) -> bool {
    b.get(p).is_some_and(|e| {
        e.name.ends_with("transport-belt") && e.d != (d ^ 2)
            || e.name.ends_with("underground-belt") && e.attrs["type"] == "input" && e.d == d
            || e.name.ends_with("splitter") && e.d == d
            || e.name.ends_with("loader") && e.attrs["type"] == "input" && e.d == d
    })
}

pub(crate) fn protected(b: &Board) -> BTreeSet<P> {
    Contacts::new(b).fixed
}

struct Contacts {
    fixed: BTreeSet<P>,
    roots: Vec<Pin>,
    mouths: BTreeMap<P, P>,
}

impl Contacts {
    fn new(b: &Board) -> Self {
        let mut fixed = b.reserved.clone();
        let mut watched = BTreeSet::new();
        for &[a, _, z, _] in &b.wires {
            for i in [a, z] {
                let e = &b.entities[i - 1];
                if e.name.ends_with("belt") {
                    watched.insert(e.pos);
                }
                fixed.extend(e.tiles());
            }
        }
        for t in &b.tails {
            fixed.extend(t.channel());
            fixed.extend((-2..=0).map(|i| t.drop.step(t.forward, i)));
        }
        let mut mouths = BTreeMap::new();
        for t in &b.tunnels {
            if t.layer != 3 {
                mouths.insert(t.a, t.b);
                mouths.insert(t.b, t.a);
            }
        }
        for e in &b.entities {
            if let Some(port) = e.ejection() {
                fixed.insert(port.tile);
            }
            if let Some(stroke) = e.stroke() {
                fixed.insert(stroke.pickup.tile);
                fixed.insert(stroke.drop.tile);
                continue;
            }
            let Some(kind) = tier(&e.name) else { continue };
            if e.attrs.get("control_behavior").is_some() {
                watched.insert(e.pos);
            }
            let p = e.pos;
            let mut inputs = DIRS.into_iter().filter(|&d| feeds(b, p.step(d, -1), d));
            let incoming = inputs.next();
            let valid = if e.name == kind {
                incoming.is_some_and(|d| d != (e.d ^ 2)) && inputs.next().is_none()
            } else if e.attrs["type"] == "input" {
                incoming == Some(e.d) && inputs.next().is_none() && mouths.contains_key(&p)
            } else {
                incoming.is_none() && mouths.contains_key(&p)
            };
            let q = p.step(e.d, 1);
            let free_exit = e.attrs["type"] == "input"
                || (receive(b, q, e.d)
                    && b.get(q)
                        .and_then(|e| tier(&e.name))
                        .is_none_or(|t| t == kind));
            if !valid || !free_exit || e.attrs["quality"].as_str().is_some_and(|q| q != "normal") {
                fixed.insert(p);
            }
        }
        // A circuit may observe the contents of an entire belt, including
        // items in underground sections upstream or downstream of its wire.
        let mut stack = watched.iter().copied().collect::<Vec<_>>();
        while let Some(p) = stack.pop() {
            let Some(e) = b.get(p) else { continue };
            for q in DIRS
                .into_iter()
                .filter_map(|d| {
                    let q = p.step(d, -1);
                    feeds(b, q, d).then_some(q)
                })
                .chain(mouths.get(&p).copied())
                .chain((e.attrs["type"] != "input").then_some(p.step(e.d, 1)))
            {
                if b.get(q).is_some_and(|v| tier(&v.name).is_some()) && watched.insert(q) {
                    stack.push(q)
                }
            }
        }
        fixed.extend(watched);
        for t in &b.tunnels {
            if t.layer != 3 && (fixed.contains(&t.a) || fixed.contains(&t.b)) {
                fixed.extend([t.a, t.b]);
            }
        }
        let mut roots = Vec::new();
        for e in &b.entities {
            if e.name.ends_with("splitter")
                || e.name.ends_with("loader") && e.attrs["type"] == "output"
                || tier(&e.name).is_some() && fixed.contains(&e.pos) && e.attrs["type"] != "input"
            {
                roots.extend(e.tiles().map(|p| Pin::new(p, e.d)));
            }
        }
        Self {
            fixed,
            roots,
            mouths,
        }
    }
}

#[derive(Clone)]
struct Segment {
    start: Pin,
    end: Pin,
    freed: BTreeSet<P>,
    kind: &'static str,
    cargo: BTreeSet<String>,
    length: i32,
    surfaces: i32,
    turns: i32,
}

impl Segment {
    /// A shortest walk on (tile, heading) can visit one tile in two
    /// directions. Keep the legal prefix and restart before each excursion
    /// away from the receiver, preserving the arrival heading at both cuts.
    fn repair(self, b: &Board, set: &Contacts, size: P, bores: &Bores) -> Option<(Self, Edit)> {
        if let Some(edit) = self.plan(b, set, size, bores) {
            return Some((self, edit));
        }
        self.suffix(b, set, size, bores)
    }

    fn suffix(&self, b: &Board, set: &Contacts, size: P, bores: &Bores) -> Option<(Self, Edit)> {
        let goal = self.end.before();
        let mut cursor = self.start;
        let mut departing = false;
        let mut cuts = Vec::new();
        let mut left = self.length;
        while cursor.next() != self.end.p && left > 0 {
            let p = cursor.next();
            let e = b.get(p)?;
            let exit = if e.attrs["type"] == "input" {
                *set.mouths.get(&p)?
            } else {
                p
            };
            let next = Pin::new(exit, e.d);
            let direct = p.distance(goal) + 1;
            let away = next.next().distance(goal) > p.distance(goal);
            if away && !departing && cursor.p != self.start.p && left > direct {
                cuts.push((left - direct, direct, cursor));
            }
            departing = away;
            left -= p.distance(exit) + 1;
            cursor = next;
        }
        cuts.sort_by_key(|&(saving, distance, _)| (std::cmp::Reverse(saving), distance));
        let mut best = None;
        let mut saved = 0;
        for (bound, _, pin) in cuts.into_iter().take(4) {
            if bound <= saved {
                break;
            }
            let Some(tail) = Self::trace(b, set, pin) else {
                continue;
            };
            let Some(edit) = tail.plan(b, set, size, bores) else {
                continue;
            };
            if tail.length - edit.length > saved {
                saved = tail.length - edit.length;
                best = Some((tail, edit));
            }
        }
        best
    }

    fn trace(b: &Board, set: &Contacts, start: Pin) -> Option<Self> {
        if !feeds(b, start.p, start.d) || set.fixed.contains(&start.next()) {
            return None;
        }
        let kind = tier(&b.get(start.next())?.name)?;
        let mut freed = BTreeSet::new();
        let mut cargo = BTreeSet::new();
        let (mut length, mut surfaces, mut turns) = (0, 0, 0);
        let mut end = Pin::new(start.next(), start.d);
        while !set.fixed.contains(&end.p) {
            let p = end.p;
            let e = b.get(p)?;
            if tier(&e.name) != Some(kind) || e.d == (end.d ^ 2) || !freed.insert(p) {
                return None;
            }
            cargo.extend(e.cargo.iter().cloned());
            let exit = if e.name == kind {
                surfaces += 1;
                p
            } else {
                let q = *set.mouths.get(&p)?;
                if e.attrs["type"] != "input" || e.d != end.d || !freed.insert(q) {
                    return None;
                }
                cargo.extend(b.get(q)?.cargo.iter().cloned());
                q
            };
            turns += i32::from(end.d != e.d);
            length += p.distance(exit) + 1;
            end = Pin::new(exit.step(e.d, 1), e.d);
            if b.get(end.p).and_then(|e| tier(&e.name)) != Some(kind) {
                break;
            }
        }
        if end.p == start.p || !receive(b, end.p, end.d) {
            return None;
        }
        Some(Self {
            start,
            end,
            freed,
            kind,
            cargo,
            length,
            surfaces,
            turns,
        })
    }
}

fn level(tier: &str) -> (&'static str, usize, i32) {
    let belt = BeltTier::by_name(tier).expect("a traced segment has a belt tier");
    (belt.underground, belt.layer, belt.routing_reach())
}

struct Edit {
    ground: Vec<(P, u8)>,
    bores: Vec<Tunnel>,
    used: BTreeSet<P>,
    length: i32,
}

pub(crate) fn shorten(b: &mut Board, size: P, prices: &Rates) -> usize {
    if b.entities.iter().any(|e| e.name == HEAT || e.name == TOWER) {
        return 0;
    }
    let set = Contacts::new(b);
    let mut bores = Bores::index(b);
    let mut edits = vec![];

    for &start in &set.roots {
        let Some(run) = Segment::trace(b, &set, start) else {
            continue;
        };

        // This lower bound applies only to fixed contacts. Reversing a
        // producer or consumer changes the endpoints and the bound.
        let (run, edit) = if run.length <= run.start.next().distance(run.end.before()) + 1 {
            if run.turns < 3 {
                continue;
            }
            let Some(edit) = run.smooth(b, &set, size, &bores) else {
                continue;
            };
            (run, edit)
        } else if let Some(pair) = run.repair(b, &set, size, &bores) {
            pair
        } else {
            continue;
        };
        bores.reserve(&edit);
        edits.push((run, edit));
    }
    commit(b, &edits, &set, prices)
}

pub(super) fn relocate(
    b: &mut Board,
    size: P,
    old: (Pin, Pin),
    new: (Pin, Pin),
    prices: &Rates,
) -> bool {
    let mut set = Contacts::new(b);
    let Some(original) = Segment::trace(b, &set, old.0) else {
        return false;
    };
    if original.end.p != old.1.p || original.end.d != old.1.d {
        return false;
    }
    if new.1.p != old.1.p && b.get(new.1.before()).is_none() {
        set.fixed.remove(&new.1.before());
    }
    let run = Segment {
        start: new.0,
        end: new.1,
        ..original.clone()
    };
    let Some(edit) = run.plan(b, &set, size, &Bores::index(b)) else {
        return false;
    };
    commit(b, &[(original, edit)], &set, prices) > 0
}

/// Reconnect one branch after replacing both arm faces. The caller
/// operates on a private board and checks the completed layout.
pub(super) fn splice(
    b: &mut Board,
    size: P,
    from: Pin,
    old: Pin,
    new: Pin,
    replace: impl FnOnce(&mut Board) -> Option<()>,
) -> Option<()> {
    let set = Contacts::new(b);
    let mut run = Segment::trace(b, &set, from)?;
    if run.end.p != old.p || run.end.d != old.d {
        return None;
    }
    b.tunnels.retain(|t| !run.freed.contains(&t.a));
    b.remove_unwired(&run.freed);
    replace(b)?;
    run.end = new;
    let mut limits = Contacts::new(b);
    limits.fixed.remove(&from.next());
    run.freed.retain(|p| b.get(*p).is_none());
    let edit = run.plan(b, &limits, size, &Bores::index(b))?;
    transaction::install(b, &run, &edit)?;
    Some(())
}
