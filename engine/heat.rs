//! A cold start uses a direct burner feed. The feed circuit measures the tower
//! and the thermal check follows only orthogonal pipe connections.

use crate::board::*;
use crate::catalog::data;
use crate::fabric::Link;
use crate::plan::{Answer, Job, Plan, EPS};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[path = "heat/battery.rs"]
mod battery;
mod bootstrap;
mod boundary;
mod charge;
pub(crate) mod coupling;
mod relay;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use boundary::buried_supply;
pub(crate) use boundary::{bank_access, extend_ports, ignition as ignition_load};
#[path = "heat/compact.rs"]
mod compact;
#[path = "heat/crossings.rs"]
mod crossings;
#[path = "heat/forest.rs"]
mod forest;
pub(crate) use forest::Access;
#[path = "heat/ignition.rs"]
pub(crate) mod ignition;
#[path = "heat/network.rs"]
mod network;
pub(crate) mod perimeter;

#[path = "heat/prime.rs"]
mod prime;
#[path = "heat/regulator.rs"]
pub(crate) mod regulator;
#[path = "heat/seams.rs"]
mod seams;
#[path = "heat/self_fueled.rs"]
pub(crate) mod self_fueled;
#[path = "heat/tree.rs"]
mod tree;
pub(crate) use battery::{profile, spacing, Spacing};
pub(crate) use compact::startup;
pub(crate) use crossings::{compact as compact_belts, compact_with_inlets, Crossings};
pub(crate) use seams::{append_shared, can_overlap};
use tree::Grid;

pub(crate) fn connect(b: &mut Board, job: &Job) -> Answer<()> {
    network::join(
        b,
        job.constraints
            .get("heat_network")
            .and_then(Value::as_str)
            .filter(|&mode| mode != "perimeter"),
    )
}

/// Quality scales the burn rate and the heat output by the same factor.
pub(crate) fn tower_watts() -> f64 {
    let db = data();
    db.thermal.watts * crate::quality::active().heating_towers.multiplier(db)
}

fn add_tower(b: &mut Board, p: P, row: i32, fuel: &str) -> Answer<()> {
    b.port(P(0, row), fuel, false)?;
    controlled(b, p, P(1, row), fuel)
}

fn controlled(b: &mut Board, p: P, pickup: P, fuel: &str) -> Answer<()> {
    controlled_at(b, p, pickup, W, fuel)
}

fn controlled_at(b: &mut Board, p: P, pickup: P, dir: u8, fuel: &str) -> Answer<()> {
    let signal = json!({"type":"virtual","name":"signal-T"});
    let arm = b.add("burner-inserter", pickup, dir, json!({}))?;
    b.tag(pickup, fuel);
    let tower = b.add(
        TOWER,
        p,
        N,
        json!({"control_behavior":{"read_temperature":true,"temperature_signal":signal}}),
    )?;
    b.wire(tower, arm, 1);
    Ok(())
}

pub fn reserve(b: &mut Board, size: P, plan: &Plan, trial: usize, job: &Job) -> Answer<()> {
    let existing = b.ports.len();
    let t = &data().thermal;
    let load = heating(b);
    let count = battery::planned(load, plan.processes.len(), trial);
    let mut fuels = ["solid-fuel", "rocket-fuel", "coal"];
    fuels.sort_by_key(|s| job.input_limits_s.contains_key(*s));
    let k = fuels
        .into_iter()
        .find(|s| {
            battery::can_feed(count, s)
                && !plan.inputs_s.contains_key(*s)
                && !plan.processes.iter().any(|op| op.outputs.contains_key(*s))
                && job
                    .input_limits_s
                    .get(*s)
                    .is_none_or(|v| load / t.fuels[*s] / t.effectivity < *v + EPS)
        })
        .ok_or("没有可供独立计量的供热燃料")?;
    if count > 2 {
        battery::reserve(b, size, count, trial, k)?;
        b.ports.rotate_left(existing);
        return Ok(());
    }
    if count * 3 > size.1 {
        return Err("热源供料端口数量不足".into());
    }
    let start = ((size.1 - count * 3) * [2, 1, 3, 0, 4][trial % 5]) / 4 + 1;
    for n in 0..count {
        let p = P(3, start + n * 3);
        // At a frame edge the central tile beside the tower is the
        // thermal connection. The burner can take the next slot inward.
        let on_edge = perimeter::preferred(job) && size.1 > 3;
        let offset = if count > 1 {
            if n == 0 {
                1
            } else {
                -1
            }
        } else if on_edge && p.1 == 1 {
            1
        } else if on_edge && p.1 == size.1 - 2 {
            -1
        } else {
            0
        };
        let y = p.1 + offset;
        add_tower(b, p, y, k)?;
    }
    // Thermal routing treats the first bank as the dedicated fuel supply.
    // A mounted production row can already have product ports on the board.
    b.ports.rotate_left(existing);
    Ok(())
}

/// Paired towers exchange heat through their touching faces. Put both fuel
/// ports at their shared edge so each arm reaches its own temperature sensor.
fn paired(b: &Board, size: P, offset: i32) -> Option<Board> {
    let p = b.entities.iter().find(|e| e.name == TOWER)?.pos;
    let q = p + P(0, 3 * offset);
    let (first, fuel, _) = b.ports.first()?;
    if !square(q, 3).all(|u| u.inside(size) && !b.occ.contains_key(&u)) {
        return None;
    }
    let mut next = b.clone();
    for x in 0..=1 {
        let old = P(x, first.1);
        let moved = P(x, p.1 + offset);
        let i = next.occ.remove(&old)?;
        if next.occ.insert(moved, i).is_some() {
            return None;
        }
        next.entities[i].pos = moved;
    }
    next.ports[0].0 .1 = p.1 + offset;
    add_tower(&mut next, q, p.1 + 2 * offset, fuel).ok()?;
    Some(next)
}

pub(crate) fn source_count<'a>(boards: impl Iterator<Item = &'a Board>, processes: usize) -> i32 {
    battery::count(boards.map(heating).sum(), processes)
}

fn heating(b: &Board) -> f64 {
    let rates = &data().heat_watts;
    b.entities
        .iter()
        .map(|e| rates.get(&e.name).copied().unwrap_or_default())
        .sum()
}

fn sources(b: &Board) -> (BTreeSet<P>, BTreeSet<P>) {
    let mut ports = BTreeSet::new();
    let mut hot = BTreeSet::new();
    for e in b.entities.iter().filter(|e| e.name == TOWER) {
        hot.extend(e.tiles());
        for &(dx, dy, d) in &data().thermal.ports {
            ports.insert((e.pos + P(dx, dy)).step(d as u8 / 4, 1));
        }
    }
    (ports, hot)
}

#[path = "heat/clearance.rs"]
mod clearance;
pub use clearance::{prepare, Clearance};

fn terminals(b: &Board, links: &[Link]) -> BTreeSet<P> {
    let mut guard = BTreeSet::new();
    for l in links {
        if l.from.next() != l.to.p {
            guard.extend([l.from.next(), l.to.before()]);
        }
    }
    for &(p, ref k, out) in &b.ports {
        if data().is_fluid(k) {
            guard.insert(p.step(if out { W } else { E }, 1));
        }
    }
    guard
}

fn install(b: &mut Board, tree: &BTreeSet<P>, options: &Crossings) -> Answer<()> {
    options.apply(b, tree)?;
    for &p in tree {
        b.add(HEAT, p, N, json!({}))?;
    }
    Ok(())
}

pub fn grow(b: &mut Board, size: P, links: &[Link], extra: &[P]) -> Answer<()> {
    let mut guard = BTreeSet::new();
    let mut contacts = extra.to_vec();
    let mut fixed = BTreeSet::new();
    if !links.is_empty() {
        guard = terminals(b, links);
        contacts.extend(&guard);
        for l in links {
            fixed.extend([l.from.p, l.to.p]);
        }
        for (p, d, _) in &b.faces {
            if b.get(*p).is_some_and(|e| e.name == "pipe") {
                guard.insert(p.step(*d, 1));
            }
        }
    }
    let options = Crossings::new(b, &fixed);
    let plan = Grid::new(b, size, &options, &guard, &contacts, BTreeSet::new()).plan(&options)?;
    install(b, &plan.tree, &options)
}

#[path = "heat/banks.rs"]
mod banks;
pub fn route(b: &mut Board, size: P, links: &[Link], job: &Job, trial: usize) -> Answer<usize> {
    banks::route(b, size, links, job, trial)
}

/// Material paths are tentative until their mouths and all fixed machines
/// have heat. A failed crossing returns only the blocking tiles to the router.
fn solve(b: &mut Board, size: P, links: &[Link], job: &Job, trial: usize) -> Answer<usize> {
    negotiate(b, size, links, job, trial, true)
}

/// Hold complete belt paths still while reconnecting the fluid networks
/// around a feasible heat tree. New pipe mouths must also have heat.
fn refit_pipes(
    b: &Board,
    fixed: &Board,
    size: P,
    plan: &tree::Network,
    options: &Crossings,
    seed: u32,
) -> Answer<(Board, usize)> {
    let extra_pipes = b
        .entities
        .iter()
        .filter(|e| {
            matches!(e.name.as_str(), "pipe" | "pipe-to-ground") && !fixed.occ.contains_key(&e.pos)
        })
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    if !plan.displace.is_subset(&extra_pipes) {
        return Err("非管道交叉".into());
    }
    let mut fresh = b.clone();
    crossings::remove(&mut fresh, &extra_pipes);
    fresh
        .tunnels
        .retain(|t| t.layer != 3 || !extra_pipes.contains(&t.a));
    fresh.pipes.clone_from(&fixed.pipes);
    fresh.terminals.clone_from(&fixed.terminals);
    install(&mut fresh, &plan.tree, options)?;
    let prices = rect(P(1, 0), P(size.0 - 1, size.1))
        .filter(|p| !fresh.occ.contains_key(p) && !extra_pipes.contains(p))
        .map(|p| (p, 15))
        .collect::<BTreeMap<_, _>>();
    let passes = crate::fabric::priced(&mut fresh, size, &[], seed, &prices, false)?;
    crossings::open(&mut fresh)?;
    grow(&mut fresh, size, &[], &[])?;
    Ok((fresh, passes))
}

pub(crate) fn negotiate(
    b: &mut Board,
    size: P,
    links: &[Link],
    job: &Job,
    trial: usize,
    compact_tree: bool,
) -> Answer<usize> {
    route_contacts(
        b,
        size,
        links,
        job,
        trial,
        if compact_tree {
            Routing::Compact
        } else {
            Routing::Standard
        },
        &mut crate::fabric::Conflict::default(),
    )
}

/// Fixed return headers leave few lateral escapes. Keep the solid feeds
/// in place when the last unheated contacts only require moving pipe mouths.
pub(crate) fn negotiate_headers(
    b: &mut Board,
    size: P,
    links: &[Link],
    job: &Job,
    trial: usize,
) -> Answer<usize> {
    header_report(
        b,
        size,
        links,
        job,
        trial,
        &mut crate::fabric::Conflict::default(),
    )
}

pub(crate) fn header_report(
    b: &mut Board,
    size: P,
    links: &[Link],
    job: &Job,
    trial: usize,
    failure: &mut crate::fabric::Conflict,
) -> Answer<usize> {
    route_contacts(b, size, links, job, trial, Routing::Headers, failure)
}

enum Routing {
    Standard,
    Compact,
    Headers,
}

fn route_contacts(
    b: &mut Board,
    size: P,
    links: &[Link],
    job: &Job,
    trial: usize,
    mode: Routing,
    failure: &mut crate::fabric::Conflict,
) -> Answer<usize> {
    let compact_tree = matches!(mode, Routing::Compact);
    let refit = !matches!(mode, Routing::Standard);
    let mut offset = 0u32;
    'restart: loop {
        if offset > 0 {
            crate::progress::step("重选热管与物料交叉点", offset as usize, 3);
        }
        let mut base = b.clone();
        let guard = terminals(&base, links);
        if compact_tree && trial % 3 == 1 {
            let mut early = base.clone();
            if grow(&mut early, size, links, &[]).is_ok() {
                base = early;
            }
        }
        let distributed = compact_tree && b.entities.iter().filter(|e| e.name == TOWER).count() > 2;
        let priced_cuts = distributed && spacing(trial) == Spacing::Shared;
        let soft = priced_cuts || matches!(trial % 4, 1 | 2);
        let mut prices = BTreeMap::new();
        if soft {
            for p in rect(P(1, 0), P(size.0 - 1, size.1)) {
                if !base.occ.contains_key(&p) {
                    prices.insert(p, 18);
                }
            }
        }
        let mut rounds = 0;
        let mut patches = 0;
        let mut last_fit = usize::MAX;
        for pass in 0..if compact_tree && heating(b) < tower_watts() {
            6
        } else {
            14
        } {
            let mut next = base.clone();
            let seed = job
                .seed
                .wrapping_add((trial + pass) as u32)
                .wrapping_add(offset);
            match crate::fabric::priced_report(
                &mut next,
                size,
                links,
                seed,
                &prices,
                job.first_route.is_some() && (!refit || base.heat_clearance.is_empty()),
                failure,
            ) {
                Ok(n) => rounds += n,
                Err(_) if pass > 0 && offset < 3 => {
                    // Heat reservations depend on the previous material paths.
                    // Reopen those decisions if a later pass loses connectivity.
                    offset += 1;
                    continue 'restart;
                }
                Err(e) => {
                    if pass > 0 {
                        *failure = crate::fabric::Conflict::Unknown;
                    }
                    return Err(e);
                }
            }
            crossings::open(&mut next)?;
            if compact_tree {
                crate::power::construction(&mut next, size, job)?;
            }
            let movable = next
                .occ
                .keys()
                .filter(|p| !base.occ.contains_key(p) && !guard.contains(p))
                .copied()
                .collect();
            let options = Crossings::new(&next, &BTreeSet::new());
            let grid = Grid::new(&next, size, &options, &BTreeSet::new(), &[], movable);
            let plan = if priced_cuts {
                grid.priced(&options)?
            } else {
                grid.plan(&options)?
            };
            let mut ready = plan.displace.is_empty();
            if ready {
                install(&mut next, &plan.tree, &options)?;
            } else if refit
                && patches < 4
                && plan.displace.len() < last_fit
                && plan.displace.iter().all(|&p| {
                    next.get(p)
                        .is_some_and(|e| matches!(e.name.as_str(), "pipe" | "pipe-to-ground"))
                })
            {
                patches += 1;
                last_fit = plan.displace.len();
                if let Ok((patched, n)) = refit_pipes(&next, &base, size, &plan, &options, seed) {
                    next = patched;
                    rounds += n;
                    ready = true;
                }
            }
            if ready {
                next.open_spans()?;
                compact_belts(&mut next)?;
                if perimeter::covered(&base) {
                    if let Err(reason) = network::join(&mut next, Some("perimeter")) {
                        let Some(pads) = network::reopen(&next, &base, &guard) else {
                            return Err(reason);
                        };
                        base.reserved.extend(pads);
                        continue;
                    }
                } else if compact_tree {
                    if distributed {
                        forest::refine(&mut next, b, size)?;
                    } else {
                        compact::refine(&mut next, size)?;
                    }
                } else if refit && base.heat_clearance.is_empty() {
                    forest::refine(&mut next, &base, size)?;
                } else if !base.heat_clearance.is_empty() {
                    if let Some(shared) = (refit && !self_fueled::distributed(job, trial))
                        .then(|| self_fueled::consolidate(&next, &base, size))
                        .flatten()
                    {
                        next = shared;
                    } else {
                        forest::refine(&mut next, &base, size)?;
                        prime::connect(&mut next)?;
                        ignition::monitor(&mut next)?;
                    }
                }
                *b = next;
                return Ok(rounds);
            }
            for p in plan.displace {
                if soft && pass < 4 {
                    *prices.entry(p).or_default() += 75;
                } else {
                    base.reserved.insert(p);
                }
            }
        }
        return Err("热管与物料路径无法同时连通".into());
    }
}

fn distances(b: &Board, contacts: bool) -> Answer<BTreeMap<P, usize>> {
    let (ports, mut hot) = sources(b);
    let pipes: BTreeSet<_> = b
        .entities
        .iter()
        .filter(|e| e.name == HEAT)
        .map(|e| e.pos)
        .collect();
    if contacts {
        hot.extend(&pipes);
        for e in &b.entities {
            if data().heat_watts.get(&e.name).is_some_and(|v| *v > 0.)
                && !e.contact().any(|p| hot.contains(&p))
            {
                return Err(format!("{} {:?} 缺少热管接触", e.name, e.pos));
            }
        }
    }
    let mut steps = BTreeMap::new();
    let mut queue = VecDeque::new();
    for &p in ports.intersection(&pipes) {
        steps.insert(p, 1);
        queue.push_back(p);
    }
    while let Some(p) = queue.pop_front() {
        let d = steps[&p];
        for n in p.neighbors() {
            if pipes.contains(&n) && !steps.contains_key(&n) {
                steps.insert(n, d + 1);
                queue.push_back(n);
            }
        }
    }
    if steps.len() != pipes.len() {
        return Err("存在未接入供热网络的热管".into());
    }
    Ok(steps)
}

pub fn finish(b: &mut Board) -> Answer<Value> {
    let t = &data().thermal;
    let demand = heating(b);
    let steps = distances(b, true)?;
    let n = b.entities.iter().filter(|e| e.name == TOWER).count();
    if demand > tower_watts() * n as f64 {
        return Err("供热功率不足".into());
    }
    let longest = steps.values().max().copied().unwrap_or_default();
    let (c, estimate) = profile(b, demand, n, &steps)?;
    for e in b
        .entities
        .iter_mut()
        .filter(|e| e.name == "burner-inserter")
    {
        e.attrs["control_behavior"] = json!({"circuit_enabled":true,"circuit_condition":{
            "first_signal":{"type":"virtual","name":"signal-T"},"comparator":"<","constant":c}});
    }
    let (_, k, _) = b
        .ports
        .first()
        .filter(|(_, k, out)| !out && t.fuels.contains_key(k))
        .ok_or("供热网络缺少独立燃料入口")?;
    let mut record = json!({"networks":network::Network::trace(b)?.counts.len(),"edge_columns":network::columns(b),
            "watts":demand,"capacity_watts":tower_watts()*n as f64,"sources":n,"pipes":steps.len(),"setpoint_c":c,"longest_path":longest,
        "estimated_startup_s":estimate,"fuel":k,"fuel_per_s":demand/t.fuels[k]/t.effectivity});
    if coupling::outline(b).is_some() {
        boundary::prime(b, &mut record)?;
    }
    Ok(record)
}

#[cfg(test)]
#[path = "heat/tests.rs"]
mod tests;
