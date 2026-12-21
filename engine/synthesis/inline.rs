//! Alternate three-tile intermediate producers with pairs of direct consumers.
//! The two belt levels on each edge share contact windows with the hands.
use super::clusters::{
    arm, belt, direct, discharge, discharge_count, pickup_count, pool, single, unit,
};
use super::{needs, Block};
use crate::board::*;
use crate::catalog::data;
use crate::plan::{Plan, Process, EPS};
use crate::weave;
use serde_json::json;

type Stream<'a> = Vec<(&'a str, f64)>;

struct Row<'a> {
    out: usize,
    source: usize,
    part: &'a str,
    streams: [Stream<'a>; 3],
    demand: f64,
    work: f64,
    pairs: i32,
}

fn solid_inputs(op: &Process) -> impl Iterator<Item = &str> {
    data().recipes[&op.recipe]
        .inputs
        .iter()
        .filter_map(move |(name, _)| op.inputs.get_key_value(name))
        .map(|(name, _)| name.as_str())
        .filter(|k| !data().is_fluid(k))
}

fn candidates<'a>(
    plan: &'a Plan,
    item: &str,
    qty: f64,
    beacons: usize,
    lane: f64,
) -> Option<Vec<Row<'a>>> {
    if !(qty > 0. && qty <= data().belt_rate(item) / 2. + EPS) {
        return None;
    }
    let out = single(plan, item, 3)?;
    let op = &plan.processes[out];
    if op.inputs.len() != 3 || solid_inputs(op).count() != 3 {
        return None;
    }
    let demand = needs(plan, out, item, qty);
    let mut result = Vec::new();
    for part in solid_inputs(op) {
        let Some(source) = single(plan, part, 3) else {
            continue;
        };
        let z = &plan.processes[source];
        let m = z.inputs.len();
        if !(2..=4).contains(&m) || solid_inputs(z).count() != m {
            continue;
        }
        let work = needs(plan, source, part, demand * op.inputs[part]);
        // The cover test after placement verifies the nominal speed against
        // actual beacon positions shared between neighboring rows.
        let pair = 2. * op.capacity(beacons);
        let center = z.capacity(beacons);
        let count = (1.015 * (demand / pair).max(work / center)).ceil();
        if count > 12. || work < 0.5 * count * center {
            continue;
        }
        let main = solid_inputs(op)
            .filter(|k| *k != part)
            .map(|k| (k, demand * op.inputs[k]))
            .collect::<Stream<'_>>();
        let feed = solid_inputs(z)
            .map(|k| (k, work * z.inputs[k]))
            .collect::<Stream<'_>>();
        if main
            .iter()
            .any(|&(k, q)| q > lane.min(data().belt_rate(k) / 2.))
            || feed.iter().any(|&(k, q)| {
                q > 83_f64
                    .min(0.8 * lane)
                    .min(crate::fabric::express_lane_capacity(k))
            })
        {
            continue;
        }
        // An assignment and its complement have different geometry: the
        // lower run must make room for the outgoing belt's straight tail.
        for mask in 1usize..(1 << m) - 1 {
            let take = mask.count_ones() as usize;
            if take > 2 || m - take > 2 {
                continue;
            }
            let mut sides = [Vec::new(), Vec::new()];
            for (index, &pair) in feed.iter().enumerate() {
                sides[usize::from(mask & (1 << index) == 0)].push(pair);
            }
            let [upper, lower] = sides;
            result.push(Row {
                out,
                source,
                part,
                streams: [main.clone(), upper, lower],
                demand,
                work,
                pairs: count as i32,
            });
        }
    }
    result.sort_by_key(|a| {
        let sum = |i: usize| a.streams[i].iter().map(|t| t.1).sum::<f64>();
        (
            a.pairs,
            (sum(1).max(sum(2))).to_bits(),
            sum(1).to_bits(),
            a.streams[1].len(),
        )
    });
    Some(result)
}

fn mix(b: &mut Block, items: &Stream<'_>, p: P, d: u8, tier: &str) -> Option<()> {
    b.cell.board.add(tier, p, d, json!({})).ok()?;
    for (&(k, q), side) in items.iter().zip([S, N]) {
        let toward = if items.len() == 1 { d } else { side };
        b.inlet(k, q, Pin::new(p, toward), false);
    }
    Some(())
}

fn contacts(
    b: &mut Board,
    exposed: &[i32],
    side: i32,
    x: i32,
    n: usize,
    items: &[&str],
    release: Option<f64>,
) -> Option<()> {
    let mut slots = exposed
        .iter()
        .copied()
        .filter(|u| (*u - x).abs() <= 1)
        .collect::<Vec<_>>();
    slots.sort_by_key(|px| ((*px - x).abs(), *px));
    let y = if side < 0 { -1 } else { 3 };
    let travel = if side < 0 || release.is_some() { S } else { N };
    for &u in slots.get(..n)? {
        if let Some(rate) = release {
            discharge(b, P(u, y), travel, items[0], rate / n as f64)?;
        } else {
            arm(b, P(u, y), travel, BULK, items)?;
        }
        for k in items {
            b.tag(P(u, y + side), k);
        }
    }
    Some(())
}

/// The main run crosses under the last hand. Its short private belt joins
/// from the south, feeding the same lane as the preceding southbound hands.
fn buffered_outlet(b: &mut Board, x: i32, item: &str) -> Option<Pin> {
    let end = P(x + 2, 3);
    for (p, d) in [
        (P(x - 2, 4), N),
        (P(x - 2, 3), E),
        (P(x, 4), E),
        (P(x + 1, 4), E),
        (P(x + 2, 4), N),
        (end, E),
    ] {
        belt(b, p, d, item)?;
    }
    let a = P(x - 1, 3);
    let z = P(x + 1, 3);
    b.underground(a, z, E, 1).ok()?;
    b.tag(a, item);
    b.tag(z, item);
    b.reserved.insert(P(x - 1, 4));
    Some(Pin::new(end, E))
}

fn place(
    plan: &Plan,
    item: &str,
    qty: f64,
    shape: &Row<'_>,
    counter: bool,
    allow_spur: bool,
) -> Option<Block> {
    let Row {
        out,
        source,
        part,
        demand,
        work,
        pairs,
        ..
    } = *shape;
    let mut block = Block::new("row", out);
    let side = 11 * pairs - 1;
    let n = pairs as f64;
    let hands = [0, 1, 2].map(|i| pickup_count(&shape.streams[i], if i == 0 { 2. * n } else { n }));
    let release = qty / (2. * n);
    let outlets = discharge_count(item, release);
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    for j in 0..pairs {
        let x = 11 * j;
        top.extend([
            (x, x + 2, hands[0], 0),
            (x + 4, x + 6, 0, hands[1]),
            (x + 8, x + 10, hands[0], 0),
        ]);
        bottom.extend([
            (x, x + 2, outlets, 0),
            (x + 4, x + 6, 0, hands[2]),
            (x + 8, x + 10, outlets, 0),
        ]);
    }
    // A single terminal hand can side-load a saturated lane. The last
    // intermediate's pickup has to end before the through run turns north.
    let buffered = allow_spur && outlets == 1 && qty + EPS >= data().belt_rate(item) * 0.5;
    let end = if buffered { side - 4 } else { side };
    if buffered {
        bottom.pop();
        bottom.pop();
        bottom.extend([(side - 6, side - 5, 0, hands[2]), (end, end, 1, 0)]);
    }
    let begin = if counter { [0, weave::DORMANT] } else { [0, 3] };
    let mode = if counter { Some(1) } else { None };
    let top_path = weave::schedule_windows(0, side, &top, begin, mode)?;
    let bottom_start = [weave::DORMANT, 0];
    let lower_path = weave::schedule_windows(0, end, &bottom, bottom_start, Some(0))?;
    let incoming = if counter { W } else { E };
    let [main, upper, lower] = &shape.streams;
    if counter {
        mix(&mut block, main, P(-1, -2), E, TURBO)?;
        mix(&mut block, upper, P(side + 1, -2), incoming, EXPRESS)?;
    } else {
        mix(&mut block, upper, P(-4, -2), incoming, EXPRESS)?;
        mix(&mut block, main, P(-1, -2), E, TURBO)?;
    }
    mix(&mut block, lower, P(-1, 4), E, EXPRESS)?;
    let b = &mut block.cell.board;
    let [u, v] = weave::materialize(b, 0, -2, &top_path, begin, [E, incoming]).ok()?;
    let [mut w, t] = weave::materialize(b, 0, 4, &lower_path, bottom_start, [E, E]).ok()?;
    let output = if buffered {
        w.push(side - 1);
        buffered_outlet(b, side - 1, item)?
    } else {
        Pin::new(P(side, 4), E)
    };
    let right = if counter {
        v.first()? - 1
    } else {
        v.last()? + 1
    };
    for p in [P(u.last()? + 1, -2), P(right, -2), P(t.last()? + 1, 4)] {
        if b.get(p).is_none() {
            b.reserved.insert(p);
        }
    }
    let tracks = shape
        .streams
        .each_ref()
        .map(|s| s.iter().map(|a| a.0).collect::<Vec<_>>());
    let fraction = demand * plan.processes[out].inputs[part] / (2. * n);
    for j in 0..pairs {
        let x = 11 * j + 5;
        unit(&mut block, plan, source, P(x, 1), N, work / n)?;
        contacts(&mut block.cell.board, &v, -1, x, hands[1], &tracks[1], None)?;
        contacts(&mut block.cell.board, &t, 1, x, hands[2], &tracks[2], None)?;
        for sign in [-1, 1] {
            let cx = x + 4 * sign;
            unit(&mut block, plan, out, P(cx, 1), N, demand / (2. * n))?;
            contacts(
                &mut block.cell.board,
                &u,
                -1,
                cx,
                hands[0],
                &tracks[0],
                None,
            )?;
            contacts(
                &mut block.cell.board,
                &w,
                1,
                cx,
                outlets,
                &[item],
                Some(release),
            )?;
            let spots = [1, 0, 2].map(|y| P(x + 2 * sign, y));
            direct(
                &mut block.cell.board,
                &spots,
                if sign < 0 { W } else { E },
                part,
                fraction,
            )?;
        }
        pool(&mut block, 2)?;
    }
    block.outlet(item, qty, output);
    let centers = (0..pairs)
        .flat_map(|i| [i * 11 + 1, i * 11 + 9])
        .collect::<Vec<_>>();
    block.details = json!({"item":item,"count":2*pairs,"rate":qty,"bridge":pairs,"centers":centers,
        "shared":true,"chain":[part],"tracks":tracks,"counter":counter,"buffered":buffered});
    block.finish().ok()
}

pub(super) fn build(
    plan: &Plan,
    item: &str,
    qty: f64,
    counter: bool,
    allow_spur: bool,
    beacons: usize,
    lane: f64,
) -> Option<Block> {
    let rows = candidates(plan, item, qty, beacons, lane)?;
    for direction in [counter, !counter] {
        for row in &rows {
            if let Some(b) = place(plan, item, qty, row, direction, allow_spur) {
                return Some(b);
            }
        }
    }
    None
}
