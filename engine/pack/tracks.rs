//! Match exposed belt faces before placing external terminals. Row coordinates
//! follow inserter contacts, so only compatible lanes can occupy the same tiles.

use crate::board::*;
use crate::catalog::{data, Rates};
use crate::cell::Cell;
use crate::floor::Draft;
use crate::plan::{Answer, Job, Plan, EPS};
use crate::report::Candidate;
use serde_json::json;

pub(crate) mod contacts;
pub(crate) mod columns;
mod inlet;
mod serial;
pub(crate) mod streams;

#[derive(Clone)]
struct Face {
    feed: Rates,
    pickups: (i32, i32),
    drops: (i32, i32),
    product: String,
    rate: f64,
    height: i32,
}

impl Face {
    fn read(c: &Cell) -> Option<Self> {
        let [output] = c.outputs.as_slice() else {
            return None;
        };
        let feed = c
            .inputs
            .iter()
            .map(|f| (f.name.clone(), f.rate))
            .collect::<Rates>();
        let source = c.inputs.first()?.pin.p;
        let dest = output.pin.p;
        if feed.len() != c.inputs.len()
            || feed.len() > 2
            || c.inputs
                .iter()
                .any(|f| f.pin.p != source || data().is_fluid(&f.name))
            || output.pin.d != E
            || data().is_fluid(&output.name)
            || !c.services.is_empty()
            || !c.board.wires.is_empty()
            || !c.board.tunnels.is_empty()
            || !c.board.pipes.is_empty()
            || !c.board.tails.is_empty()
            || !c.board.hands.is_empty()
            || source.1 != c.origin.1
            || dest.1 != source.1 + c.size.1 - 1
        {
            return None;
        }
        let mut pickups = (i32::MAX, i32::MIN);
        let mut drops = pickups;
        for e in &c.board.entities {
            if e.name == TURBO && e.d == E && [source.1, dest.1].contains(&e.pos.1) {
                continue;
            }
            if !e.recipe.is_empty() && e.name != "recycler" {
                continue;
            }
            if !e.name.ends_with("inserter") || e.d != N || e.name == crate::inserters::LONG {
                return None;
            }
            let a = e.pos.step(e.d, 1);
            let z = e.pos.step(e.d, -1);
            let contact = if a.1 == source.1 && !c.board.get(z)?.recipe.is_empty() {
                &mut pickups
            } else if z.1 == dest.1 && !c.board.get(a)?.recipe.is_empty() {
                &mut drops
            } else {
                return None;
            };
            contact.0 = contact.0.min(e.pos.0);
            contact.1 = contact.1.max(e.pos.0);
        }
        if pickups.0 > pickups.1 || drops.0 > drops.1 {
            return None;
        }
        Some(Self {
            feed,
            pickups,
            drops,
            product: output.name.clone(),
            rate: output.rate,
            height: c.size.1,
        })
    }
}

fn link(b: &mut Board, from: P, x: i32, cargo: &Rates) -> Answer<()> {
    for i in from.0..=x {
        let p = P(i, from.1);
        b.belt(p, E)?;
        for k in cargo.keys() {
            b.tag(p, k);
        }
    }
    Ok(())
}

struct Row {
    cell: Cell,
    face: Face,
    input: i32,
    output: i32,
}

impl Row {
    fn place(c: &Cell, f: &Face, top: i32, reflected: bool) -> Answer<Self> {
        let mut cell = c.clone();
        let mut board = Board::default();
        let input = if reflected { top + f.height - 1 } else { top };
        let output = if reflected { top } else { top + f.height - 1 };
        for e in &c.board.entities {
            if e.name == TURBO {
                continue;
            }
            let mut body = e.clone();
            let y = e.pos.1 - c.origin.1;
            body.pos.1 = if reflected {
                top + f.height - y - e.size.1 % 2
            } else {
                top + y
            };
            if reflected && e.name.ends_with("inserter") {
                body.d = S;
            }
            board.insert(body)?;
        }
        cell.board = board;
        Ok(Self {
            cell,
            face: f.clone(),
            input,
            output,
        })
    }
}

fn mount(plan: &Plan, rows: &[Row], h: i32, variant: usize) -> Answer<Draft> {
    let mut b = Board::default();
    let mut feeds = std::collections::BTreeMap::<i32, Rates>::new();
    let mut outputs = std::collections::BTreeMap::<i32, Rates>::new();
    for row in rows {
        for (k, q) in &row.face.feed {
            *feeds
                .entry(row.input)
                .or_default()
                .entry(k.clone())
                .or_default() += q;
        }
        *outputs
            .entry(row.output)
            .or_default()
            .entry(row.face.product.clone())
            .or_default() += row.face.rate;
    }
    if feeds.len() > 2 {
        return mount_bus(plan, rows, h, variant, &feeds, &outputs);
    }
    let left = inlet::connect(&mut b, &feeds, h, variant)?;
    let min = rows
        .iter()
        .map(|r| r.cell.board.bounds().0 .0)
        .min()
        .unwrap();
    let max = rows
        .iter()
        .map(|r| r.cell.board.bounds().1 .0)
        .max()
        .unwrap();
    let offset = P(left + 1 - min, 0);
    for r in rows {
        b.append(&r.cell.board, offset)?;
    }
    for (&y, items) in &feeds {
        let last = rows
            .iter()
            .filter(|r| r.input == y)
            .map(|r| r.face.pickups.1)
            .max()
            .unwrap();
        link(&mut b, P(left + 1, y), offset.0 + last, items)?;
    }
    let mut right = offset.0 + max - 1;
    // A collector crossing the end of a feed needs an insulating gap.
    if outputs.len() > 1 && feeds.keys().any(|&y| b.get(P(right, y)).is_some()) {
        right += 1;
    }
    let mut outlets = Vec::new();
    for (&y, items) in &outputs {
        let first = rows
            .iter()
            .filter(|r| r.output == y)
            .map(|r| r.face.drops.0)
            .min()
            .unwrap();
        link(&mut b, P(offset.0 + first, y), right, items)?;
        outlets.push(y);
    }
    let item = &rows[0].face.product;
    let port = match (outlets.first(), outlets.last()) {
        (Some(&y), _) if outlets.len() == 1 => P(right + 1, y),
        (Some(&a), Some(&z)) if z - a >= 2 => {
            // One vertical collector merges any number of outlet rows: both
            // sides feed toward the middle, where a single port exits.
            let x = right + 1;
            let mid = (a + z) / 2;
            for y in a..=z {
                let p = P(x, y);
                b.belt(
                    p,
                    if y < mid {
                        S
                    } else if y > mid {
                        N
                    } else {
                        E
                    },
                )?;
                b.tag(p, item);
            }
            P(x + 1, mid)
        }
        _ => return Err("出料带无法共用同一出口".into()),
    };
    b.port(port, item, true)?;
    let size = P(port.0 + 1, h);
    crate::fabric::check_grid(size)?;
    limit_inlets(&mut b, plan);
    Ok(Draft {
        b,
        size,
        links: Vec::new(),
        offsets: vec![offset; rows.len()],
    })
}

fn limit_inlets(b: &mut Board, plan: &Plan) {
    for (p, k, out) in b.ports.clone() {
        if !out {
            let id = b.occ[&p];
            crate::cell::limit_inventory(b, id, &k, plan.inputs_s[&k], &[]);
            if !crate::inserters::allowed(STACK)
                && plan.inputs_s[&k] <= plan.belts.input.speed(data()) + EPS
            {
                b.entities[id].attrs["belt_stack_size_override"] = json!(1);
            }
        }
    }
}

/// Route the feed rows with the generic bank router. `inlet::connect` only
/// solves one or two feed rows; the deeper k-row splits need up to four.
fn mount_bus(
    plan: &Plan,
    rows: &[Row],
    h: i32,
    variant: usize,
    feeds: &std::collections::BTreeMap<i32, Rates>,
    outputs: &std::collections::BTreeMap<i32, Rates>,
) -> Answer<Draft> {
    let min = rows
        .iter()
        .map(|r| r.cell.board.bounds().0 .0)
        .min()
        .unwrap();
    let max = rows
        .iter()
        .map(|r| r.cell.board.bounds().1 .0)
        .max()
        .unwrap();
    let mut last = "进料总线没有可用走线".to_string();
    for shift in 0..9 {
        let left = 4 + ((variant + shift * 2) % 9) as i32;
        let mut b = Board::default();
        let offset = P(left + 1 - min, 0);
        for r in rows {
            b.append(&r.cell.board, offset)?;
        }
        for (&y, items) in feeds {
            let last_pickup = rows
                .iter()
                .filter(|r| r.input == y)
                .map(|r| r.face.pickups.1)
                .max()
                .unwrap();
            link(&mut b, P(left + 1, y), offset.0 + last_pickup, items)?;
        }
        let mut right = offset.0 + max - 1;
        if outputs.len() > 1 && feeds.keys().any(|&y| b.get(P(right, y)).is_some()) {
            right += 1;
        }
        let mut outlets = Vec::new();
        for (&y, items) in outputs {
            let first = rows
                .iter()
                .filter(|r| r.output == y)
                .map(|r| r.face.drops.0)
                .min()
                .unwrap();
            link(&mut b, P(offset.0 + first, y), right, items)?;
            outlets.push(y);
        }
        let item = &rows[0].face.product;
        let port = match (outlets.first(), outlets.last()) {
            (Some(&y), _) if outlets.len() == 1 => P(right + 1, y),
            (Some(&a), Some(&z)) if z - a >= 2 => {
                let x = right + 1;
                let mid = (a + z) / 2;
                for y in a..=z {
                    let p = P(x, y);
                    b.belt(
                        p,
                        if y < mid {
                            S
                        } else if y > mid {
                            N
                        } else {
                            E
                        },
                    )?;
                    b.tag(p, item);
                }
                P(x + 1, mid)
            }
            _ => return Err("出料带无法共用同一出口".into()),
        };
        b.port(port, item, true)?;
        let size = P(port.0 + 1, h);
        crate::fabric::check_grid(size)?;
        let mut bus = crate::flow::Bus::default();
        for (&y, items) in feeds {
            for (k, q) in items {
                bus.add(Flow::new(k, *q, P(left + 1, y), E), P(0, 0), false);
            }
        }
        let attempted = crate::floor::banks(plan, &mut b, size, &mut bus, false, false)
            .and_then(|()| crate::flow::connect(bus, &mut b, size));
        match attempted {
            Ok(links) => {
                for (p, k, out) in b.ports.clone() {
                    if !out {
                        let id = b.occ[&p];
                        crate::cell::limit_inventory(&mut b, id, &k, plan.inputs_s[&k], &[]);
                        if !crate::inserters::allowed(STACK)
                            && plan.inputs_s[&k] <= plan.belts.input.speed(data()) + EPS
                        {
                            b.entities[id].attrs["belt_stack_size_override"] = json!(1);
                        }
                    }
                }
                return Ok(Draft {
                    b,
                    size,
                    links,
                    offsets: vec![offset; rows.len()],
                });
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn matching(rows: &[Face], plan: &Plan, mask: &[bool]) -> bool {
    if rows.is_empty()
        || rows.len() != mask.len()
        || plan.outputs_s.len() != 1
        || plan.inputs_s.is_empty()
        || plan.inputs_s.len() > 2
    {
        return false;
    }
    let item = &rows[0].product;
    let mut feed = Rates::new();
    let mut total = 0.;
    let mut taps = std::collections::BTreeMap::<i32, Rates>::new();
    let mut top = 0;
    for (f, &mirror) in rows.iter().zip(mask) {
        if &f.product != item
            || f.rate > data().belt_rate(item) / 2. + EPS
            || f.feed.keys().ne(rows[0].feed.keys())
        {
            return false;
        }
        let input = if mirror { top + f.height - 1 } else { top };
        let tap = taps.entry(input).or_default();
        for (k, q) in &f.feed {
            *feed.entry(k.clone()).or_default() += q;
            *tap.entry(k.clone()).or_default() += q;
        }
        top += f.height - 1;
        total += f.rate;
    }
    if total > data().belt_rate(item) + EPS
        || !plan
            .outputs_s
            .get(item)
            .is_some_and(|q| (q - total).abs() <= EPS)
        || feed.keys().ne(plan.inputs_s.keys())
    {
        return false;
    }
    feed.iter().all(|(k, q)| {
        let single = plan.belts.input.speed(data());
        let cap = if !crate::inserters::allowed(STACK) && *q <= single + EPS {
            single
        } else {
            data().belt_rate(k)
        };
        // Each mixed pickup belt has its own half-belt budget. Rows
        // facing the same belt consume that budget together.
        (q - plan.inputs_s[k]).abs() <= EPS
            && *q <= cap + EPS
            && (feed.len() == 1 || taps.values().all(|tap| tap[k] <= cap / 2. + EPS))
    })
}

pub(crate) fn eligible(job: &Job, plan: &Plan) -> bool {
    let [op] = plan.processes.as_slice() else {
        return false;
    };
    !op.beacons
        && !data().heating.contains(&plan.surface)
        && !job.recycle_overflow
        && op.solid_output().is_some()
        && op.inputs.len() <= 2
        && op.inputs.keys().all(|k| !data().is_fluid(k))
        && !job.floor.contains_key("row_counts")
        && job.design.get("shared").is_none_or(|v| v != true)
        && job.allocation.is_empty()
}

// At exact saturation there is no time to recover from a missed pickup.
// Shorten a balanced group toward the smallest row with positive slack,
// preserving paired hands on two-tile work faces.
fn lower_bound(plan: &Plan, rows: usize) -> Option<(usize, usize)> {
    let [op] = plan.processes.as_slice() else {
        return None;
    };
    let nominal = op.runs_s / op.capacity(0) / rows as f64;
    let stride = if data().machines[&op.machine].size == 2 {
        2
    } else {
        1
    };
    let limit = ((nominal + EPS).floor() as usize + 1).next_multiple_of(stride);
    Some((limit, stride))
}

pub(crate) fn next_counts(plan: &Plan, counts: &[usize]) -> Option<Vec<usize>> {
    let &current = counts.first()?;
    if counts.iter().any(|&n| n != current) {
        return None;
    }
    let (limit, stride) = lower_bound(plan, counts.len() * groups(plan))?;
    if current <= limit {
        return None;
    }
    let next = (current + limit) / 2 / stride * stride;
    Some(vec![next; counts.len()])
}

fn groups(plan: &Plan) -> usize {
    [
        (plan.belts.input, &plan.inputs_s),
        (plan.belts.output, &plan.outputs_s),
    ]
    .into_iter()
    .flat_map(|(side, flows)| {
        flows
            .iter()
            .filter(|(k, _)| !data().is_fluid(k))
            .map(move |(k, q)| (q / side.rate(data(), k) - EPS).ceil() as usize)
    })
    .max()
    .unwrap_or(1)
    .max(1)
}

/// A panel has a complete discharge and one tap per input. Recompute supply
/// on the combined demand so low-rate ingredients can share a single inlet.
fn tile(plan: &Plan, panel: &Plan, mut unit: Draft, n: usize, trial: usize) -> Answer<Draft> {
    if n == 1 {
        return Ok(unit);
    }
    let taps = unit
        .b
        .ports
        .iter()
        .filter(|(_, _, out)| !*out)
        .map(|(p, k, _)| (*p, k.clone()))
        .collect::<Vec<_>>();
    unit.b.ports.retain(|(_, _, out)| *out);
    unit.b
        .remove_unwired(&taps.iter().map(|(p, _)| *p).collect());
    let mut bus = crate::flow::Bus::default();
    let mut b = Board::default();
    let mut offsets = Vec::new();
    let clearance = 2 + ((trial + n.saturating_sub(2) * 3) % (2 * n + 1)) as i32;
    let size = P(unit.size.0 + clearance, unit.size.1 * n as i32);
    crate::fabric::check_grid(size)?;
    for index in 0..n {
        let offset = P(clearance, unit.size.1 * index as i32);
        b.append(&unit.b, offset)?;
        offsets.extend(unit.offsets.iter().map(|&p| p + offset));
        for (p, k) in &taps {
            let pin = p.step(E, 1);
            bus.add(Flow::new(k, panel.inputs_s[k], pin, E), offset, false);
        }
    }
    crate::floor::banks(plan, &mut b, size, &mut bus, false, false)?;
    let links = crate::flow::connect(bus, &mut b, size)?;
    Ok(Draft {
        b,
        size,
        links,
        offsets,
    })
}

/// Merge the separate right-edge outlets of a tiled early-depth layout into
/// one boundary port, using the same vertical collector shape as `mount`.
/// The prior tiling path left one outlet per tile, which broke the single
/// outlet contract of the early-smelting depth split.
fn merge_tile_outputs(mut d: Draft) -> Answer<Draft> {
    let mut outs: Vec<(P, String)> =
        d.b.ports
            .iter()
            .filter(|(_, _, out)| *out)
            .map(|(p, k, _)| (*p, k.clone()))
            .collect();
    if outs.len() <= 1 {
        return Ok(d);
    }
    let item = outs[0].1.clone();
    if outs.iter().any(|(_, k)| *k != item) {
        return Err("多 tile 出口不是同一物料".into());
    }
    let x = outs[0].0 .0;
    if outs.iter().any(|(p, _)| p.0 != x) {
        return Err("多 tile 出口不在同一列".into());
    }
    outs.sort_by_key(|(p, _)| p.1);
    let lo = outs.first().map(|(p, _)| p.1).unwrap();
    let hi = outs.last().map(|(p, _)| p.1).unwrap();
    if hi - lo < 2 {
        return Err("多 tile 出口无法共享同一出口".into());
    }
    let mid = (lo + hi) / 2;
    let removed: std::collections::BTreeSet<P> = outs.iter().map(|(p, _)| *p).collect();
    d.b.remove_unwired(&removed);
    d.b.ports
        .retain(|(p, _, out)| !(*out && removed.contains(p)));
    for y in lo..=hi {
        let dir = if y < mid {
            S
        } else if y > mid {
            N
        } else {
            E
        };
        d.b.belt(P(x, y), dir)?;
        d.b.tag(P(x, y), &item);
    }
    let port = P(x + 1, mid);
    d.b.port(port, &item, true)?;
    d.size.0 = d.size.0.max(port.0 + 1);
    d.size.1 = d.size.1.max(hi + 1);
    crate::fabric::check_grid(d.size)?;
    Ok(d)
}

pub(crate) fn explore(
    job: &Job,
    plan: &Plan,
    cells: &[Cell],
    trial: usize,
    area_limit: Option<u64>,
) -> Option<Candidate> {
    if plan.processes.len() != 1
        || data().heating.contains(&plan.surface)
        || !plan.recycle_s.is_empty()
        || job.recycle_overflow
        || plan.outputs_s.len() != 1
        || plan.inputs_s.len() > 2
        || plan.inputs_s.keys().any(|k| data().is_fluid(k))
    {
        return None;
    }
    let n = groups(plan);
    if n > 128 {
        return None;
    }
    let single = explore_groups(job, plan, cells, trial, n);
    // A straight Face needs s machine rows, two hand rows and at least
    // one belt row even when neighbours share tracks. Each machine thus
    // costs at least s*(s+3) tiles in the split fallback. The ordinary
    // floor and contacts are still compared by the caller.
    let op = &plan.processes[0];
    if let Some(area) = area_limit.filter(|_| !op.beacons) {
        let s = data().machines[&op.machine].size;
        let lower = (op.runs_s - EPS) / op.capacity(0) * f64::from(s * (s + 3));
        if (area as f64) < lower {
            return single;
        }
    }
    // A single belt group leaves one long row when a size cap asks for a
    // squarer factory. Split the flow over progressively more tiles or rows;
    // return the first candidate that passes every constraint.
    if n == 1
        && (job.max_depth.is_some() || job.max_interface.is_some())
        && single.as_ref().is_none_or(|c| c.check(job, plan).is_err())
    {
        let cap = job.max_depth.or(job.max_interface).unwrap_or(1).max(1) as f64;
        let width = single
            .as_ref()
            .and_then(|c| c.metrics["width"].as_f64())
            .unwrap_or(0.);
        // The cap picks where the split search starts: a 54-wide row under a
        // 15-wide cap asks for at least ceil(54 / 15) = 4 rows, then grows
        // until one fits. It stops only when a row would hold under one
        // furnace (runs_s / capacity).
        let start = ((width / cap).ceil() as usize).max(3);
        let max_rows = ((op.runs_s / op.capacity(0)).floor() as usize).clamp(3, 32);
        let mut best = single;
        if let Some(winner) = prefer(
            job,
            plan,
            &mut best,
            explore_groups(job, plan, cells, trial, 2),
        ) {
            return Some(winner);
        }
        let rows2 = explore_rows(job, plan, trial, 2);
        let core = rows2.clone();
        if let Some(winner) = prefer(job, plan, &mut best, rows2) {
            return Some(winner);
        }
        if let Some(winner) = prefer(
            job,
            plan,
            &mut best,
            explore_groups(job, plan, cells, trial, 3),
        ) {
            return Some(winner);
        }
        for k in 4..=32usize {
            if let Some(winner) = prefer(
                job,
                plan,
                &mut best,
                explore_groups(job, plan, cells, trial, k),
            ) {
                return Some(winner);
            }
        }
        for rows in start..=max_rows {
            if let Some(winner) = prefer(job, plan, &mut best, explore_rows(job, plan, trial, rows))
            {
                return Some(winner);
            }
        }
        // A half-row (k=2) core that missed the cap can be read sideways:
        // rotate it and rewire its interface back to left-in / right-out.
        if let Some(core) = core.as_ref() {
            if let Some(rewired) = rewire_transposed(job, plan, core) {
                if rewired.check(job, plan).is_ok() {
                    return Some(rewired);
                }
            }
        }
        return best;
    }
    single
}

/// A deeper split can be smaller but must merge more independent
/// discharges. Preserve a two-row core for a separate delivery test.
pub(crate) fn folded_pair(job: &Job, plan: &Plan, trial: usize) -> Option<Candidate> {
    let core = explore_rows(job, plan, trial, 2)?;
    if core.check(job, plan).is_ok() {
        return Some(core);
    }
    rewire_transposed(job, plan, &core)
}

/// A half-row core that misses the depth cap can still fit when it is read
/// sideways: rotate it a quarter turn, then rebuild the outside connection so
/// the result is left-in and right-out again (the spec only accepts that).
///
/// The rotated core puts its two input loaders on the top edge, facing down
/// into the first belt row, and its output loader on the bottom edge. The two
/// spare top rows become a two-lane feeder: the leftmost target stays on the
/// lower lane and runs straight down, the rightmost uses the top lane and
/// drops at its column. The bottom collector is extended to the right edge.
fn rewire_transposed(job: &Job, plan: &Plan, core: &Candidate) -> Option<Candidate> {
    if plan.inputs_s.len() != 2 || plan.outputs_s.len() != 1 {
        return None;
    }
    let mut rot = core.b.clone();
    rot.rotate_cw();
    let (lo, _) = rot.bounds();
    // Normalize the rotated origin and make room for the new feeder columns.
    let delta = P(2 - lo.0, 2 - lo.1);
    let mut b = Board::default();
    b.append(&rot, delta).ok()?;
    b.power_reserve = rot.power_reserve.iter().map(|&p| p + delta).collect();
    let (_, shi) = b.bounds();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for e in &b.entities {
        if e.name != LOAD {
            continue;
        }
        if crate::import::is_output(e) {
            outputs.push(e.pos);
        } else {
            if e.d != S {
                return None;
            }
            let name = e.attrs["filters"][0]["name"].as_str()?.to_string();
            inputs.push((e.pos.step(S, 1), name));
        }
    }
    if inputs.len() != 2 || outputs.len() != 1 {
        return None;
    }
    inputs.sort_by_key(|(p, _)| p.0);
    if inputs[0].0 .0 >= inputs[1].0 .0 {
        return None;
    }
    let removed: std::collections::BTreeSet<P> = b
        .entities
        .iter()
        .filter(|e| e.name == LOAD)
        .map(|e| e.pos)
        .collect();
    b.remove_unwired(&removed);
    b.ports.retain(|(p, _, _)| !removed.contains(p));
    b.feeder_load.retain(|p, _| !removed.contains(p));

    // The leftmost target takes the lower feeder lane (row 1); the rightmost
    // takes the top lane (row 0), so their vertical drops never cross.
    for (i, (target, name)) in inputs.iter().enumerate() {
        let lane = 1 - i as i32;
        if lane != 0 && lane != 1 {
            return None;
        }
        for x in 1..target.0 {
            b.belt(P(x, lane), E).ok()?;
        }
        for y in lane..target.1 {
            b.belt(P(target.0, y), S).ok()?;
        }
        let id = b.port(P(0, lane), name, false).ok()?;
        b.entities[id].attrs["belt_stack_size_override"] = json!(1);
    }
    let out = outputs[0];
    for x in out.0..=shi.0 {
        b.belt(P(x, out.1), E).ok()?;
    }
    let item = plan.outputs_s.keys().next()?;
    b.port(P(shi.0 + 1, out.1), item, true).ok()?;

    // Rotating moved every original pole at least two tiles from the edge;
    // the validator needs an external supply outlet touching the grid again.
    if crate::power::external_source(&b).is_none() {
        let (i, pos) = b
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.is_pole())
            .map(|(i, e)| (i, e.pos))
            .min_by_key(|(_, p)| p.0 + p.1)?;
        let np = P(pos.0 - 2, pos.1 - 1);
        if b.get(np).is_some() {
            return None;
        }
        let mut pe = b.entities[i].clone();
        pe.pos = np;
        let id = b.insert(pe).ok()?;
        b.wire(id, i, 5);
    }
    let metrics = crate::report::estimate(&b, job, plan, &core.heating);
    Some(Candidate {
        compaction_sites: None,
        dispatch: None,
        b,
        metrics,
        heating: core.heating.clone(),
        trial: core.trial,
        rounds: core.rounds,
        loads: core.loads.clone(),
        replay: core.replay.clone(),
    })
}

/// Keep the smallest failing split while returning the first candidate that
/// satisfies every constraint.
fn prefer(
    job: &Job,
    plan: &Plan,
    best: &mut Option<Candidate>,
    candidate: Option<Candidate>,
) -> Option<Candidate> {
    let candidate = candidate?;
    if candidate.check(job, plan).is_ok() {
        return Some(candidate);
    }
    *best = Some(match best.take() {
        Some(other) => crate::search::choose(job, plan, Ok(other), Ok(candidate)).ok()?,
        None => candidate,
    });
    None
}

fn explore_groups(
    job: &Job,
    plan: &Plan,
    cells: &[Cell],
    trial: usize,
    n: usize,
) -> Option<Candidate> {
    let scaled;
    let panel = if n == 1 {
        plan
    } else {
        scaled = crate::placement::regions::divide(plan, n as i32);
        &scaled
    };
    let cells = if n == 1 {
        cells.to_vec()
    } else {
        crate::cell::build(job, panel, trial).ok()?
    };
    if cells.is_empty() || cells.len() > 2 {
        return None;
    }
    let tighter = if eligible(job, plan) && cells.len() > 1 {
        panel.processes[0]
            .fueled_population(job.utilization, cells.len())
            .filter(|&count| cells.iter().all(|row| row.count > count))
            .and_then(|count| {
                // An odd last furnace may use an unpaired hand. Test the actual
                // contacts and pass the exact population through replay.
                let mut other = job.clone();
                other.floor.insert("row_counts".into(), json!(vec![count; cells.len()]));
                explore_shape(&other, plan, panel, cells.clone(), trial, n)
            })
    } else {
        None
    };
    let ordinary = explore_shape(job, plan, panel, cells, trial, n);
    match (ordinary, tighter) {
        (Some(a), Some(b)) => crate::search::choose(job, plan, Ok(a), Ok(b)).ok(),
        (a, b) => a.or(b),
    }
}

/// k full-rate rows of equal size: build one 1/k panel cell, then put k copies
/// through the ordinary multi-row mount. The rows keep the exact machine count
/// and need no tile clearance column, so the depth is just the row width.
fn explore_rows(job: &Job, plan: &Plan, trial: usize, k: usize) -> Option<Candidate> {
    let panel = crate::placement::regions::divide(plan, k as i32);
    let mut cells = crate::cell::build(job, &panel, trial).ok()?;
    if cells.len() != 1 {
        return None;
    }
    let row = cells.pop()?;
    explore_shape(job, plan, plan, vec![row; k], trial, 1)
}

/// Reflection masks for k stacked rows, top to bottom (true mirrors a row).
/// A mask is usable only when its feed lines never land on an outlet row and
/// the inlet can route them: one or two feed rows use `inlet::connect`, more
/// rows need the generic bank router (`mount_bus`).
fn row_patterns(k: usize, step: i32) -> Vec<Vec<bool>> {
    let all: Vec<Vec<bool>> = if k <= 6 {
        (0u32..(1 << k))
            .map(|bits| (0..k).map(|i| bits & (1 << i) != 0).collect())
            .collect()
    } else {
        // Above six rows the exhaustive list explodes; only the alternating
        // splits can minimize the number of feed rows anyway.
        vec![
            (0..k).map(|i| i % 2 == 1).collect(),
            (0..k).map(|i| i % 2 == 0).collect(),
        ]
    };
    let mut chosen: Vec<(usize, Vec<bool>)> = Vec::new();
    if k <= 4 {
        for mask in all {
            let mut feeds = std::collections::BTreeSet::new();
            let mut outlets = std::collections::BTreeSet::new();
            for (i, &mirror) in mask.iter().enumerate() {
                let top = step * i as i32;
                let (input, output) = if mirror {
                    (top + step, top)
                } else {
                    (top, top + step)
                };
                feeds.insert(input);
                outlets.insert(output);
            }
            let mut groups = std::collections::BTreeMap::<i32, usize>::new();
            for &y in &outlets {
                *groups.entry(y).or_default() += 1;
            }
            let equal = groups.values().all(|n| Some(n) == groups.values().next());
            if feeds.len() <= 2 && (feeds.is_disjoint(&outlets) || k > 2 && equal) {
                chosen.push((outlets.len(), mask));
            }
        }
    } else {
        // More feed rows need the bank router. Keep the masks that ask for
        // the fewest feed rows so its channel stays routable.
        let mut options: Vec<(usize, usize, Vec<bool>)> = Vec::new();
        for mask in all {
            let mut feeds = std::collections::BTreeSet::new();
            let mut outlets = std::collections::BTreeSet::new();
            for (i, &mirror) in mask.iter().enumerate() {
                let top = step * i as i32;
                let (input, output) = if mirror {
                    (top + step, top)
                } else {
                    (top, top + step)
                };
                feeds.insert(input);
                outlets.insert(output);
            }
            if feeds.is_disjoint(&outlets) {
                options.push((feeds.len(), outlets.len(), mask));
            }
        }
        let least = options.iter().map(|o| o.0).min().unwrap_or(usize::MAX);
        for (feed_count, outlet_count, mask) in options {
            if feed_count == least {
                chosen.push((outlet_count, mask));
            }
        }
    }
    chosen.sort_by_key(|(outlets, _)| *outlets);
    chosen.into_iter().map(|(_, mask)| mask).collect()
}

fn explore_shape(
    job: &Job,
    plan: &Plan,
    panel: &Plan,
    mut cells: Vec<Cell>,
    trial: usize,
    n: usize,
) -> Option<Candidate> {
    if cells.is_empty() || cells.len() > 32 {
        return None;
    }
    let targets = job.floor.get("row_counts").and_then(|v| v.as_array());
    if targets.is_some_and(|v| v.len() != cells.len()) {
        return None;
    }
    let (limit, stride) = lower_bound(panel, cells.len())?;
    for (i, cell) in cells.iter_mut().enumerate() {
        Face::read(cell)?;
        let mut count = targets
            .and_then(|v| v[i].as_u64())
            .map_or(cell.count, |v| v as usize);
        if targets.is_none()
            && eligible(job, plan)
            && stride == 2
            && !count.is_multiple_of(2)
            && count > limit
        {
            count -= 1;
        }
        if count != cell.count {
            *cell = crate::cell::resize(panel, cell, count).ok()?;
        }
        crate::inserters::before_power(&mut cell.board);
    }
    let faces = cells.iter().map(Face::read).collect::<Option<Vec<_>>>()?;
    let step = faces[0].height - 1;
    if n == 1
        && job.placement == crate::plan::PlacementMode::Adaptive
        && job.max_interface.is_some_and(|h| h < 2 * step + 1)
        && matching(&faces, plan, &[false, true])
    {
        if let Ok(mut v) = serial::solve(job, plan, trial, &cells, &faces) {
            if v.check(job, plan).is_ok() {
                let mut resolved = job.clone();
                resolved.floor.insert(
                    "row_counts".into(),
                    json!(cells.iter().map(|r| r.count).collect::<Vec<_>>()),
                );
                v.replay = crate::search::replay_settings(&resolved, plan, trial, false).ok()?;
                return Some(v);
            }
        }
    }
    let mut best = None;
    for mask in row_patterns(cells.len(), step) {
        if !matching(&faces, panel, &mask) {
            continue;
        }
        let mut top = 0;
        let mut rows = Vec::new();
        for (i, (cell, face)) in cells.iter().zip(&faces).enumerate() {
            rows.push(Row::place(cell, face, top, mask[i]).ok()?);
            top += face.height - 1;
        }
        let h = top + 1;
        let candidate = mount(panel, &rows, h, trial)
            .and_then(|d| tile(plan, panel, d, n, trial))
            .and_then(merge_tile_outputs)
            .and_then(|d| {
                crate::search::finish(
                    job,
                    plan,
                    trial,
                    (0..n)
                        .flat_map(|_| rows.iter().map(|r| r.cell.clone()))
                        .collect(),
                    d,
                    false,
                )
            });
        if let Ok(mut c) = candidate {
            let mut resolved = job.clone();
            resolved.floor.insert(
                "row_counts".into(),
                json!(cells.iter().map(|r| r.count).collect::<Vec<_>>()),
            );
            c.replay = crate::search::replay_settings(&resolved, plan, trial, false).ok()?;
            best = Some(if let Some(other) = best {
                crate::search::choose(job, plan, Ok(other), Ok(c)).ok()?
            } else {
                c
            });
        }
    }
    best
}
