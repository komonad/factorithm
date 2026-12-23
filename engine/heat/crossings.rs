//! On a straight, unbranched run, retime all tunnel mouths together. An
//! inserter can touch either mouth, but the belt at its target must stay exposed.

use crate::board::*;
use crate::plan::Answer;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Site {
    Hidden,
    // An empty tile inside an existing, uniquely assigned tunnel.
    Vacant(P),
    Belt,
    Contact,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Cross,
    Compact,
}

type Path = Vec<(usize, usize)>;

struct Line {
    first: P,
    belt: BeltTier,
    d: u8,
    sites: Vec<Site>,
}

impl Line {
    fn at(&self, i: usize) -> P {
        self.first.step(self.d, i as i32)
    }

    /// Every feasible crossing joins a reachable prefix and suffix. Mark
    /// their covered intervals together to avoid replanning a whole line
    /// for each individual pad tile.
    fn removable(&self) -> Vec<bool> {
        let n = self.sites.len();
        let reach = self.belt.routing_reach() as usize;
        let exits = |i| {
            (i + 2..n.min(i + reach + 1))
                .take_while(|&j| self.sites[j - 1] != Site::Contact)
                .filter(|&j| self.sites[j] != Site::Hidden)
        };
        let mut prefix = vec![false; n + 1];
        prefix[0] = true;
        for i in 0..n {
            if prefix[i] && self.sites[i] != Site::Hidden {
                prefix[i + 1] = true;
                for j in exits(i) {
                    prefix[j + 1] = true;
                }
            }
        }
        let mut possible = vec![false; n];
        let mut suffix = vec![false; n + 1];
        suffix[n] = true;
        for i in (0..n).rev() {
            if self.sites[i] == Site::Hidden {
                continue;
            }
            suffix[i] = suffix[i + 1];
            for j in exits(i) {
                if suffix[j + 1] {
                    suffix[i] = true;
                    if prefix[i] {
                        possible[i + 1..j].fill(true);
                    }
                }
            }
        }
        possible
    }

    /// Favor existing mouths, then minimize pair count and surface deletions.
    fn plan(&self, cuts: &BTreeSet<P>, exposed: &BTreeSet<P>, pads: &BTreeSet<P>) -> Option<Path> {
        self.route(cuts, exposed, pads, Goal::Cross)
    }

    fn route(
        &self,
        cuts: &BTreeSet<P>,
        exposed: &BTreeSet<P>,
        pads: &BTreeSet<P>,
        goal: Goal,
    ) -> Option<Path> {
        let reach = self.belt.routing_reach() as usize;
        let n = self.sites.len();
        let free = |i: usize| match self.sites[i] {
            Site::Hidden => false,
            Site::Vacant(_) => !pads.contains(&self.at(i)),
            _ => !cuts.contains(&self.at(i)),
        };
        let emerge = |i: usize| usize::from(matches!(self.sites[i], Site::Vacant(_)));
        let mut best = vec![None; n + 1];
        best[n] = Some((0, 0, 0, n));
        for i in (0..n).rev() {
            if !free(i) {
                continue;
            }
            // The first two costs minimize new surface tiles and tunnel count.
            // For a fixed pair count a compact run needs the fewest ground belts.
            best[i] = best[i + 1].map(|(new, pairs, cost, _)| {
                (
                    new + emerge(i),
                    pairs,
                    cost + usize::from(goal == Goal::Compact),
                    i,
                )
            });
            let mut removed = 0;
            let mut crossing = false;
            for j in i + 2..n.min(i + reach + 1) {
                match self.sites[j - 1] {
                    Site::Contact => break,
                    Site::Belt if exposed.contains(&self.at(j - 1)) => break,
                    Site::Belt => removed += usize::from(goal == Goal::Cross),
                    Site::Hidden | Site::Vacant(_) => crossing = true,
                }
                if free(j) && (goal == Goal::Cross || crossing) {
                    if let Some((new, pairs, cost, _)) = best[j + 1] {
                        let value = (new + emerge(i) + emerge(j), pairs + 1, cost + removed, j);
                        if best[i].is_none_or(|old| value < old) {
                            best[i] = Some(value);
                        }
                    }
                }
            }
        }
        let mut path = Vec::new();
        let mut i = 0;
        while i < n {
            let j = best[i]?.3;
            path.push((i, j));
            i = j + 1;
        }
        Some(path)
    }
}

#[derive(Default)]
pub(crate) struct Crossings {
    lines: Vec<Line>,
    owners: BTreeMap<P, usize>,
}

pub(super) fn sidefeed(b: &Board, p: P, d: u8) -> bool {
    [(d + 1) % 4, (d + 3) % 4].into_iter().any(|dir| {
        b.get(p.step(dir, -1)).is_some_and(|e| {
            e.d == dir
                && e.attrs["type"] != "input"
                && (e.name.ends_with("belt") || e.name.ends_with("splitter") || e.name == LOAD)
        })
    })
}

impl Crossings {
    pub fn new(b: &Board, pins: &BTreeSet<P>) -> Self {
        Self::index(b, pins, false)
    }

    pub(crate) fn space(b: &Board, pins: &BTreeSet<P>) -> Self {
        Self::index(b, pins, true)
    }

    fn index(b: &Board, pins: &BTreeSet<P>, expose: bool) -> Self {
        let mut fixed = pins.clone();
        for &[a, _, z, _] in &b.wires {
            fixed.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
        }
        for (p, _, out) in &b.ports {
            if *out {
                fixed.insert(p.step(W, 1));
            }
        }
        let mut hands = BTreeSet::new();
        for e in &b.entities {
            if e.attrs.get("control_behavior").is_some()
                || e.attrs["quality"].as_str().is_some_and(|s| s != "normal")
            {
                fixed.insert(e.pos);
            }
            if e.name.ends_with("inserter") {
                let n = if e.name == "long-handed-inserter" {
                    2
                } else {
                    1
                };
                hands.extend([e.pos.step(e.d, n), e.pos.step(e.d, -n)]);
            }
        }
        let mut holes = BTreeSet::new();
        if expose {
            // A new mouth needs a real, uncovered surface. Two intersecting
            // lines cannot both claim a previously vacant crossing.
            let mut shared = BTreeSet::new();
            for t in b.tunnels.iter().filter(|t| t.layer != 3) {
                for p in t.inside() {
                    if !holes.insert(p) {
                        shared.insert(p);
                    }
                }
            }
            holes.retain(|p| {
                !b.occ.contains_key(p)
                    && !b.reserved.contains(p)
                    && !fixed.contains(p)
                    && !hands.contains(p)
                    && !shared.contains(p)
            });
        }
        let mut underground = BTreeSet::new();
        let mut parts = BTreeMap::new();
        for t in &b.tunnels {
            if BeltTier::by_layer(t.layer).is_none() {
                continue;
            }
            if [t.a, t.b]
                .into_iter()
                .all(|p| !fixed.contains(&p) && !sidefeed(b, p, t.d))
            {
                parts.insert(t.a, (t.b, t.d, t.layer));
            }
            underground.extend(t.inside().map(|p| (p, t.d % 2, t.layer)));
        }
        for e in &b.entities {
            let Some(belt) = BeltTier::by_name(&e.name).filter(|t| t.ground == e.name) else {
                continue;
            };
            let layer = belt.layer;
            let p = e.pos;
            if fixed.contains(&p)
                || sidefeed(b, p, e.d)
                || underground.contains(&(p, e.d % 2, layer))
            {
                continue;
            }
            parts.insert(p, (p, e.d, layer));
        }
        let continues = |p, d, layer| parts.get(&p).is_some_and(|&(_, k, l)| (d, layer) == (k, l));
        let mut follows = BTreeSet::new();
        for &(end, d, layer) in parts.values() {
            let q = end.step(d, 1);
            if continues(q, d, layer) {
                follows.insert(q);
            }
        }
        let mut options = Self::default();
        for (&first, &(_, d, layer)) in &parts {
            if follows.contains(&first) {
                continue;
            }
            let mut sites = Vec::new();
            let mut p = first;
            let site = |p| {
                if hands.contains(&p) {
                    Site::Contact
                } else {
                    Site::Belt
                }
            };
            loop {
                let end = parts[&p].0;
                sites.push(site(p));
                if p != end {
                    sites.extend((1..p.distance(end)).map(|n| {
                        let q = p.step(d, n);
                        if expose && holes.contains(&q) && !sidefeed(b, q, d) {
                            Site::Vacant(p)
                        } else {
                            Site::Hidden
                        }
                    }));
                    sites.push(site(end));
                }
                p = end.step(d, 1);
                if !continues(p, d, layer) {
                    break;
                }
            }
            if sites.len() < 3 {
                continue;
            }
            let line = Line {
                first,
                belt: BeltTier::by_layer(layer).expect("indexed lines have a belt tier"),
                d,
                sites,
            };
            let mut useful = false;
            for (i, feasible) in line.removable().into_iter().enumerate() {
                if feasible && line.sites[i] == Site::Belt {
                    options.owners.insert(line.at(i), options.lines.len());
                    useful = true;
                }
            }
            if useful {
                options.lines.push(line);
            }
        }
        options
    }

    pub fn allows(&self, p: P) -> bool {
        self.owners.contains_key(&p)
    }

    fn selected(&self, tree: &BTreeSet<P>) -> BTreeMap<usize, BTreeSet<P>> {
        let mut groups = BTreeMap::<usize, BTreeSet<P>>::new();
        for &p in tree {
            if let Some(&i) = self.owners.get(&p) {
                groups.entry(i).or_default().insert(p);
            }
        }
        groups
    }

    pub fn conflicts(&self, tree: &BTreeSet<P>) -> BTreeSet<P> {
        self.prioritized(tree, &BTreeMap::new())
    }

    pub fn prioritized(&self, tree: &BTreeSet<P>, priorities: &BTreeMap<P, u32>) -> BTreeSet<P> {
        self.reject(tree, priorities, &BTreeSet::new())
    }

    pub(crate) fn conflict_exposing(&self, cuts: &BTreeSet<P>, exposed: &BTreeSet<P>) -> Option<P> {
        self.reject(cuts, &BTreeMap::new(), exposed)
            .into_iter()
            .next()
    }

    fn reject(
        &self,
        tree: &BTreeSet<P>,
        priorities: &BTreeMap<P, u32>,
        exposed: &BTreeSet<P>,
    ) -> BTreeSet<P> {
        let mut rejected = BTreeSet::new();
        for (i, cuts) in self.selected(tree) {
            let line = &self.lines[i];
            if line.plan(&cuts, exposed, tree).is_some() {
                continue;
            }
            let mut accepted = BTreeSet::new();
            let mut cuts = cuts.into_iter().collect::<Vec<_>>();
            cuts.sort_by_key(|p| {
                (
                    std::cmp::Reverse(priorities.get(p).copied().unwrap_or_default()),
                    *p,
                )
            });
            for p in cuts {
                accepted.insert(p);
                if line.plan(&accepted, exposed, tree).is_none() {
                    accepted.remove(&p);
                    rejected.insert(p);
                }
            }
        }
        rejected
    }

    pub fn apply(&self, b: &mut Board, tree: &BTreeSet<P>) -> Answer<()> {
        self.apply_exposing(b, tree, &BTreeSet::new())
    }

    pub(crate) fn apply_exposing(
        &self,
        b: &mut Board,
        tree: &BTreeSet<P>,
        exposed: &BTreeSet<P>,
    ) -> Answer<()> {
        let paths = self
            .selected(tree)
            .into_iter()
            .map(|(i, cuts)| {
                let line = &self.lines[i];
                Some((line, line.plan(&cuts, exposed, tree)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("地下带无法同时避开预留位置并保持配对")?;
        Self::install_paths(b, paths)
    }

    fn install_paths(b: &mut Board, paths: Vec<(&Line, Path)>) -> Answer<()> {
        let mut replaced = BTreeSet::new();
        let mut removed = BTreeSet::new();
        let mut new = Vec::new();
        for (line, path) in paths {
            let belt = line.belt;
            for (i, site) in line.sites.iter().enumerate() {
                if matches!(site, Site::Hidden | Site::Vacant(_)) {
                    continue;
                }
                replaced.insert(line.at(i));
                removed.insert(line.at(i));
            }
            for (i, j) in path {
                let a = line.at(i);
                let z = line.at(j);
                for k in [i, j].into_iter().take(if i == j { 1 } else { 2 }) {
                    if let Site::Vacant(from) = line.sites[k] {
                        let cargo = b.get(from).ok_or("地下带缺少原入口")?.cargo.clone();
                        let id = b.add(belt.ground, line.at(k), line.d, json!({}))?;
                        b.entities[id].cargo = cargo;
                    }
                }
                if i == j {
                    let e = &mut b.entities[b.occ[&a]];
                    e.name = belt.ground.into();
                    e.attrs = json!({});
                    removed.remove(&a);
                } else {
                    new.push(Tunnel {
                        a,
                        b: z,
                        d: line.d,
                        layer: belt.layer,
                    });
                    for (p, kind) in [(a, "input"), (z, "output")] {
                        let e = &mut b.entities[b.occ[&p]];
                        e.name = belt.underground.into();
                        e.attrs = json!({"type":kind});
                        removed.remove(&p);
                    }
                }
            }
        }
        if replaced.is_empty() {
            return Ok(());
        }
        b.tunnels.retain(|t| !replaced.contains(&t.a));
        b.tunnels.extend(new);
        remove(b, &removed);
        Ok(())
    }
}

/// Lengthen or merge existing crossings along each directed run. Maintain a
/// surface witness for each crossing, even when two runs pass under each other.
pub(crate) fn compact(b: &mut Board) -> Answer<()> {
    compact_with_inlets(b, false)
}

pub(crate) fn compact_with_inlets(b: &mut Board, adapt: bool) -> Answer<()> {
    if b.tunnels.iter().all(|t| t.layer == 3) {
        return Ok(());
    }
    let mut pins: BTreeSet<P> = b
        .tails
        .iter()
        .flat_map(|t| t.channel().chain([t.drop]))
        .collect();
    if adapt {
        // A change of belt tier uses a straight ground belt at the inlet.
        // Moving a mouth onto that belt extends the entire interface.
        for &(p, _, out) in &b.ports {
            let at = p.step(E, 1);
            if !out
                && b.get(at)
                    .is_some_and(|e| e.d == E && e.name.ends_with("transport-belt"))
            {
                pins.insert(at);
            }
        }
    }
    let options = Crossings::new(b, &pins);
    let mut exposed = BTreeSet::new();
    for t in b.tunnels.iter().filter(|t| t.layer != 3) {
        let mut blockers = t.inside().filter(|p| b.occ.contains_key(p));
        if let Some(p) = blockers.next() {
            if options.allows(p) && blockers.all(|q| options.allows(q)) {
                exposed.insert(p);
            }
        }
    }
    let none = BTreeSet::new();
    let mut paths = Vec::new();
    for line in &options.lines {
        if !line.sites.contains(&Site::Hidden) {
            continue;
        }
        let path = line
            .route(&none, &exposed, &none, Goal::Compact)
            .ok_or("地下带缺少可行的配对")?;
        if path
            .iter()
            .any(|&(i, j)| i < j && line.sites[i + 1..j].contains(&Site::Belt))
        {
            paths.push((line, path));
        }
    }
    Crossings::install_paths(b, paths)
}

pub(super) fn remove(b: &mut Board, removed: &BTreeSet<P>) {
    b.remove_unwired(removed);
}

/// An otherwise clear tunnel cannot be opened if a lateral belt would then feed
/// into it. Keep those spans available to the heat solver until it can place
/// a physical obstruction. All other clear spans become surface belts.
pub(super) fn open(b: &mut Board) -> Answer<()> {
    let mut keep = Vec::new();
    for t in std::mem::take(&mut b.tunnels) {
        let lateral = t.layer != 3 && t.inside().any(|p| sidefeed(b, p, t.d));
        if lateral {
            keep.push(t);
        } else {
            b.tunnels.push(t);
        }
    }
    b.open_spans()?;
    b.tunnels.extend(keep);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_crossings_use_the_full_span_of_each_tier() -> Answer<()> {
        for layer in [1, 4, 5, 7] {
            let tier = BeltTier::by_layer(layer).unwrap();
            let reach = tier.reach();
            for d in [N, E, S, W] {
                let p = |i| P(0, 0).step(d, i);
                let mut b = Board::default();
                b.underground(p(1), p(3), d, layer)?;
                b.add(HEAT, p(2), N, json!({}))?;
                for i in (0..1).chain(4..=reach) {
                    b.add(tier.ground, p(i), d, json!({}))?;
                    b.tag(p(i), "iron-ore");
                }
                compact(&mut b)?;
                let t = &b.tunnels[0];
                assert_eq!((t.a, t.b, t.d, t.layer), (p(0), p(reach), d, layer));
                assert_eq!(b.entities.len(), 3);
                for i in [0, reach] {
                    assert_eq!(b.get(p(i)).unwrap().cargo, ["iron-ore"]);
                }
                compact(&mut b)?;
                assert_eq!(b.entities.len(), 3);
            }
        }
        Ok(())
    }

    #[test]
    fn consecutive_crossings_share_a_tunnel_until_a_contact_intervenes() -> Answer<()> {
        let mut b = Board::default();
        for x in [0, 5] {
            b.underground(P(x, 0), P(x + 2, 0), E, 1)?;
            b.add(HEAT, P(x + 1, 0), N, json!({}))?;
        }
        for x in [3, 4] {
            b.belt(P(x, 0), E)?;
        }
        let mut merging = b.clone();
        compact(&mut merging)?;
        assert_eq!(merging.tunnels.len(), 1);
        assert_eq!(
            (merging.tunnels[0].a, merging.tunnels[0].b),
            (P(0, 0), P(7, 0))
        );
        assert_eq!(merging.entities.len(), 4);
        b.add("long-handed-inserter", P(3, 2), N, json!({}))?;
        compact(&mut b)?;
        assert!(b.get(P(3, 0)).is_some());
        assert_eq!(b.tunnels.len(), 2);
        Ok(())
    }

    #[test]
    fn surface_runs_remain_open_and_preserve_sensors_and_turns() -> Answer<()> {
        let mut b = Board::default();
        for x in 0..12 {
            b.belt(P(x, 0), E)?;
        }
        b.underground(P(12, 0), P(14, 0), E, 1)?;
        b.add(HEAT, P(13, 0), N, json!({}))?;
        let sensor = b.occ[&P(10, 0)];
        b.entities[sensor].attrs = json!({"control_behavior":{"circuit_read_hand_contents":true}});
        let pole = b.add("medium-electric-pole", P(10, 2), N, json!({}))?;
        b.wire(sensor, pole, 1);
        b.belt(P(15, 0), N)?;
        compact(&mut b)?;
        assert_eq!(b.tunnels.len(), 1);
        assert_eq!(b.tunnels[0].a, P(11, 0));
        assert_eq!(b.entities[b.wires[0][0] - 1].pos, P(10, 0));
        assert_eq!(b.get(P(15, 0)).unwrap().d, N);
        for x in 0..=10 {
            assert_eq!(b.get(P(x, 0)).unwrap().name, TURBO);
        }
        Ok(())
    }

    #[test]
    fn opposing_runs_inside_another_tier_do_not_share_endpoints() -> Answer<()> {
        let mut b = Board::default();
        b.belt(P(0, 0), E)?;
        b.underground(P(1, 0), P(7, 0), E, 1)?;
        for x in [2, 3] {
            b.add(EXPRESS, P(x, 0), W, json!({}))?;
        }
        b.underground(P(-5, -2), P(-5, 0), S, 1)?;
        b.add(HEAT, P(-5, -1), N, json!({}))?;
        compact(&mut b)?;
        assert_eq!(b.get(P(-5, 0)).unwrap().name, "turbo-underground-belt");
        assert_eq!(b.get(P(2, 0)).unwrap().name, EXPRESS);
        assert_eq!(b.tunnels.len(), 2);
        for t in &b.tunnels {
            assert_eq!(t.a.step(t.d, t.a.distance(t.b)), t.b);
            assert!(t.inside().any(|p| b.occ.contains_key(&p)));
        }
        Ok(())
    }

    #[test]
    fn crossing_another_run_keeps_a_surface_obstruction() -> Answer<()> {
        let mut b = Board::default();
        b.underground(P(0, 0), P(2, 0), E, 1)?;
        b.add(HEAT, P(1, 0), N, json!({}))?;
        for x in 3..=6 {
            b.belt(P(x, 0), E)?;
        }
        b.underground(P(4, -2), P(4, 2), S, 1)?;
        compact(&mut b)?;
        assert!(b.get(P(4, 0)).is_some());
        let n = b.entities.len();
        b.open_spans()?;
        assert_eq!(n, b.entities.len());
        Ok(())
    }

    #[test]
    fn reachable_intervals_match_individual_cut_plans() {
        let mut line = Line {
            first: P(0, 0),
            belt: BeltTier::by_layer(4).unwrap(),
            d: E,
            sites: vec![Site::Belt; 8],
        };
        let none = BTreeSet::new();
        for mut pattern in 0..4usize.pow(6) {
            for slot in &mut line.sites[1..7] {
                *slot = [
                    Site::Belt,
                    Site::Contact,
                    Site::Hidden,
                    Site::Vacant(line.first),
                ][pattern % 4];
                pattern /= 4;
            }
            for (i, feasible) in line.removable().into_iter().enumerate() {
                if line.sites[i] == Site::Belt {
                    let cut = BTreeSet::from([line.at(i)]);
                    assert_eq!(feasible, line.plan(&cut, &none, &cut).is_some());
                }
            }
        }
    }
}
