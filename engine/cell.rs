//! Lower recipe rates to local machine rows with explicit belt and fluid ports.

use crate::board::*;
use crate::catalog::{data, label};
use crate::inserters::product_slots;
use crate::plan::{Answer, Job, Plan, Process, EPS};
use crate::weave;
use serde_json::json;
use std::collections::BTreeSet;

mod inventory;
mod perimeter;
mod supply;
pub(crate) use inventory::limit_routed_inventory;
pub(crate) use supply::branch_margin;

/// Estimate the input buffer before routing. The completed board also exposes
/// the actual detours and the rate remaining after each branch and pickup.
pub(crate) fn limit_inventory(b: &mut Board, id: usize, k: &str, rate: f64, sinks: &[Flow]) {
    let db = data();
    let Some(&ticks) = db.spoil_ticks.get(k) else {
        return;
    };
    let stack = db.stack(k).min(4);
    let inlet = b.entities[id].pos;
    // A row's inlet pin can be many tiles upstream of its final pickup.
    let picks = b
        .entities
        .iter()
        .filter(|e| e.name.ends_with("inserter") && e.cargo.iter().any(|name| name == k))
        .map(|e| e.pos.step(e.d, 1));
    let reach = sinks
        .iter()
        .map(|s| s.pin.p)
        .chain(picks)
        .map(|p| inlet.distance(p))
        .max()
        .unwrap_or(0)
        + 1;
    let queue = 8. * reach as f64 * stack as f64;
    if stack <= 1 || rate * ticks as f64 / 60. >= queue {
        return;
    }
    let one = db.belt_rate(k) / stack as f64;
    inventory::set_depth(&mut b.entities[id], rate / (one * 0.75), stack);
}

#[derive(Clone)]
pub struct Cell {
    pub board: Board,
    pub inputs: Vec<Flow>,
    pub outputs: Vec<Flow>,
    pub services: Vec<Service>,
    pub origin: P,
    pub size: P,
    pub step: usize,
    pub count: usize,
    pub required: f64,
}

/// All machines at these local centers share one installed configuration.
/// Repeated center sets share machine time across recipes.
#[derive(Clone, Debug)]
pub struct Service {
    pub step: usize,
    pub required: f64,
    pub centers: Vec<P>,
}

impl Cell {
    pub fn demands(&self) -> Vec<Service> {
        if !self.services.is_empty() {
            return self.services.clone();
        }
        // A transport or recycling module can contain recipe entities
        // whose capacity is accounted for by an independent material graph.
        if self.required <= 0. {
            return Vec::new();
        }
        vec![Service {
            step: self.step,
            required: self.required,
            centers: self
                .board
                .entities
                .iter()
                .filter(|e| !e.recipe.is_empty())
                .map(|e| e.pos)
                .collect(),
        }]
    }
}

#[derive(Clone)]
struct Stream {
    name: String,
    rate: f64,
}

fn fluid_ports(step: &Process, rotation: u8) -> Answer<Vec<(String, P, bool, u8)>> {
    Ok(
        crate::geometry::fluid_sockets(&step.machine, &step.recipe, rotation)?
            .into_iter()
            .map(|socket| {
                (
                    socket.fluid,
                    P(socket.dx, socket.dy),
                    socket.primary,
                    socket.direction,
                )
            })
            .collect(),
    )
}

fn orient(step: &Process, solids: bool) -> Answer<u8> {
    let side = data().machines[&step.machine].size;
    let mut best = None;
    for rotation in 0..4 {
        let ports = fluid_ports(step, rotation)?;
        let mut score = 0;
        for (_, p, _, _) in &ports {
            let north = p.1 < -side / 2;
            let south = p.1 >= side - side / 2;
            if (north && solids) || (south && step.solid_output().is_some()) {
                score += 100;
            }
            if !north && !south {
                score += 1;
            }
        }
        best = Some(best.map_or((score, rotation), |s: (usize, u8)| s.min((score, rotation))));
    }
    match best {
        Some((score, d)) if score < 100 => Ok(d),
        _ => Err(format!("{} 的流体口与上下料面相冲突", step.recipe)),
    }
}

fn partition(items: &[Stream]) -> Answer<Vec<Vec<Stream>>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let db = data();
    let mut order = items.to_vec();
    order.sort_by(|a, b| {
        (b.rate / db.belt_rate(&b.name)).total_cmp(&(a.rate / db.belt_rate(&a.name)))
    });
    let mut tracks: Vec<Vec<Stream>> = Vec::new();
    for item in order {
        let dest = tracks.iter_mut().enumerate().find(|(i, track)| {
            let scale = if *i == 0 {
                1.0
            } else {
                crate::inserters::tiers().auxiliary_fraction()
            };
            track.len() == 1
                && track
                    .iter()
                    .chain([&item])
                    .all(|t| t.rate <= db.belt_rate(&t.name) * scale * 0.5 + EPS)
        });
        if let Some((_, v)) = dest {
            v.push(item);
        } else {
            let scale = if tracks.is_empty() {
                1.0
            } else {
                crate::inserters::tiers().auxiliary_fraction()
            };
            if item.rate > db.belt_rate(&item.name) * scale + EPS {
                return Err("进料超过单行带宽".into());
            }
            tracks.push(vec![item]);
        }
    }
    if tracks.len() > 2 {
        return Err("单行进料超过两组双车道".into());
    }
    Ok(tracks)
}

fn inlet(b: &mut Board, inputs: &mut Vec<Flow>, items: &[Stream], p: P, tier: &str) -> Answer<()> {
    b.add(tier, p, E, json!({}))?;
    for (i, stream) in items.iter().enumerate() {
        let d = if items.len() == 1 {
            E
        } else if i == 0 {
            S
        } else {
            N
        };
        b.tag(p, &stream.name);
        inputs.push(Flow::new(&stream.name, stream.rate, p, d));
    }
    Ok(())
}

fn hand_load(s: &Stream, count: usize) -> f64 {
    s.rate / (crate::inserters::pickup_limit(data().stack(&s.name)) * count as f64)
}

fn hand_count(stream: &[Stream], count: usize, margin: f64) -> usize {
    if stream.len() > 1 && crate::inserters::pickup() == STACK {
        return stream
            .iter()
            .map(|s| hand_count(std::slice::from_ref(s), count, margin))
            .sum();
    }
    let load: f64 = stream.iter().map(|s| hand_load(s, count)).sum();
    (load * margin).ceil().max(1.) as usize
}

/// Two busy lanes can compete for the same pickup ticks. Split the arms
/// only if each lane can keep its share busy and the total count is unchanged.
fn dedicated(stream: &[Stream], count: usize, margin: f64, hands: usize) -> Option<Vec<&str>> {
    if stream.len() != 2
        || hands < 2
        || (crate::inserters::pickup() != STACK
            && stream.iter().any(|s| hand_load(s, count) <= 0.5))
    {
        return None;
    }
    let mut assignments = Vec::new();
    for item in stream {
        let n = hand_count(std::slice::from_ref(item), count, margin);
        assignments.extend(std::iter::repeat_n(item.name.as_str(), n));
    }
    (assignments.len() == hands).then_some(assignments)
}

fn centered(
    b: &Board,
    xs: impl Iterator<Item = i32>,
    center: P,
    count: usize,
    spread: bool,
) -> Answer<Vec<i32>> {
    let mut points = weave::pads(b, xs, center.0, center.1)
        .into_iter()
        .map(|p| p.0)
        .collect::<Vec<_>>();
    if points.len() < count {
        return Err("机械臂接触面不足".into());
    }
    if spread && count >= 2 && points.len() >= 3 {
        points.sort_unstable();
        return Ok((0..count)
            .map(|i| points[i * (points.len() - 1) / (count - 1)])
            .collect());
    }
    points.truncate(count);
    Ok(points)
}

fn place_beacons(
    b: &mut Board,
    machines: &[P],
    side: i32,
    needed: usize,
    phase: usize,
) -> Answer<()> {
    if needed == 0 {
        return Ok(());
    }
    let mut choices = Vec::new();
    let (lo, hi) = b.bounds();
    for y in [-4, side + 3] {
        for x in lo.0 - 2..=hi.0 + 1 {
            let p = P(x, y);
            if square(p, 3).any(|q| b.occ.contains_key(&q) || b.reserved.contains(&q)) {
                continue;
            }
            let covers = machines
                .iter()
                .enumerate()
                .filter_map(|(i, m)| {
                    let dx = (m.0 as f64 + 0.5 * (side % 2) as f64 - (x as f64 + 0.5)).abs();
                    (dx <= side as f64 / 2. + 4.).then_some(i)
                })
                .collect::<Vec<_>>();
            if !covers.is_empty() {
                choices.push((p, covers));
            }
        }
    }
    let mut remaining = vec![needed; machines.len()];
    while remaining.iter().any(|&n| n > 0) {
        let best = choices
            .iter()
            .filter(|(p, _)| square(*p, 3).all(|q| !b.occ.contains_key(&q)))
            .max_by_key(|(p, cover)| {
                let gain = cover.iter().map(|&i| remaining[i]).sum::<usize>();
                let extension = (lo.0 - p.0 + 1).max(0) + (p.0 + 2 - hi.0).max(0);
                let aligned = (p.0 - (phase as i32)).rem_euclid(3) == 0;
                (
                    gain,
                    -extension,
                    aligned,
                    -(p.0 * 2 - lo.0 - hi.0 + 1).abs(),
                    (p.1 > 0) == (phase.is_multiple_of(2)),
                )
            });
        let Some((p, cover)) = best else {
            return Err("插件塔覆盖不足".into());
        };
        if cover.iter().all(|&i| remaining[i] == 0) {
            return Err("缺少可用插件塔位置".into());
        }
        b.beacon(*p)?;
        for &i in cover {
            remaining[i] = remaining[i].saturating_sub(1);
        }
    }
    Ok(())
}

fn row_coverage(op: &Process) -> std::ops::RangeInclusive<usize> {
    if !op.beacons {
        0..=0
    } else if data().machines[&op.machine].burner.is_some() {
        2..=2
    } else {
        0..=7
    }
}

#[derive(Clone, Copy)]
struct Row<'a> {
    op: &'a Process,
    index: usize,
    runs: f64,
    cold: bool,
    phase: usize,
    margin: f64,
    perimeter: bool,
}
impl Row<'_> {
    fn fronts(&self, count: usize) -> Answer<Vec<weave::Front>> {
        let op = self.op;
        let side = data().machines[&op.machine].size;
        let solids = op.inputs.keys().any(|k| !data().is_fluid(k));
        let rotation = orient(op, solids)?;
        let ports = fluid_ports(op, rotation)?;
        let has_fluid_sides = ports
            .iter()
            .any(|(_, p, _, _)| p.0 < -side / 2 || p.0 >= side - side / 2);
        let edge_contact = ports.iter().any(|(k, a, _, _)| {
            ports
                .iter()
                .any(|(other, z, _, _)| k != other && a.distance(*z + P(side, 0)) <= 1)
        });
        let gap = if has_fluid_sides {
            if self.cold {
                4
            } else {
                3
            }
        } else if self.cold {
            2
        } else {
            i32::from(edge_contact)
        };
        let pitch = side + gap;

        let default = weave::Front::uniform(rotation, pitch, count);
        if self.cold || !solids || ports.is_empty() {
            return Ok(vec![default]);
        }
        default.variants(op, self.phase)
    }

    fn build(&self, count: usize, towers: usize, front: weave::Front) -> Answer<Cell> {
        let op = self.op;
        let db = data();
        let m = &db.machines[&op.machine];
        let side = m.size;
        let mut solid: Vec<_> = op
            .inputs
            .iter()
            .filter(|(k, _)| !db.is_fluid(k))
            .map(|(k, &v)| Stream {
                name: k.clone(),
                rate: self.runs * v,
            })
            .collect();
        solid.sort_by(|a, b| b.rate.total_cmp(&a.rate).then(a.name.cmp(&b.name)));
        let mut flank = Vec::new();
        while solid.len() > 4 {
            flank.push(solid.pop().unwrap());
        }
        if !flank.is_empty() && (count > 1 || flank.len() > 2) {
            return Err("侧面进料需要拆分生产行".into());
        }
        let tracks = partition(&solid)?;
        let hands: Vec<usize> = tracks
            .iter()
            .map(|t| hand_count(t, count, self.margin))
            .collect();
        if hands.iter().sum::<usize>() > side as usize {
            return Err("进料机械臂数量超过机器边长".into());
        }
        let width = front.width(side);
        let mut b = Board::default();
        let mut inputs = Vec::new();
        let machines = front.install(&mut b, op, 0, true)?;
        for (i, stream) in flank.iter().enumerate() {
            let d = if i == 0 { E } else { W };
            let hand = P(if i == 0 { -1 } else { side }, side / 2);
            let belt = hand.step(d, -1);
            if hand_count(std::slice::from_ref(stream), count, self.margin) > 1 {
                return Err("侧面机械臂运力不足".into());
            }
            b.add(crate::inserters::pickup(), hand, (d + 2) % 4, json!({}))?;
            b.belt(belt, d)?;
            b.tag(belt, &stream.name);
            b.tag(hand, &stream.name);
            inputs.push(Flow::new(&stream.name, stream.rate, belt, d));
        }
        let mut exposed = [vec![], vec![]];
        match tracks.len() {
            0 => {}
            1 => {
                let crossing = (0..width).any(|x| b.get(P(x, -2)).is_some());
                let start = if self.cold {
                    -3
                } else if tracks[0].len() == 1 && !crossing {
                    0
                } else {
                    -1
                };
                inlet(&mut b, &mut inputs, &tracks[0], P(start, -2), TURBO)?;
                if crossing {
                    let windows = front.windows(side, [hands[0], 0]);
                    exposed[0] = weave::feed(&mut b, -2, start + 1, width - 1, &windows)?;
                } else {
                    let last = machines.last().unwrap().0;
                    let end = if self.cold && hands[0] > 1 || b.faces.iter().any(|p| p.1 == N) {
                        width
                    } else {
                        last + hands[0] as i32 / 2 + 1
                    };
                    for x in start + 1..end {
                        b.belt(P(x, -2), E)?;
                        for item in &tracks[0] {
                            b.tag(P(x, -2), &item.name);
                        }
                    }
                    exposed[0] = (0..end).collect();
                }
            }
            _ => {
                let lead = if self.cold { 5 } else { 3 };
                let merge = 2 - lead;
                inlet(&mut b, &mut inputs, &tracks[1], P(-1 - lead, -2), EXPRESS)?;
                inlet(&mut b, &mut inputs, &tracks[0], P(merge, -2), TURBO)?;
                if tracks[0].len() == 1 {
                    // The rear approach shares a tile with the second belt's tunnel mouth.
                    inputs.last_mut().unwrap().pin.d =
                        if self.phase.is_multiple_of(2) { S } else { N };
                }
                for x in merge + 1..0 {
                    b.belt(P(x, -2), E)?;
                    for item in &tracks[0] {
                        b.tag(P(x, -2), &item.name);
                    }
                }
                exposed = weave::build(&mut b, &front, side, [hands[0], hands[1]], lead)?;
                for item in &tracks[1] {
                    b.tag(P(-lead, -2), &item.name);
                }
            }
        }
        for (i, t) in exposed.iter().enumerate() {
            if let Some(&x) = t.last() {
                for &x in t {
                    for item in &tracks[i] {
                        b.tag(P(x, -2), &item.name);
                    }
                }
                let cap = P(x + 1, -2);
                if !b.occ.contains_key(&cap) {
                    b.reserved.insert(cap);
                }
                let selected = dedicated(&tracks[i], count, self.margin, hands[i]);
                for center in &machines {
                    let left = center.0 - side / 2;
                    let slots = t.iter().copied().filter(|&k| k >= left && k < left + side);
                    let mut points = centered(&b, slots, P(center.0, -1), hands[i], self.cold)?;
                    if let Some(items) = &selected {
                        points.sort_unstable();
                        for (x, &item) in points.into_iter().zip(items) {
                            let p = P(x, -1);
                            b.add(crate::inserters::pickup(),p,N,json!({"use_filters":true,"filter_mode":"whitelist",
                                "filters":[{"comparator":"=","index":1,"name":item,"quality":"normal"}]}))?;
                            b.tag(p, item);
                        }
                    } else {
                        for x in points {
                            b.add(crate::inserters::pickup(), P(x, -1), N, json!({}))?;
                            for item in &tracks[i] {
                                b.tag(P(x, -1), &item.name);
                            }
                        }
                    }
                }
            }
        }
        let mut output = None;
        if let Some((item, quantity)) = op.solid_output() {
            let total = self.runs * quantity;
            let rate = total / count as f64;
            let limit = db.stack(item);
            let hand_rate = crate::inserters::drop_limit(item);
            let amount = (rate * self.margin / hand_rate).ceil().max(1.) as usize;
            let mut positions = Vec::new();
            for center in &machines {
                let left = center.0 - side / 2;
                for x in centered(&b, left..left + side, P(center.0, side), amount, self.cold)? {
                    b.add(
                        crate::inserters::output(item),
                        P(x, side),
                        N,
                        product_slots(item, rate * self.margin / amount as f64, limit),
                    )?;
                    b.tag(P(x, side), item);
                    positions.push(x);
                }
            }
            let end = weave::collect(&mut b, side + 1, item, positions)?;
            output = Some(Flow::new(item, total, end, E));
        }
        for pin in &inputs {
            if b.occ.contains_key(&pin.pin.before()) || b.reserved.contains(&pin.pin.before()) {
                return Err(format!("进料口不可达 {}", pin.name));
            }
            b.reserved.insert(pin.pin.before());
        }
        if let Some(t) = &output {
            b.reserved.insert(t.pin.next());
        }
        place_beacons(&mut b, &machines, side, towers, self.phase)?;
        if self.cold && !crate::heat::prepare(&mut b, towers) {
            return Err("生产行缺少热管接触位置".into());
        }
        let (origin, end) = b.bounds();
        Ok(Cell {
            board: b,
            inputs,
            outputs: output.into_iter().collect(),
            services: Vec::new(),
            origin,
            size: end - origin,
            step: self.index,
            count,
            required: self.runs * self.margin,
        })
    }

    fn choose(&self, job: &Job, separate: bool, access: usize) -> Answer<Cell> {
        let op = self.op;
        let m = &data().machines[&op.machine];
        if self.perimeter {
            return perimeter::build(*self, access);
        }
        let mut seen = BTreeSet::new();
        let mut best = None;
        let mut error = format!("{} 没有可用的生产行", label(&op.recipe));
        let mut candidates = Vec::new();
        let installed = op.prod + op.speed;
        for towers in row_coverage(op) {
            let min = (self.runs * self.margin / op.capacity(towers))
                .ceil()
                .max(1.) as usize;
            if min > 64 {
                continue;
            }
            for count in min..=min + 2 {
                if !seen.insert(count) {
                    continue;
                }
                let cost = match job.objective.as_str() {
                    "ups" => count,
                    "arms" | "machines" => count * 60 + towers * 3,
                    "cost" => count * (installed * 6 + 5) + towers * 15,
                    _ => count * (m.size as usize + 3) * 7 + towers * 13,
                };
                candidates.push((cost, count, towers));
            }
        }
        candidates.sort();
        for (_, count, towers) in candidates {
            let mut result = Err(error.clone());
            for front in self.fronts(count)? {
                result = self.build(count, towers, front);
                if result.is_ok() {
                    break;
                }
            }
            match result {
                Ok(cell) => {
                    if separate && cell.count > 1 {
                        continue;
                    }
                    let arms = cell
                        .board
                        .entities
                        .iter()
                        .filter(|e| e.name.ends_with("inserter"))
                        .count() as i32;
                    let towers = cell
                        .board
                        .entities
                        .iter()
                        .filter(|e| e.name == BEACON)
                        .count() as i32;
                    let score = match job.objective.as_str() {
                        "ups" => crate::report::update_work(&cell.board) as i32 * 10000 + cell.size.area(),
                        "machines" => count as i32 * 10000 + cell.size.area(),
                        "arms" => arms * 1000 + cell.size.area(),
                        "cost" => {
                            (towers * 14 + count as i32 * (8 + 5 * installed as i32)) * 10
                                + arms * 20
                                + cell.size.area()
                        }
                        "area" => cell.size.area() + 4 * towers + 2 * arms,
                        _ => cell.size.area() + 12 * towers + 10 * arms + 8 * count as i32,
                    };
                    if best.as_ref().is_none_or(|(k, _): &(i32, Cell)| score < *k) {
                        best = Some((score, cell));
                    }
                }
                Err(e) => error = e,
            }
        }
        best.map(|(_, c)| c).ok_or(error)
    }
}

fn material_limit(plan: &Plan, op: &Process, solids: usize, reserve: Option<f64>) -> f64 {
    let db = data();
    let mut limit = op
        .solid_output()
        .map_or(f64::INFINITY, |(k, q)| db.belt_rate(k) * 0.5 / q);
    for (k, &q) in &op.inputs {
        if db.is_fluid(k) {
            continue;
        }
        let raw = plan.inputs_s.contains_key(k);
        let fraction = if let Some(margin) = reserve {
            // Only a full external feed with no other ingredient at the pickup
            // is guaranteed to have both lanes available.
            let lanes = if raw && solids == 1 { 2. } else { 1. };
            0.5 * lanes / margin
        } else if raw {
            0.76
        } else {
            0.44
        };
        limit = limit.min(db.belt_rate(k) * fraction / q);
    }
    limit
}

fn segments(
    plan: &Plan,
    op: &Process,
    runs: f64,
    count: usize,
    limit: f64,
    cells: &[Cell],
    reserve: Option<f64>,
) -> Option<Vec<f64>> {
    let (k, yield_each) = op.solid_output()?;
    if plan.inputs_s.contains_key(k)
        || reserve.is_none() && (count < 2 || plan.outputs_s.contains_key(k))
    {
        return None;
    }
    let mut needs = cells
        .iter()
        .flat_map(|c| &c.inputs)
        .filter(|t| t.name == k)
        .map(|t| t.rate / yield_each)
        .collect::<Vec<_>>();
    if let Some(&rate) = plan.outputs_s.get(k) {
        let lanes = crate::floor::outlet_lanes(k, rate);
        needs.extend(std::iter::repeat_n(rate / lanes as f64 / yield_each, lanes));
    }
    if (needs.iter().sum::<f64>() - runs).abs() > EPS {
        return None;
    }
    if let Some(margin) = reserve {
        let common_limit = supply::fork_limit(op) / margin;
        supply::partition(needs, count, limit, common_limit)
    } else {
        crate::allocation::loads(&needs, count, limit)
    }
}

fn lower(
    job: &Job,
    plan: &Plan,
    index: usize,
    runs: f64,
    trial: usize,
    cells: &mut Vec<Cell>,
    reserve: Option<f64>,
    access: usize,
) -> Answer<()> {
    let db = data();
    let cold = db.heating.contains(&plan.surface);
    let phase = (job.seed as usize).wrapping_add(trial);
    let op = &plan.processes[index];
    let solids = op.inputs.keys().filter(|k| !db.is_fluid(k)).count();
    let limit = material_limit(plan, op, solids, reserve);
    let mut rows = ((runs / limit - EPS).ceil() as usize).max(1);
    let perimeter = perimeter::preferred(op, solids, phase);
    let best = (0..=5).map(|t| op.capacity(t)).fold(0., f64::max);
    let margin = reserve.unwrap_or([1.10, 1.06, 1.14, 1.08][trial % 4]);
    // A separate row gives a small load direct access to a belt. For a
    // long production line the extra terminals can outnumber the available
    // inlet rows, and every extra branch competes with the heat network.
    let individual = (runs * 1.16 / best).ceil() as usize;
    let separate = cold
        && !perimeter
        && phase % 4 >= 2
        && individual <= rows.saturating_mul(db.machines[&op.machine].size as usize)
        && job
            .max_interface
            .is_none_or(|limit| individual.saturating_mul(solids) <= limit as usize);
    if separate {
        rows = rows.max(individual);
    }
    if rows > 256 {
        return Err(format!(
            "{} 需要的并行生产行超过单张图的预算",
            label(&op.recipe)
        ));
    }
    let start = cells.len();
    let mut fail = String::new();
    let mut perimeter_only = orient(op, solids > 0).is_err();
    if !cold && perimeter_only {
        rows = rows.max((runs * margin / best).ceil() as usize);
    }
    for _ in 0..12 {
        if start + rows > 400 {
            return Err("生产行过多，请降低产量或指定更多外供原料".into());
        }
        let loads = if cold || reserve.is_none() && trial % 6 == 5 {
            None
        } else {
            segments(plan, op, runs, rows, limit, cells, reserve)
        };
        let loads = loads
            .filter(|s| s.len() <= 256 && start + s.len() <= 400)
            .unwrap_or_else(|| vec![runs / rows as f64; rows]);
        rows = loads.len();
        let mut previous: Vec<(f64, usize)> = Vec::new();
        for rate in loads {
            if let Some(&(_, i)) = previous.iter().find(|(q, _)| (*q - rate).abs() < EPS) {
                cells.push(cells[i].clone());
                continue;
            }
            let mut row = Row {
                op,
                index,
                perimeter: perimeter || perimeter_only,
                runs: rate,
                cold,
                phase,
                margin,
            };
            let mut candidate = row.choose(job, separate, access);
            if candidate.is_err() && !cold && !perimeter_only {
                row.perimeter = !row.perimeter;
                candidate = row.choose(job, separate, access);
            }
            match candidate {
                Ok(cell) => {
                    previous.push((rate, cells.len()));
                    cells.push(cell);
                }
                Err(e) => {
                    fail = e;
                    break;
                }
            }
        }
        if cells.len() == start + rows {
            return Ok(());
        }
        cells.truncate(start);
        if !cold && !perimeter_only && runs * margin / best > (rows + 1) as f64 && solids > 4 {
            perimeter_only = true;
            rows = (runs * margin / best).ceil() as usize;
        } else {
            rows += 1;
        }
    }
    Err(format!("{} · {fail}", label(&op.recipe)))
}

/// Resize a straight row while keeping its throughput and equipment fixed.
/// The new load per machine determines the hands on both faces.
pub(crate) fn resize(plan: &Plan, cell: &Cell, count: usize) -> Answer<Cell> {
    let op = &plan.processes[cell.step];
    let (_, yield_each) = op.solid_output().ok_or("生产行缺少固体产品")?;
    let runs = cell.outputs[0].rate / yield_each;
    let capacity = op.capacity(0) * count as f64;
    if count == 0 || count > 64 || capacity + EPS < runs {
        return Err("生产行产能不足".into());
    }
    let row = Row {
        op,
        index: cell.step,
        runs,
        cold: false,
        phase: 0,
        margin: (capacity / runs).min(cell.required / runs),
        perimeter: false,
    };
    let front = row
        .fronts(count)?
        .into_iter()
        .next()
        .ok_or("生产行缺少上下料面")?;
    row.build(count, 0, front)
}

pub fn build(job: &Job, plan: &Plan, trial: usize) -> Answer<Vec<Cell>> {
    with_taps(job, plan, trial, None)
}

pub(crate) fn tap_choices(plan: &Plan, phase: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    plan.processes.iter().enumerate().flat_map(move |(i, op)| {
        let n = perimeter::combinations(op, phase).unwrap_or(1);
        (1..n).map(move |k| (i, k))
    })
}

pub(crate) fn with_taps(
    job: &Job,
    plan: &Plan,
    trial: usize,
    access: Option<(usize, usize)>,
) -> Answer<Vec<Cell>> {
    let mut cells = Vec::new();
    let mut order: Vec<_> = (0..plan.processes.len()).collect();
    let cold = data().heating.contains(&plan.surface);
    if !cold {
        let depth = crate::floor::depth(plan);
        order.sort_by_key(|&i| std::cmp::Reverse(depth[i]));
    }
    let reserve = branch_margin(job, plan, trial);
    for index in order {
        let runs = plan.processes[index].runs_s;
        let taps = access.filter(|&(i, _)| i == index).map_or(0, |(_, code)| code);
        lower(job, plan, index, runs, trial, &mut cells, reserve, taps)?;
    }
    cells.sort_by_key(|c| c.step);
    Ok(cells)
}

#[cfg(test)]
mod tests;
