//! Cold-start dependencies form an AND/OR graph. All inputs of a burner
//! fuel recipe are required, but any reachable producer and any working
//! connection to each fluid box suffice. Propagate the latest thaw along
//! a path and take the earliest accepting alternative at every junction.
use super::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub(super) struct Chain {
    pub depth: usize,
    pub devices: Vec<usize>,
}

fn delivery(e: &Entity) -> bool {
    e.name.ends_with("-belt")
}

pub(super) fn chain(b: &Board, depth: impl Fn(&Entity) -> usize) -> Option<Chain> {
    deliveries(b, depth)?.into_values().min_by_key(|v| v.depth)
}

pub(super) fn deliveries(
    b: &Board,
    depth: impl Fn(&Entity) -> usize,
) -> Option<BTreeMap<P, Chain>> {
    let mut results = BTreeMap::new();
    let fuel = b
        .entities
        .iter()
        .find(|e| {
            e.name == "burner-inserter"
                && b.get(e.pos.step(e.d, -1)).is_some_and(|z| z.name == TOWER)
        })?
        .attrs["filters"][0]["name"]
        .as_str()?;
    let db = data();
    let flow = crate::pipeline::connections(b).ok()?;
    let mut input = vec![Vec::<Vec<usize>>::new(); b.entities.len()];
    let mut seed = vec![];
    let mut sinks = BTreeSet::new();
    let mut makers = BTreeSet::new();
    for (p, next) in flow {
        let i = b.occ[&p];
        if b.entities[i].name == FLUID {
            seed.push(i);
        } else {
            input[i].push(next.iter().map(|p| b.occ[p]).collect());
        }
    }
    let mut feeds = Vec::new();
    let mut direct = BTreeMap::new();
    for (i, e) in b.entities.iter().enumerate() {
        if delivery(e) {
            input[i].push(Vec::new());
        }
        if let Some(op) = db.recipes.get(&e.recipe) {
            if op.inputs.iter().any(|(k, _)| !db.is_fluid(k)) {
                continue;
            }
            if op.outputs.iter().any(|(name, _)| name == fuel) {
                makers.insert(i);
            }
            let sockets = e.sockets().ok()?;
            for (fluid, _) in &op.inputs {
                let group = input[i].len();
                input[i].push(vec![]);
                for s in sockets.iter().filter(|s| s.inlet && &s.fluid == fluid) {
                    let p = e.pos + P(s.dx, s.dy);
                    if let Some(&src) = b.occ.get(&p) {
                        if crate::pipeline::faces(&b.entities[src], s.direction ^ 2) {
                            input[i][group].push(src);
                        } else {
                            feeds.push((i, group, p.step(s.direction, -1), p, fluid));
                        }
                    }
                }
            }
            for s in sockets.iter().filter(|s| !s.inlet) {
                let p = e.pos + P(s.dx, s.dy);
                let Some(&to) = b.occ.get(&p) else {
                    continue;
                };
                if crate::pipeline::faces(&b.entities[to], s.direction ^ 2) {
                    if let Some(producers) = input[to].first_mut() {
                        producers.push(i);
                    }
                } else {
                    direct.insert((p, p.step(s.direction, -1), s.fluid.clone()), i);
                }
            }
        }
    }
    for (dst, k, p, q, fluid) in feeds {
        if let Some(&from) = direct.get(&(p, q, fluid.clone())) {
            input[dst][k].push(from);
        }
    }
    let jumps = b
        .tunnels
        .iter()
        .filter(|t| t.layer != 3)
        .map(|t| (t.a, t.b))
        .collect::<BTreeMap<_, _>>();
    for (i, e) in b.entities.iter().enumerate() {
        if delivery(e) {
            let end = jumps
                .get(&e.pos)
                .copied()
                .unwrap_or_else(|| e.pos.step(e.d, 1));
            if let Some(&to) = b.occ.get(&end).filter(|&&j| delivery(&b.entities[j])) {
                input[to][0].push(i);
            }
        } else if e.name.ends_with("-inserter") {
            let reach = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            let (Some(&from), Some(&to)) = (
                b.occ.get(&e.pos.step(e.d, reach)),
                b.occ.get(&e.pos.step(e.d, -reach)),
            ) else {
                continue;
            };
            if b.entities[to].name == TOWER && e.attrs["filters"][0]["name"] == fuel {
                input[i].push(vec![from]);
                sinks.insert(i);
            } else if makers.contains(&from) && delivery(&b.entities[to]) {
                input[i].push(vec![from]);
                input[to][0].push(i);
            }
        }
    }
    // Sources sharing a gas header can have different solid outlets.
    // Paths relying on an outlet gated by product consumption cannot
    // bootstrap a stopped factory when a continuous relief path exists.
    let mut coproducts = BTreeMap::<&str, Vec<usize>>::new();
    for (i, e) in b.entities.iter().enumerate() {
        let Some(op) = db.recipes.get(&e.recipe) else {
            continue;
        };
        if !op.inputs.iter().all(|(k, _)| db.is_fluid(k)) {
            continue;
        }
        for (item, _) in &op.outputs {
            if item != fuel && !db.is_fluid(item) {
                coproducts.entry(item).or_default().push(i);
            }
        }
    }
    let mut drains = BTreeMap::<usize, Chain>::new();
    let mut dependent = BTreeSet::new();
    for (item, sources) in coproducts {
        let alternatives = sources
            .iter()
            .filter_map(|&src| relief(b, src, item, &jumps, &depth).map(|v| (src, v)))
            .collect::<BTreeMap<_, _>>();
        if alternatives.is_empty() {
            continue;
        }
        dependent.extend(
            sources
                .into_iter()
                .filter(|i| !alternatives.contains_key(i)),
        );
        for (src, branch) in alternatives {
            let shared = drains.entry(src).or_insert_with(|| Chain {
                depth: 0,
                devices: vec![],
            });
            shared.depth = shared.depth.max(branch.depth);
            shared.devices.extend(branch.devices);
        }
    }
    let mut children = vec![vec![]; input.len()];
    let mut chosen = Vec::with_capacity(input.len());
    for (i, all) in input.iter().enumerate() {
        chosen.push(vec![None; all.len()]);
        for (k, group) in all.iter().enumerate() {
            for &from in group {
                children[from].push((i, k));
            }
        }
    }
    let mut queue = BinaryHeap::new();
    for i in seed {
        queue.push(Reverse((0usize, 0usize, i)));
    }
    while let Some(Reverse((d, n, i))) = queue.pop() {
        if sinks.contains(&i) {
            let mut seen = BTreeSet::new();
            let mut todo = vec![i];
            while let Some(q) = todo.pop() {
                if seen.insert(q) {
                    todo.extend(chosen[q].iter().flatten().copied());
                }
            }
            for src in seen.iter().copied().collect::<Vec<_>>() {
                if let Some(side) = drains.get(&src) {
                    seen.extend(side.devices.iter().copied());
                }
            }
            let arm = &b.entities[i];
            let tower = b.get(arm.pos.step(arm.d, -1))?;
            results.insert(
                tower.pos,
                Chain {
                    depth: d,
                    devices: seen.into_iter().collect(),
                },
            );
            continue;
        }
        for &(j, k) in &children[i] {
            if dependent.contains(&j) || chosen[j][k].is_some() {
                continue;
            }
            chosen[j][k] = Some(i);
            if chosen[j].iter().all(Option::is_some) {
                let next = d
                    .max(depth(&b.entities[j]))
                    .max(drains.get(&j).map_or(0, |r| r.depth));
                queue.push(Reverse((next, n + 1, j)));
            }
        }
    }
    Some(results)
}

/// The critical refill chain determines which towers can resume firing
/// before any external inventory is available to the thermal network.
pub(super) struct Start {
    pub active: BTreeSet<P>,
    pub depth: usize,
    pub devices: usize,
    pub ratio: f64,
    pub required_s: f64,
    pub overlap_s: f64,
}

mod window;

pub(super) fn starting(
    b: &Board,
    net: &super::network::Network,
    h: &Value,
    plan: &Plan,
) -> Option<Start> {
    let field = super::charge::potential(b, net, h)?;
    let needed = data().thermal.freezing - 15.;
    let depth = |e: &Entity| {
        e.contact()
            .filter_map(|p| b.get(p))
            .filter_map(|v| net.distance.get(&v.pos))
            .min()
            .copied()
            .unwrap_or_default()
    };
    let relative_cost = |e: &Entity| {
        if data().heat_watts.get(&e.name).is_none_or(|&w| w <= 0.) {
            return 0;
        }
        let warm = e
            .contact()
            .filter_map(|p| b.get(p))
            .filter_map(|v| field.trace.get(&v.pos))
            .map(|v| v.rise)
            .fold(0., f64::max);
        (1e6 * needed / warm.max(0.01)).round() as usize
    };
    let choices = deliveries(b, relative_cost)?;
    let mut active = BTreeSet::new();
    let mut ranked = Vec::new();
    for (&tower, chain) in &choices {
        let required = window::cycle(b, plan, chain);
        let overlap = window::shared(b, &field, chain);
        let ready = chain.depth <= 1_000_000 && overlap >= required;
        if ready {
            active.insert(tower);
        }
        ranked.push((!ready, chain.depth, tower, chain, required, overlap));
    }
    let (_, _, _, first, required_s, overlap_s) =
        ranked.into_iter().min_by_key(|v| (v.0, v.1, v.2))?;
    Some(Start {
        active,
        required_s,
        overlap_s,
        depth: first
            .devices
            .iter()
            .map(|&i| depth(&b.entities[i]))
            .max()
            .unwrap_or(0),
        devices: first.devices.len(),
        ratio: first.depth as f64 / 1e6,
    })
}

fn relief(
    b: &Board,
    source: usize,
    item: &str,
    jumps: &BTreeMap<P, P>,
    depth: &impl Fn(&Entity) -> usize,
) -> Option<Chain> {
    let mut choices = vec![];
    let mut hands = BTreeMap::<P, Vec<(usize, usize)>>::new();
    for (i, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name.ends_with("-inserter"))
    {
        if !crate::inserters::accepts(e, item) {
            continue;
        }
        let reach = if e.name == crate::inserters::LONG {
            2
        } else {
            1
        };
        let pick = e.pos.step(e.d, reach);
        let Some(&target) = b.occ.get(&e.pos.step(e.d, -reach)) else {
            continue;
        };
        if b.occ.get(&pick) == Some(&source) {
            choices.push((i, target));
        }
        if b.entities[target].name == "recycler" {
            hands.entry(pick).or_default().push((i, target));
        }
    }
    let mut best = None;
    for (arm, mut at) in choices {
        let mut path = vec![arm];
        let mut visited = BTreeSet::new();
        while visited.insert(at) {
            let e = &b.entities[at];
            let mut outlets = Vec::new();
            if delivery(e) {
                path.push(at);
                if let Some(list) = hands.get(&e.pos) {
                    outlets.extend_from_slice(list);
                }
            } else if e.name == "recycler" {
                outlets.push((arm, at));
            }
            for (hand, first) in outlets {
                let machine = &b.entities[first];
                let mouth = machine.recycler_drop();
                let Some(&next) = b
                    .occ
                    .get(&mouth)
                    .filter(|&&j| b.entities[j].name == "recycler")
                else {
                    continue;
                };
                let devices = path
                    .iter()
                    .copied()
                    .chain([hand, first, next])
                    .collect::<Vec<_>>();
                let peak = devices.iter().map(|&j| depth(&b.entities[j])).max()?;
                if best.as_ref().is_none_or(|v: &Chain| v.depth > peak) {
                    best = Some(Chain {
                        depth: peak,
                        devices,
                    });
                }
            }
            if !delivery(e) {
                break;
            }
            let z = jumps
                .get(&e.pos)
                .copied()
                .unwrap_or_else(|| e.pos.step(e.d, 1));
            let Some(&id) = b.occ.get(&z) else {
                break;
            };
            at = id;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initial_energy_is_local_to_each_fueled_source() -> Answer<()> {
        let mut b = Board::default();
        for x in [0, 60] {
            b.add(TOWER, P(x, 0), N, json!({}))?;
        }
        for x in 2..=58 {
            b.add(HEAT, P(x, 0), N, json!({}))?;
        }
        let net = super::super::network::Network::trace(&b)?;
        let field = |left, right| {
            let h = json!({"heat_joules":30_000_000.,"ignition":[
                {"x":0,"y":0,"count":left},{"x":60,"y":0,"count":right}]});
            super::super::charge::potential(&b, &net, &h).unwrap()
        };
        let offset = field(40, 0);
        let balanced = field(20, 20);
        assert!(offset.trace[&P(58, 0)].rise < data().thermal.freezing - 15.);
        assert!(balanced.trace[&P(58, 0)].rise >= data().thermal.freezing - 15.);
        assert!((balanced.trace[&P(2, 0)].rise - balanced.trace[&P(58, 0)].rise).abs() < 1e-6);
        Ok(())
    }
    #[test]
    fn blocked_coproduct_also_delays_the_first_refill() -> Answer<()> {
        let (b, _) = super::super::ignition::cell(50)?;
        let first = chain(&b, |e| if e.name == "recycler" { 31 } else { 1 }).unwrap();
        assert_eq!(first.depth, 31);
        assert_eq!(
            first
                .devices
                .iter()
                .filter(|&&i| b.entities[i].name == "recycler")
                .count(),
            2
        );
        assert!(first.devices.iter().any(|&i| b.entities[i].name == "pipe"));
        Ok(())
    }
}
