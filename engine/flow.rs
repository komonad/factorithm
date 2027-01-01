//! Allocate capacities before routing. Each shipment owns a directed path.
//! Forks redistribute both lanes. A two-sided merge consumes one lane per arm.

use crate::board::*;
use crate::catalog::{data, label, Map};
use crate::fabric::Link;
use crate::plan::{Answer, EPS};
use serde_json::json;
use std::collections::BTreeSet;

mod inputs;
mod lanes;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod origin;
mod sources;
mod transport;

pub(crate) fn shipment_pairs(
    k: &str,
    sources: &[Flow],
    sinks: &[Flow],
) -> Answer<Vec<(usize, usize)>> {
    let exact = sources::independent(sources, sinks);
    let ships = if let Some(v) = (!exact)
        .then(|| transport::spatial(sources, sinks))
        .flatten()
    {
        v
    } else {
        allocate(k, sources, sinks, None)?
    };
    Ok(ships.into_iter().map(|s| (s.a, s.z)).collect())
}

#[derive(Clone, Default)]
pub struct Bus {
    pub sources: Map<Vec<Flow>>,
    pub sinks: Map<Vec<Flow>>,
    pub margin: Option<f64>,
    pub draw_limits: Map<std::ops::RangeInclusive<f64>>,
    pub separate_draws: bool,
    pub spatial_inputs: bool,
    /// A separate producer supplies the other input of this merge.
    pub(crate) supplemented: BTreeSet<P>,
}

pub(crate) struct Feeder {
    pub y: i32,
    pub rate: f64,
    taps: Vec<usize>,
}

/// A complete splitter tree gives each tap at least one equal share of a
/// saturated input. Rank nearby peers together for a shorter first branch.
pub(crate) fn feeders(taps: &[Flow], capacity: f64) -> Vec<Feeder> {
    let mut rank: Vec<_> = (0..taps.len()).collect();
    rank.sort_by(|&a, &b| {
        let (a, b) = (&taps[a], &taps[b]);
        b.rate.total_cmp(&a.rate).then(a.pin.p.1.cmp(&b.pin.p.1))
    });
    let mut rows = Vec::new();
    let mut rest = rank.as_slice();
    while let Some(&first) = rest.first() {
        let mut n = 1;
        while 2 * n <= rest.len() && (2 * n) as f64 * taps[first].rate <= capacity + EPS {
            n *= 2;
        }
        let group = &rest[..n];
        rows.push(Feeder {
            y: group.iter().map(|&i| taps[i].pin.p.1).sum::<i32>() / n as i32,
            rate: group.iter().map(|&i| taps[i].rate).sum(),
            taps: group.to_vec(),
        });
        rest = &rest[n..];
    }
    rows.sort_by_key(|r| r.y);
    rows
}
impl Bus {
    pub fn add(&mut self, mut t: Flow, offset: P, source: bool) {
        t.pin = t.pin.shift(offset);
        let group = if source {
            &mut self.sources
        } else {
            &mut self.sinks
        };
        group.entry(t.name.clone()).or_default().push(t);
    }
    pub(crate) fn add_consumers(&mut self, graph: &crate::synthesis::Graph, offsets: &[P]) {
        for &z in &graph.external {
            let sink = graph.sink(z);
            let block = &graph.blocks[z.owner];
            if block.kind == "join" && block.details["provider"].is_u64() {
                self.supplemented.insert(sink.pin.p + offsets[z.owner]);
            }
            self.add(sink.clone(), offsets[z.owner], false);
        }
    }
    pub fn median(&self, k: &str, source: bool, h: i32) -> i32 {
        let group = if source { &self.sources } else { &self.sinks };
        let mut ys = group
            .get(k)
            .into_iter()
            .flatten()
            .map(|t| t.pin.p.1)
            .collect::<Vec<_>>();
        ys.sort_unstable();
        if ys.is_empty() {
            return h / 2;
        }
        // Every row in the median interval minimizes total vertical travel.
        // Its midpoint balances the two central branches.
        (ys[(ys.len() - 1) / 2] + ys[ys.len() / 2]) / 2
    }
}

struct Shipment {
    a: usize,
    z: usize,
    q: f64,
    start: Pin,
    end: Pin,
}

fn allocate(
    k: &str,
    sources: &[Flow],
    sinks: &[Flow],
    margin: Option<f64>,
) -> Answer<Vec<Shipment>> {
    let provided: Vec<_> = sources.iter().map(|v| v.rate).collect();
    let needed: Vec<_> = sinks.iter().map(|v| v.rate).collect();
    if (needed.iter().sum::<f64>() - provided.iter().sum::<f64>()).abs() > EPS {
        return Err(format!("{} 的端口供需不平衡", label(k)));
    }
    if let Some(reserve) = margin.filter(|_| sources.iter().all(|s| s.pin.p.0 == 0)) {
        let groups = feeders(sinks, data().belt_rate(k) / reserve);
        if groups.len() == sources.len()
            && groups
                .iter()
                .zip(sources)
                .all(|(g, s)| (g.rate - s.rate).abs() <= EPS)
        {
            let mut shipments = Vec::with_capacity(sinks.len());
            for (a, group) in groups.into_iter().enumerate() {
                for z in group.taps {
                    shipments.push(Shipment {
                        a,
                        z,
                        q: sinks[z].rate,
                        start: sources[a].pin,
                        end: sinks[z].pin,
                    });
                }
            }
            return Ok(shipments);
        }
    }
    let distance = |i: usize, j: usize| {
        let a = sources[i].pin.next();
        let z = sinks[j].pin.before();
        a.distance(z) + (a.0 - z.0).max(0) / 2
    };
    let forward = sources.len() <= sinks.len();
    let pairs = if forward {
        crate::allocation::whole(&needed, &provided, distance)
    } else {
        crate::allocation::whole(&provided, &needed, |i, j| distance(j, i))
    };
    if let Some(order) = pairs {
        return Ok(order
            .into_iter()
            .enumerate()
            .map(|(a, b)| {
                let (i, j) = if forward { (b, a) } else { (a, b) };
                Shipment {
                    a: i,
                    z: j,
                    q: provided[i].min(needed[j]),
                    start: sources[i].pin,
                    end: sinks[j].pin,
                }
            })
            .collect());
    }
    let mut a = sources.to_vec();
    let mut z = sinks.to_vec();
    let mut result = Vec::new();
    loop {
        let mut best = None;
        for (i, u) in a.iter().enumerate().filter(|(_, u)| u.rate > EPS) {
            for (j, v) in z.iter().enumerate().filter(|(_, v)| v.rate > EPS) {
                let q = u.rate.min(v.rate);
                let exact = (u.rate - v.rate).abs() < EPS;
                let dist = u.pin.next().distance(v.pin.before());
                let backward = (u.pin.p.0 - v.pin.p.0).max(0);
                let key = (!exact, dist + backward / 2, -(q * 1e3).round() as i32, i, j);
                best = Some(best.map_or(key, |s: (bool, i32, i32, usize, usize)| s.min(key)));
            }
        }
        let Some((_, _, _, i, j)) = best else {
            break;
        };
        let q = a[i].rate.min(z[j].rate);
        result.push(Shipment {
            a: i,
            z: j,
            q,
            start: a[i].pin,
            end: z[j].pin,
        });
        a[i].rate -= q;
        z[j].rate -= q;
    }
    if a.iter().chain(&z).any(|v| v.rate > EPS) {
        return Err(format!("{} 缺少供料或出货端点", label(k)));
    }
    Ok(result)
}

struct Hubs<'a> {
    b: &'a mut Board,
    size: P,
    guard: BTreeSet<P>,
    links: Vec<Link>,
    clearance: bool,
    spread: bool,
    distributed: bool,
}

#[derive(Clone, Copy)]
struct Junction {
    anchor: P,
    trunk: Pin,
    pair: [Pin; 2],
    close: Option<P>,
    d: u8,
}

impl Hubs<'_> {
    fn free(&self, p: P) -> bool {
        p.0 > 0
            && p.0 < self.size.0 - 1
            && p.inside(self.size)
            && !self.guard.contains(&p)
            && !self.b.reserved.contains(&p)
            && !self.b.occ.contains_key(&p)
    }
    fn junction(&mut self, pin: Pin, want: [P; 2], fork: bool, lanes: bool) -> Answer<Junction> {
        let heat = crate::heat::Clearance::new(self.b, self.size, &self.guard);
        let near = if fork { pin.next() } else { pin.before() };
        // Project the trunk onto the rectangle spanned by both children.
        // Moving the fork toward that median keeps parallel runs short and
        // leaves room at the bank for adjacent input belts.
        let spread = self.spread && fork;
        let center = if spread {
            let [a, b] = want;
            let axis = |p: i32, i: i32, j: i32| (p + 2 * p.clamp(i.min(j), i.max(j))) / 3;
            P(axis(near.0, a.0, b.0), axis(near.1, a.1, b.1))
        } else {
            near
        };
        let crowded = self.size.area() > 6000;
        let mut best = None;
        let mut cost = i32::MAX;
        for r in 0..=self.size.0.max(self.size.1).min(36) {
            for y in -r..=r {
                for x in -r..=r {
                    if x.abs().max(y.abs()) != r {
                        continue;
                    }
                    let p = center + P(x, y);
                    if !self.free(p) {
                        continue;
                    }
                    for d in [E, S, N, W] {
                        let face = (d + 1) % 4;
                        let other = p.step(face, 1);
                        let anchor = P(p.0.max(other.0), p.1.max(other.1));
                        if !lanes
                            && (!self.free(other)
                                || !self.free(other.step(d, 1))
                                || !self.free(other.step(d, -1)))
                        {
                            continue;
                        }
                        if !self.free(p.step(d, 1)) || !self.free(p.step(d, -1)) {
                            continue;
                        }
                        let mut node = if lanes {
                            if !self.free(other) || !self.free(p.step(face, -1)) {
                                continue;
                            }
                            Junction {
                                anchor: p,
                                trunk: Pin::new(p, d),
                                pair: [Pin::new(p, face), Pin::new(p, (face + 2) % 4)],
                                close: Some(p.step(d, -1)),
                                d,
                            }
                        } else {
                            Junction {
                                anchor,
                                trunk: Pin::new(p, d),
                                pair: [Pin::new(p, d), Pin::new(other, d)],
                                close: Some(other.step(d, if fork { -1 } else { 1 })),
                                d,
                            }
                        };
                        let approach = |p: Pin| if fork { p.next() } else { p.before() };
                        let trunk = if fork {
                            node.trunk.before()
                        } else {
                            node.trunk.next()
                        };
                        if !lanes && !self.free(trunk) {
                            continue;
                        }
                        let [a, z] = node.pair.map(approach);
                        // A one-tile pocket beside a dense bank can accept a splitter
                        // footprint but leave its trunk with no legal predecessor.
                        if self.clearance && node.runways(fork).iter().any(|&p| !self.free(p)) {
                            continue;
                        }
                        let same = a.distance(want[0]) + z.distance(want[1]);
                        let flip = a.distance(want[1]) + z.distance(want[0]);
                        if flip < same {
                            node.pair.swap(0, 1);
                        }
                        let crowd = if crowded {
                            if [a, z, trunk].iter().any(|q| {
                                q.neighbors().iter().filter(|&&u| self.free(u)).count() <= 1
                            }) {
                                continue;
                            }
                            square(p, 5).filter(|&u| !self.free(u)).count() as i32
                        } else {
                            0
                        };
                        let body = [p, other];
                        let penalty =
                            heat.score(&body[..if lanes { 1 } else { 2 }], &[a, z, trunk]);
                        let score = penalty
                            + (if self.spread { 1 } else { 3 }) * trunk.distance(near)
                            + same.min(flip)
                            + i32::from(pin.d != d) * 2
                            + crowd * 2;
                        if score < cost {
                            cost = score;
                            best = Some(node);
                        }
                    }
                }
            }
            if r >= if crowded { 7 } else { 4 } && best.is_some() {
                break;
            }
        }
        let node = best.ok_or("没有可用的分合流位置")?;
        if lanes {
            self.b.belt(node.anchor, node.d)?;
        } else {
            self.b
                .add("turbo-splitter", node.anchor, node.d, json!({}))?;
        }
        if let Some(p) = node.close {
            self.b.reserved.insert(p);
        }
        self.guard.insert(if fork {
            node.trunk.before()
        } else {
            node.trunk.next()
        });
        self.guard
            .extend(node.pair.map(|p| if fork { p.next() } else { p.before() }));
        if self.clearance {
            self.guard.extend(node.runways(fork));
        }
        Ok(node)
    }
    fn tree(
        &mut self,
        flow: &Flow,
        mut groups: Vec<usize>,
        ships: &mut [Shipment],
        fork: bool,
    ) -> Answer<()> {
        if groups.len() == 1 {
            let edge = &mut ships[groups[0]];
            if fork {
                edge.start = flow.pin;
            } else {
                edge.end = flow.pin;
            }
            return Ok(());
        }
        if groups.is_empty() {
            return Err("孤立的物料端口".into());
        }
        if self.spread
            && fork
            && groups.len() == 2
            && self.through(flow, [groups[0], groups[1]], ships)
        {
            return Ok(());
        }
        let far = |i: usize| {
            if fork {
                ships[i].end.p
            } else {
                ships[i].start.p
            }
        };
        let span = |axis: fn(P) -> i32| {
            let x = groups.iter().map(|&i| axis(far(i)));
            x.clone().max().unwrap() - x.min().unwrap()
        };
        if self.distributed && span(|p| p.0) > span(|p| p.1) {
            groups.sort_by_key(|&i| far(i));
        } else {
            groups.sort_by_key(|&i| (far(i).1, far(i).0));
        }
        let mut split = 1usize;
        let mut partial = 0.;
        let mut diff = f64::MAX;
        for (i, &s) in groups[..groups.len() - 1].iter().enumerate() {
            partial += ships[s].q;
            let d = (partial * 2. - flow.rate).abs();
            if d < diff {
                diff = d;
                split = i + 1;
            }
        }
        if self.spread && fork && groups.len().is_power_of_two() {
            split = groups.len() / 2;
        }
        let rest = groups.split_off(split);
        let halves = [groups, rest];
        let desired = halves.each_ref().map(|v| far(v[v.len() / 2]));
        let q = halves
            .each_ref()
            .map(|v| v.iter().map(|&i| ships[i].q).sum::<f64>());
        let lanes = !fork
            && q.iter()
                .all(|x| *x <= data().belt_rate(&flow.name) / 2. + EPS);
        let node = self.junction(flow.pin, desired, fork, lanes)?;
        let (from, to) = if fork {
            (flow.pin, node.trunk)
        } else {
            (node.trunk, flow.pin)
        };
        self.links.push(Link {
            from,
            to,
            item: flow.name.clone(),
            rate: flow.rate,
        });
        for (side, part) in halves.into_iter().enumerate() {
            let new = Flow {
                name: flow.name.clone(),
                rate: q[side],
                pin: node.pair[side],
            };
            self.tree(&new, part, ships, fork)?;
        }
        Ok(())
    }
}

impl Junction {
    fn runways(self, fork: bool) -> [P; 3] {
        let outward = if fork { 2 } else { -2 };
        let [a, b] = self.pair.map(|p| p.p.step(p.d, outward));
        [self.trunk.p.step(self.trunk.d, -outward), a, b]
    }
}

pub fn connect(bus: Bus, b: &mut Board, size: P) -> Answer<Vec<Link>> {
    connect_avoiding(bus, b, size, &[])
}

pub(crate) fn connect_avoiding(
    bus: Bus,
    b: &mut Board,
    size: P,
    fixed: &[Link],
) -> Answer<Vec<Link>> {
    wire(bus, b, size, fixed, false)
}

pub(crate) fn distributed(bus: Bus, b: &mut Board, size: P, fixed: &[Link]) -> Answer<Vec<Link>> {
    wire(bus, b, size, fixed, true)
}

fn wire(
    mut bus: Bus,
    b: &mut Board,
    size: P,
    fixed: &[Link],
    distributed: bool,
) -> Answer<Vec<Link>> {
    let mut guard = fixed
        .iter()
        .flat_map(|link| [link.from.next(), link.to.before()])
        .collect::<BTreeSet<_>>();
    let mut incoming = std::collections::BTreeMap::<P, &Flow>::new();
    let mut joined = BTreeSet::new();
    let mut direct = Vec::new();
    for (map, out) in [(&bus.sources, true), (&bus.sinks, false)] {
        for v in map.values().flatten() {
            let p = if out { v.pin.next() } else { v.pin.before() };
            if !guard.insert(p) {
                // When a compatible source and sink face the same open tile,
                // that tile is the complete transfer, including a possible turn.
                let Some(source) = incoming.get(&p).copied().filter(|a| {
                    !out && a.name == v.name
                        && (a.rate - v.rate).abs() <= EPS
                        && (a.pin.d + 2) % 4 != v.pin.d
                        && joined.insert(p)
                }) else {
                    return Err(format!("{} 端口接近路径重叠 {p:?}", label(&v.name)));
                };
                direct.push(Link {
                    from: source.pin,
                    to: v.pin,
                    item: v.name.clone(),
                    rate: v.rate,
                });
            }
            if out {
                incoming.insert(p, v);
            }
            b.reserved.remove(&p);
        }
    }
    if !joined.is_empty() {
        for rows in bus.sources.values_mut() {
            rows.retain(|v| !joined.contains(&v.pin.next()));
        }
        for rows in bus.sinks.values_mut() {
            rows.retain(|v| !joined.contains(&v.pin.before()));
        }
    }
    // A fixed pipe end needs at least one open face before allocating junctions.
    for (p, d, _) in &b.faces {
        if b.get(*p).is_some_and(|e| e.name == "pipe") {
            guard.insert(p.step(*d, 1));
        }
    }
    for &(p, ref k, out) in &b.ports {
        if data().is_fluid(k) {
            for i in 1..=2 {
                guard.insert(p.step(if out { W } else { E }, i));
            }
        }
    }
    let spread = distributed || bus.margin.is_some();
    let clearance = spread || guard.len() >= 256;
    if clearance {
        for (map, sign) in [(&bus.sources, 2), (&bus.sinks, -2)] {
            guard.extend(map.values().flatten().map(|f| f.pin.p.step(f.pin.d, sign)));
        }
    }
    let mut hubs = Hubs {
        b,
        size,
        guard,
        links: direct,
        clearance,
        spread,
        distributed,
    };
    let mut assignments = Map::new();
    if distributed {
        for (k, sources) in &mut bus.sources {
            if let Some(sinks) = bus.sinks.get(k) {
                if sources::independent(sources, sinks) {
                    continue;
                }
                let bounds = bus.draw_limits.get(k);
                if bus.spatial_inputs && bounds.is_none() {
                    if let Some(ships) = transport::spatial(sources, sinks) {
                        assignments.insert(k.clone(), ships);
                        continue;
                    }
                }
                let pool = if !bus.separate_draws
                    && bounds.is_none_or(|limit| {
                        sources
                            .iter()
                            .all(|s| s.rate + EPS >= *limit.start() && s.rate <= *limit.end() + EPS)
                    }) {
                    sources::pool(k, sources, sinks)
                } else {
                    None
                };
                if let Some(bounds) = bounds {
                    if let Some(ships) =
                        hubs.grouped_draws(k, sources, sinks, bounds, pool.is_some())?
                    {
                        assignments.insert(k.clone(), ships);
                        continue;
                    }
                }
                *sources = hubs.gather(k, std::mem::take(sources), sinks, pool)?;
            }
        }
    }
    for (k, sources) in &mut bus.sources {
        let sinks = bus
            .sinks
            .get(k)
            .ok_or_else(|| format!("{} 缺少接收端", label(k)))?;
        let balanced = if let Some(ships) = assignments.remove(k) {
            Some(ships)
        } else if distributed && !sources::independent(sources, sinks) {
            hubs.exchange(k, sources, sinks, &bus.supplemented, fixed)?
        } else {
            None
        };
        let mut ships = match balanced {
            Some(v) => v,
            None => allocate(k, sources, sinks, bus.margin)?,
        };
        for (group, fork) in [(&*sources, true), (sinks, false)] {
            for (id, v) in group.iter().enumerate() {
                let indexes = ships
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let node = if fork { s.a } else { s.z };
                        (id == node).then_some(i)
                    })
                    .collect();
                hubs.tree(v, indexes, &mut ships, fork)?;
            }
        }
        for edge in ships {
            hubs.links.push(Link {
                item: k.clone(),
                rate: edge.q,
                from: edge.start,
                to: edge.end,
            });
        }
    }
    if let Some(k) = bus.sinks.keys().find(|k| !bus.sources.contains_key(*k)) {
        return Err(format!("{} 缺少供料端", label(k)));
    }
    Ok(hubs.links)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_input_tree_supplies_each_leaf_before_backpressure() {
        let name = "iron-plate";
        let taps = [22., 36., 20., 85., 12., 64., 36., 51., 4., 4., 4.]
            .into_iter()
            .enumerate()
            .map(|(i, rate)| Flow::new(name, rate, P(30, 2 * i as i32), E))
            .collect::<Vec<_>>();
        let margin = 1.2;
        let cap = data().belt_rate(name) / margin;
        let groups = feeders(&taps, cap);
        assert!(groups.len() < taps.len());
        let sources = groups
            .iter()
            .enumerate()
            .map(|(i, g)| Flow::new(name, g.rate, P(0, i as i32), E))
            .collect::<Vec<_>>();
        let assigned = allocate(name, &sources, &taps, Some(margin)).unwrap();
        assert_eq!(assigned.len(), taps.len());
        for (i, g) in groups.iter().enumerate() {
            let n = g.taps.len();
            assert!(n.is_power_of_two());
            for &id in &g.taps {
                assert!(taps[id].rate * n as f64 <= cap + EPS);
                assert!(assigned.iter().any(|s| s.a == i && s.z == id));
            }
        }
    }

    #[test]
    fn even_terminal_groups_center_the_two_inner_branches() {
        let mut bus = Bus::default();
        for y in [19, 2, 8, 14] {
            bus.add(Flow::new("iron-plate", 15., P(4, y), E), P(0, 0), true);
        }
        assert_eq!(bus.median("iron-plate", true, 20), 11);
        bus.add(Flow::new("iron-plate", 15., P(4, 9), E), P(0, 0), true);
        assert_eq!(bus.median("iron-plate", true, 20), 9);
        assert_eq!(bus.median("iron-plate", false, 20), 10);
    }

    #[test]
    fn outlets_use_the_same_lane_count_as_the_terminal_bank() {
        for (rate, count) in [(120., 1), (121., 2), (240., 2), (241., 4)] {
            assert_eq!(crate::floor::outlet_lanes("iron-plate", rate), count);
        }
        assert_eq!(crate::floor::outlet_lanes("water", 6000.), 1);
    }

    #[test]
    fn consecutive_pickups_share_only_single_material_tracks() {
        let name = "iron-plate";
        let rows = |mixed| {
            let mut b = Board::default();
            let mut bus = Bus {
                margin: Some(1.12),
                ..Bus::default()
            };
            let source = P(0, 5);
            b.port(source, name, false).unwrap();
            bus.add(Flow::new(name, 75., source, E), P(0, 0), true);
            for (x, rate) in [(6, 35.), (14, 40.)] {
                for i in x..x + 3 {
                    let p = P(i, 5);
                    b.belt(p, E).unwrap();
                    b.tag(p, name);
                    if mixed {
                        b.tag(p, "copper-plate");
                    }
                }
                b.reserved.insert(P(x + 3, 5));
                bus.add(Flow::new(name, rate, P(x, 5), E), P(0, 0), false);
            }
            let links = connect(bus, &mut b, P(22, 12)).unwrap();
            (b, links)
        };
        let (mut b, links) = rows(false);
        assert_eq!(links.len(), 2);
        assert!(links
            .iter()
            .any(|l| l.from.p == P(0, 5) && l.to.p == P(6, 5) && l.rate == 75.));
        assert!(links
            .iter()
            .any(|l| l.from.p == P(8, 5) && l.to.p == P(14, 5) && l.rate == 40.));
        crate::fabric::route(&mut b, P(22, 12), &links, 0).unwrap();
        assert!(!b.reserved.contains(&P(9, 5)));
        assert!(b.reserved.contains(&P(17, 5)));
        let (b, links) = rows(true);
        assert_eq!(links.len(), 3);
        assert!(b.entities.iter().any(|e| e.name == "turbo-splitter"));
    }

    #[test]
    fn single_tile_between_terminals_serves_one_unbranched_flow() {
        let run = |rate, dir| {
            let mut b = Board::default();
            let mut bus = Bus::default();
            b.belt(P(2, 2), E)?;
            b.belt(P(3, 2).step(dir, 1), dir)?;
            bus.add(Flow::new("iron-plate", 120., P(2, 2), E), P(0, 0), true);
            bus.add(
                Flow::new("iron-plate", rate, P(3, 2).step(dir, 1), dir),
                P(0, 0),
                false,
            );
            let links = connect(bus, &mut b, P(7, 5))?;
            crate::fabric::route(&mut b, P(7, 5), &links, 0)?;
            Ok::<_, String>(b.get(P(3, 2)).unwrap().d)
        };
        assert_eq!(run(120., E).unwrap(), E);
        assert_eq!(run(120., S).unwrap(), S);
        assert!(run(90., E).is_err());
        assert!(run(120., W).is_err());
    }
}
