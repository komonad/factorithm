//! Keep machine contacts fixed and slide branch points along existing supply
//! trees. New routes are planned against a shared occupancy overlay.
use super::*;
use std::collections::VecDeque;
mod field;
mod detours;
pub(crate) use detours::Detours;
mod search;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
struct Cost {
    pieces: usize,
    pairs: usize,
    bends: usize,
    length: usize,
    bare: usize,
}

impl Cost {
    // Each tile costs at least three points. On an unobstructed span the
    // two mouths cost more than a full row of surface pipe, even at reach.
    fn score(self) -> usize {
        2 * self.pieces + 8 * self.pairs + 4 * self.bends + 3 * self.length + 16 * self.bare
    }
    fn fits(self, limit: Self) -> bool {
        self.pairs <= limit.pairs
            && self.bends <= limit.bends
            && self.length <= limit.length
            && self.bare <= limit.bare
    }
    fn measured(b: &Board, path: &[P], map: &Space) -> Self {
        let mid = &path[1..path.len() - 1];
        Self {
            pieces: mid.len(),
            pairs: mid.iter().filter(|p| map.pairs.contains_key(p)).count() / 2,
            bends: path
                .windows(3)
                .filter(|v| v[0].0 != v[2].0 && v[0].1 != v[2].1)
                .count(),
            bare: mid
                .windows(2)
                .filter(|v| {
                    let n = v[0].distance(v[1]);
                    n > 1
                        && [N, E, S, W].into_iter().any(|d| {
                            v[0].step(d, n) == v[1]
                                && (1..n).all(|j| !b.occ.contains_key(&v[0].step(d, j)))
                        })
                })
                .count(),
            length: mid
                .windows(2)
                .map(|v| v[0].distance(v[1]) as usize)
                .sum::<usize>()
                + 1,
        }
    }
}

// Cache dense occupancy and exposed faces across all searches on this board.
// A generation stamp only releases the run currently being replaced.
#[derive(Clone, Copy, Default)]
struct Tile {
    occupied: bool,
    excluded: bool,
    keep: bool,
    contacts: u8,
    axes: u8,
    stamp: usize,
}
#[derive(Clone)]
struct Field {
    lo: P,
    size: P,
    tiles: Vec<Tile>,
    stamp: usize,
}
struct Region<'a> {
    b: &'a Board,
    field: &'a Field,
    map: &'a Space,
    pins: &'a BTreeMap<P, u8>,
    inside: &'a BTreeSet<P>,
    lo: P,
    hi: P,
}

struct Route {
    tiles: BTreeMap<P, Option<u8>>,
    tubes: Vec<Tunnel>,
    inlet: P,
    outlet: P,
    cost: Cost,
}

fn worth(b: &Board, job: &Job, spans: &[usize], old: Cost, route: &Route) -> bool {
    use crate::catalog::Map;
    let mut before = Map::from([
        ("pipe@normal".to_string(), old.pieces - 2 * old.pairs),
        ("pipe-to-ground@normal".to_string(), 2 * old.pairs),
    ]);
    let mut after = Map::from([
        (
            "pipe@normal".to_string(),
            route.tiles.len() - 2 * route.tubes.len(),
        ),
        ("pipe-to-ground@normal".to_string(), 2 * route.tubes.len()),
    ]);
    for &index in spans {
        let t = &b.tunnels[index];
        let Some(tier) = b
            .get(t.a)
            .and_then(|e| e.name.strip_suffix("underground-belt"))
        else {
            return false;
        };
        *before
            .entry(format!("{tier}underground-belt@normal"))
            .or_default() += 2;
        *after
            .entry(format!("{tier}transport-belt@normal"))
            .or_default() += t.a.distance(t.b) as usize + 1;
    }
    crate::report::cost(&after, &job.build_prices).0
            <= crate::report::cost(&before, &job.build_prices).0 + 1e-6
}

// Hold an expensive crossing in place and shorten the remaining sides.
fn split_at_crossing(paths: &mut VecDeque<Vec<P>>, path: &[P], map: &Space, t: &Tunnel) {
    let Some(i) = (2..path.len() - 2).find(|&i| t.inside().any(|p| p == path[i])) else {
        return;
    };
    let j = map
        .pairs
        .get(&path[i])
        .and_then(|p| path.iter().position(|q| q == p))
        .unwrap_or(i);
    let left = i.min(j);
    let right = i.max(j);
    if right + 4 <= path.len() {
        paths.push_front(path[right..].to_vec());
    }
    if left >= 3 {
        paths.push_front(path[..=left].to_vec());
    }
}

pub(super) fn pass(
    b: &mut Board,
    budget: usize,
    job: &Job,
    map: Space,
    paths: Vec<Vec<P>>,
    pins: &BTreeMap<P, u8>,
) -> bool {
    if !map.heat.is_empty() || !b.heat_clearance.is_empty() {
        return false;
    }
    let work = Work { job, budget, pins };
    work.run(b, map, paths, true)
}
#[derive(Default)]
struct Changes {
    routes: Vec<(String, Route)>,
    retired: BTreeSet<P>,
    removed: BTreeSet<P>,
    moved: BTreeMap<P, P>,
}
struct Work<'a> {
    job: &'a Job,
    budget: usize,
    pins: &'a BTreeMap<P, u8>,
}
impl Work<'_> {
    fn run(&self, orig: &mut Board, mut map: Space, mut paths: Vec<Vec<P>>, open: bool) -> bool {
        let mut budget = self.budget;
        let mut changes = Changes::default();
        let mut unfold = false;
        let b = &*orig;
        let mut field = Field::new(b, &map, self.pins);
        let (mut lo, mut hi) = (field.lo, field.lo + field.size);
        if b.ports.iter().any(|(p, _, _)| p.0 == lo.0) {
            lo.0 += 1;
        }
        if b.ports.iter().any(|(p, _, _)| p.0 + 1 == hi.0) {
            hi.0 -= 1;
        }
        // A source or a test power supply can extend beyond the body.
        // New pipes stay inside the charged rectangle.
        let rows = b
            .entities
            .iter()
            .filter(|e| !e.external() && e.name != POWER);
        let mut y0 = hi.1;
        let mut y1 = lo.1;
        for e in rows {
            let y = e.pos.1 - e.size.1 / 2;
            y0 = y0.min(y);
            y1 = y1.max(y + e.size.1);
        }
        lo.1 = y0;
        hi.1 = y1;
        let mut locked = BTreeSet::new();

        paths.sort_by_key(|p| Reverse(p.len()));
        let mut paths = VecDeque::from(paths);
        while let Some(mut path) = paths.pop_front() {
            let is_tee = |p: P| b.get(p).is_some_and(|e| e.name == "pipe");
            if !source(b, path[0]) && !is_tee(path[0]) && is_tee(*path.last().unwrap()) {
                path.reverse();
            }
            let old = Cost::measured(b, &path, &map);
            let shift = source(b, path[0]) && path[1].0 == 1;
            if old.pieces < 2 || (old.bends == 0 && !is_tee(path[0])) {
                continue;
            }
            let inside = path[1..path.len() - 1]
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            if inside.iter().any(|p| {
                locked.contains(p) || map.pairs.get(p).is_some_and(|q| !inside.contains(q))
            }) {
                continue;
            }
            field.stamp += 1;
            for &p in &inside {
                field.at(p).stamp = field.stamp;
            }
            let mut r = Region {
                b,
                field: &field,
                map: &map,
                pins: self.pins,
                inside: &inside,
                lo,
                hi,
            };
            // The two external columns count toward pressure-domain extent.
            // On larger boards keep every changed run within its old rectangle.
            if field.size.0.max(field.size.1) > crate::pipeline::LIMIT {
                r.lo = P(
                    inside.iter().map(|p| p.0).min().unwrap(),
                    inside.iter().map(|p| p.1).min().unwrap(),
                );
                r.hi = P(
                    inside.iter().map(|p| p.0).max().unwrap() + 1,
                    inside.iter().map(|p| p.1).max().unwrap() + 1,
                );
            }
            let Some(route) = search::solve(&r, &path, old, shift, budget, &changes.retired) else {
                continue;
            };
            let spans = inside
                .iter()
                .flat_map(|p| map.belts.get(p).into_iter().flatten())
                .copied()
                .filter(|&i| {
                    !b.tunnels[i].inside().any(|p| {
                        route.tiles.contains_key(&p)
                            || (field.read(p).occupied
                                && !inside.contains(&p)
                                && !changes.removed.contains(&p))
                    })
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if !spans.is_empty() {
                if !open || !worth(b, self.job, &spans, old, &route) {
                    split_at_crossing(&mut paths, &path, &map, &b.tunnels[spans[0]]);
                    continue;
                }
                unfold = true;
            } else if (!self.job.build_prices.is_empty() || route.tiles.len() > old.pieces) && !worth(b, self.job, &[], old, &route) {
                continue;
            }
            // A movable junction can turn into an elbow when the branch leaves.
            // Accept a bend-only improvement only when the boundaries are fixed.
            let fixed = (shift || route.inlet == path[0]) && route.outlet == *path.last().unwrap();
            if route.cost.length == old.length
                && route.cost.pieces == old.pieces
                && route.cost.pairs == old.pairs
                && (!fixed || route.cost.bends >= old.bends)
            {
                continue;
            }
            let cargo = b.get(path[1]).unwrap().cargo[0].clone();
            budget -= inside.len().saturating_sub(route.tiles.len());
            changes.retired.extend(inside.iter().copied());
            changes.removed.extend(
                inside
                    .iter()
                    .filter(|p| !route.tiles.contains_key(p))
                    .copied(),
            );
            if route.inlet != path[0] && !shift {
                locked.insert(route.inlet);
            } else if route.inlet != path[0] {
                field.faces(route.inlet, 15);
                changes.moved.insert(path[0], route.inlet);
            }
            if route.outlet != *path.last().unwrap() {
                locked.insert(route.outlet);
            }
            for (&p, &face) in &route.tiles {
                field.faces(p, face.map_or(15, |d| 1 << d));
            }
            for t in &route.tubes {
                for p in t.inside().chain([t.a, t.b]) {
                    map.axis.insert((p, t.d % 2), t.a);
                    field.at(p).axes |= 1 << (t.d % 2);
                }
            }
            changes.routes.push((cargo, route));
        }
        if changes.routes.is_empty() {
            return false;
        }
        // None of these edits touch the board during search. A private copy is
        // needed only when a newly exposed belt may fail its safety check.
        let mut draft = unfold.then(|| orig.clone());
        changes.write(draft.as_mut().unwrap_or(orig));
        // Surface conversion is transactional. If belt contacts prevent it,
        // retry on the original board with all crossing belts held in place.
        if let Some(mut b) = draft {
            if b.open_spans().is_err() {
                let Some(map) = Space::read(orig) else {
                    return false;
                };
                let paths = graph::paths(orig, &map.pairs, self.pins);
                return self.run(orig, map, paths, false);
            }
            *orig = b;
        }
        true
    }
}

impl Changes {
    fn write(self, b: &mut Board) {
        let Self {
            routes,
            retired,
            removed,
            moved,
        } = self;
        b.tunnels
            .retain(|t| t.layer != 3 || !retired.contains(&t.a));
        for (&old, &new) in &moved {
            let id = b.occ.remove(&old).unwrap();
            b.occ.insert(new, id);
            b.entities[id].pos = new;
        }
        for (cargo, route) in routes {
            b.tunnels.extend(route.tubes);
            for (p, face) in route.tiles {
                let name = if face.is_some() { END } else { "pipe" };
                let d = face.unwrap_or(N);
                if let Some(&i) = b.occ.get(&p) {
                    debug_assert!(retired.contains(&p));
                    b.entities[i].name = name.into();
                    b.entities[i].d = d;
                } else {
                    b.add(name, p, d, serde_json::json!({})).unwrap();
                    b.tag(p, &cargo);
                    b.pipes.entry(cargo.clone()).or_default().push(p);
                }
            }
        }
        refresh(b, &moved, &removed);
    }
}
