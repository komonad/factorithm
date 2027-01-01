//! Limit fresh material at the factory boundary. Work already on mixed
//! belts can drain independently, including by-products of local recovery.
mod orbit;

use crate::{
    board::{Board, Entity, E, P, W},
    catalog::data,
    plan::{Answer, Job, Plan},
    report::Candidate,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const BELT_REACH: f64 = 9.;

fn distance(a: &Entity, z: &Entity) -> f64 {
    let (x, y) = a.center();
    let (u, v) = z.center();
    (x - u).hypot(y - v)
}

fn ground(e: &Entity) -> bool {
    e.name.ends_with("transport-belt") && e.attrs.get("control_behavior").is_none()
}

// The first pickup is a cut in the inlet path. A later gate would leave
// at least one consumer drawing from the unregulated part of the belt.
fn feeds(b: &Board, feed: &str) -> Answer<Vec<Vec<usize>>> {
    let claims = b
        .entities
        .iter()
        .filter_map(|e| e.stroke().map(|s| s.pickup.tile))
        .collect::<BTreeSet<_>>();
    let mut groups = Vec::new();
    for &(p, ref item, out) in &b.ports {
        if out || item != feed {
            continue;
        }
        let mut point = p.step(E, 1);
        let mut group = Vec::new();
        while let Some(&i) = b.occ.get(&point) {
            let e = &b.entities[i];
            if !ground(e)
                || e.d != E
                || claims.contains(&point)
                || e.cargo.iter().any(|k| k != feed)
            {
                break;
            }
            group.push(i);
            point = point.step(E, 1);
        }
        if group.is_empty() {
            return Err(format!("进料端 {p:?} 在第一次取料前没有可控的直带"));
        }
        groups.push(group);
    }
    if groups.is_empty() {
        return Err("没有可控的原料带".into());
    }
    Ok(groups)
}

fn sensors(b: &Board, item: &str) -> Answer<Vec<usize>> {
    let mut ports = b.ports.iter().filter(|(_, name, out)| *out && name == item);
    let &(out, _, _) = ports.next().ok_or("缺少成品出口")?;
    if ports.next().is_some() {
        return Err("多个独立出口需要各自的库存信号".into());
    }
    let mut point = out.step(W, 1);
    let mut sensors = Vec::new();
    while let Some(&i) = b.occ.get(&point) {
        let e = &b.entities[i];
        if !ground(e) || e.d != E || e.cargo.len() != 1 || e.cargo[0] != item {
            break;
        }
        sensors.push(i);
        point = point.step(W, 1);
    }
    if sensors.is_empty() {
        return Err("末端缺少可读的单品输送带".into());
    }
    Ok(sensors)
}

#[derive(Debug)]
struct Network {
    color: usize,
    gates: Vec<usize>,
    edges: Vec<(usize, usize)>,
}

fn connect(b: &Board, sensors: &[usize], inlets: &[Vec<usize>], color: usize) -> Option<Network> {
    let mut busy = BTreeSet::new();
    for &[a, i, z, j] in &b.wires {
        // Belt readers and conditions can affect both wire colors.
        // Poles relay the two networks independently.
        if i == color || !b.entities[a - 1].is_pole() {
            busy.insert(a - 1);
        }
        if j == color || !b.entities[z - 1].is_pole() {
            busy.insert(z - 1);
        }
    }
    if sensors.iter().any(|i| busy.contains(i)) {
        return None;
    }
    let mut reach = b
        .entities
        .iter()
        .enumerate()
        .filter(|(i, e)| e.is_pole() && !busy.contains(i))
        .filter_map(|(i, e)| crate::power::wire_reach(e).map(|d| (i, d)))
        .collect::<BTreeMap<_, _>>();
    let mut gates = Vec::new();
    let mut groups = BTreeMap::new();
    let mut entry = BTreeMap::new();
    let poles = reach.clone();
    for (g, options) in inlets.iter().enumerate() {
        for (depth, &i) in options
            .iter()
            .enumerate()
            .filter(|(_, i)| !busy.contains(i))
        {
            // A gate close to the boundary stops the incoming line before
            // material spreads and can relay a signal to adjacent inlets.
            let gap = poles
                .iter()
                .map(|(&p, &r)| {
                    (distance(&b.entities[i], &b.entities[p]) - r.min(BELT_REACH)).max(0.)
                })
                .fold(f64::INFINITY, f64::min);
            entry.insert(i, ((gap * 1024.).round() as u64, depth));
            groups.insert(i, g);
            reach.insert(i, BELT_REACH);
        }
    }
    // The readout is a contiguous run. Its minimum-length tree is
    // the chain of adjacent tiles, independent of the feed positions.
    let mut edges = sensors.windows(2).map(|v| (v[1], v[0])).collect::<Vec<_>>();
    let mut connected = sensors.iter().copied().collect::<BTreeSet<_>>();
    let mut remaining = (0..inlets.len()).collect::<BTreeSet<_>>();
    // Expand a shortest-path tree through unused pole connectors. A belt
    // that belongs to an inlet is eligible only as that inlet's gate.
    while !remaining.is_empty() {
        use std::{cmp::Reverse, collections::BinaryHeap};
        let mut queue = BinaryHeap::new();
        for &i in &connected {
            queue.push(Reverse((0usize, (0u64, 0usize), 0u64, i, i)));
        }
        let mut prev = BTreeMap::new();
        let mut next = loop {
            let Reverse((hops, _, span, i, from)) = queue.pop()?;
            if prev.contains_key(&i) {
                continue;
            }
            prev.insert(i, from);
            if !connected.contains(&i) {
                if let Some(&group) = groups.get(&i) {
                    if remaining.remove(&group) {
                        gates.push(i);
                        break i;
                    }
                    continue;
                }
            }
            let source = reach.get(&i).copied().unwrap_or(BELT_REACH);
            for (&j, &limit) in &reach {
                if prev.contains_key(&j) || connected.contains(&j) {
                    continue;
                }
                let d = distance(&b.entities[i], &b.entities[j]);
                if d <= limit.min(source) {
                    queue.push(Reverse((
                        hops + 1,
                        entry.get(&j).copied().unwrap_or_default(),
                        span + (d * 1024.).round() as u64,
                        j,
                        i,
                    )));
                }
            }
        };
        while connected.insert(next) {
            let parent = prev[&next];
            edges.push((next, parent));
            next = parent;
        }
    }
    Some(Network {
        color,
        gates,
        edges,
    })
}

fn threshold(b: &Board, sensors: &[usize], item: &str) -> usize {
    let tiles = sensors
        .iter()
        .map(|&i| b.entities[i].pos)
        .collect::<BTreeSet<P>>();
    let mut batch = 0;
    for arm in &b.entities {
        if arm.stroke().is_some_and(|s| tiles.contains(&s.drop.tile)) {
            let hand = crate::inserters::hand_capacity(&arm.name);
            batch += arm.attrs["override_stack_size"]
                .as_u64()
                .map_or(hand, |n| hand.min(n as usize))
                .min(data().stack(item));
        }
    }
    // Insertion may fill just one lane. Reserve space for a discharge
    // round while retaining at least half a lane as a restart buffer.
    let lane = 4 * sensors.len();
    lane - batch.max(1).min(lane / 2)
}

fn install(b: &mut Board, plan: &Plan) -> Answer<Value> {
    let mut products = plan.outputs_s.keys();
    let product = products.next().ok_or("缺少成品")?;
    if products.next().is_some() || data().is_fluid(product) {
        return Err("成品带库存控制需要单一固体产物".into());
    }
    let mut feeds_in = plan.inputs_s.keys().filter(|k| !data().is_fluid(k));
    let material = feeds_in.next().ok_or("缺少固体原料")?;
    if feeds_in.next().is_some() {
        return Err("多种外供原料需要独立的进料控制".into());
    }
    let inlets = feeds(b, material)?;
    let sensors = sensors(b, product)?;
    let network = [2, 1]
        .into_iter()
        .find_map(|color| connect(b, &sensors, &inlets, color))
        .ok_or("现有电网没有连接所有进料口的空闲信号线路")?;
    let limit = threshold(b, &sensors, product);
    for &i in &sensors {
        b.entities[i].attrs["control_behavior"] =
            json!({"circuit_read_hand_contents":true,"circuit_contents_read_mode":1});
    }
    for &i in &network.gates {
        b.entities[i].attrs["control_behavior"] = json!({"circuit_enabled":true,
          "circuit_condition":{"first_signal":{"type":"item","name":product},"comparator":"<","constant":limit}});
    }
    for &(x, y) in &network.edges {
        b.wire(x, y, network.color);
    }
    let positions = |ids: &[usize]| {
        ids.iter()
            .map(|&i| b.entities[i].center())
            .collect::<Vec<_>>()
    };
    Ok(
        json!({"installed":true,"feed":material,"product":product,"threshold":limit,
       "sensors":positions(&sensors),"gates":positions(&network.gates),"wire_count":network.edges.len(),
       "wire":if network.color==2{"green"}else{"red"}}),
    )
}

// A single exported cargo can stop every fresh solid input only if
// there are no other external consumers sharing that feed.
fn controls_launch(plan: &Plan) -> bool {
    if plan.nodes.len() != 1 || !plan.outputs_s.is_empty() || orbit::target(plan).is_none() {
        return false;
    }
    let mut solids = plan.inputs_s.keys().filter(|k| !data().is_fluid(k));
    let Some(feed) = solids.next() else { return false };
    solids.next().is_none() && plan.processes.iter()
        .any(|op| op.machine == "recycler" && op.inputs.contains_key(feed))
}

pub(crate) fn controlled_report(
    job: &Job,
    candidate: &Candidate,
    plan: &Plan,
    attempts: usize,
    solved: usize,
) -> Value {
    let actual = candidate.dispatch.as_deref().unwrap_or(plan);
    let freighter = controls_launch(actual);
    if !job.demand_control && !freighter {
        return candidate.report(plan, attempts, solved);
    }
    let mut copy = candidate.clone();
    let control = job
        .inserters
        .scope(|| if freighter {orbit::install(&mut copy.b,actual)}else{install(&mut copy.b,actual)})
        .unwrap_or_else(|reason| json!({"installed":false,"reason":reason}));
    let mut report = copy.report(plan, attempts, solved);
    report["demand_control"] = control;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, N, POLE};

    fn board() -> Answer<Board> {
        let mut b = Board::default();
        for y in [1, 2] {
            b.port(P(0, y), "iron-plate", false)?;
            for x in 1..=if y == 1 { 14 } else { 3 } {
                let p = P(x, y);
                b.belt(p, E)?;
                b.tag(p, "iron-plate");
            }
        }
        for x in [12, 27] {
            b.add(POLE, P(x, 5), N, json!({}))?;
        }
        for x in 29..32 {
            let p = P(x, 2);
            b.belt(p, E)?;
            b.tag(p, "iron-gear-wheel");
        }
        b.port(P(32, 2), "iron-gear-wheel", true)?;
        Ok(b)
    }

    fn plan() -> Answer<Plan> {
        let cfg = Job::parse(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"]}"#)?;
        crate::plan::for_layout(&cfg)
    }

    #[test]
    fn orbital_flow_control_depends_on_the_feed_and_consumers() {
        let job = Job::parse(include_str!("../../examples/fulgora-orbit.json")).unwrap();
        let mut plan = crate::plan::for_layout(&job).unwrap();
        assert!(controls_launch(&plan));
        plan.outputs_s.insert("stone".into(), 1.);
        assert!(!controls_launch(&plan));
        plan.outputs_s.clear();
        plan.inputs_s.insert("copper-plate".into(), 1.);
        assert!(!controls_launch(&plan));
    }

    #[test]
    fn one_signal_can_gate_two_inlets_through_existing_poles() -> Answer<()> {
        let mut b = board()?;
        let n = b.entities.len();
        let limits = b.bounds();
        let control = install(&mut b, &plan()?)?;
        assert_eq!(b.entities.len(), n);
        assert_eq!(b.bounds(), limits);
        assert_eq!(control["gates"].as_array().unwrap().len(), 2);
        assert_eq!(control["sensors"].as_array().unwrap().len(), 3);
        assert_eq!(control["wire"], "green");
        for &[x, a, y, z] in &b.wires {
            assert_eq!((a, z), (2, 2));
            let (l, r) = (&b.entities[x - 1], &b.entities[y - 1]);
            let reach = |e: &Entity| crate::power::wire_reach(e).unwrap_or(BELT_REACH);
            assert!(distance(l, r) <= reach(l).min(reach(r)));
            assert!(!l.external() && !r.external());
        }
        Ok(())
    }

    #[test]
    fn a_disconnected_inlet_keeps_the_original_board_untouched() -> Answer<()> {
        let mut b = board()?;
        b.port(P(0, 50), "iron-plate", false)?;
        b.belt(P(1, 50), E)?;
        let original = b.clone();
        assert!(install(&mut b, &plan()?).is_err());
        assert!(b == original);
        Ok(())
    }

    #[test]
    fn an_existing_signal_is_never_joined_to_the_demand_network() -> Answer<()> {
        let mut b = board()?;
        let i = b.occ[&P(12, 5)];
        let j = b.occ[&P(27, 5)];
        b.wire(i, j, 2);
        let control = install(&mut b, &plan()?)?;
        assert_eq!(control["wire"], "red");
        assert!(b.wires.iter().skip(1).all(|w| w[1] == 1 && w[3] == 1));
        Ok(())
    }

    #[test]
    fn a_belt_on_another_network_cannot_become_a_reader() -> Answer<()> {
        let mut b = board()?;
        let i = b.occ[&P(30, 2)];
        let j = b.occ[&P(27, 5)];
        b.wire(i, j, 1);
        let original = b.clone();
        assert!(install(&mut b, &plan()?).is_err());
        assert!(b == original);
        Ok(())
    }

    #[test]
    fn no_gate_is_allowed_after_the_first_pickup() -> Answer<()> {
        let mut b = board()?;
        b.add(BULK, P(3, 0), crate::board::S, json!({}))?;
        let groups = feeds(&b, "iron-plate")?;
        assert_eq!(groups[0].len(), 2);
        Ok(())
    }
}
