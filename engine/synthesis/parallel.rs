//! Repeatable faces are sized by the production graph. Contacts belong to
//! the faces, so changing a repeat count relocates all downstream terminals.
use super::*;
use crate::{
    fabric, inserters,
    plan::{Job, Process},
    power, report,
};
use std::collections::BTreeMap;
mod arrange;
mod assembly;
mod cascade;
mod casting;
mod chain;
mod coverage;
mod face;
mod lattice;
mod manifold;
mod options;
mod refining;
mod stepped;
#[cfg(test)]
mod tests;
mod track;
pub(crate) use options::{offers, opening, validate};
use options::{Inlet, Shape, Through};
pub(crate) use refining::Refinements;

#[derive(Clone, Copy)]
struct Recipe<'a> {
    id: usize,
    op: &'a Process,
    product: &'a str,
    yield_: f64,
}
impl<'a> Recipe<'a> {
    fn at(plan: &'a Plan, id: usize) -> Option<Self> {
        let op = plan.processes.get(id)?;
        let (product, &yield_) = op.outputs.first_key_value()?;
        (op.outputs.len() == 1 && data().machines[&op.machine].size == 3 && !op.beacons).then_some(
            Self {
                id,
                op,
                product,
                yield_,
            },
        )
    }

    fn source(plan: &'a Plan, k: &str) -> Option<Self> {
        if plan.inputs_s.contains_key(k) {
            return None;
        }
        let mut matches = plan
            .processes
            .iter()
            .enumerate()
            .filter(|(_, op)| op.outputs.contains_key(k));
        let id = matches.next()?.0;
        if matches.next().is_some() {
            return None;
        }
        Self::at(plan, id)
    }

    fn inputs<const S: usize, const F: usize>(self) -> Option<([&'a str; S], [&'a str; F])> {
        let (mut solids, fluids): (Vec<_>, Vec<_>) = self
            .op
            .inputs
            .keys()
            .map(String::as_str)
            .partition(|k| !data().is_fluid(k));
        solids.sort_by(|a, b| self.op.inputs[*b].total_cmp(&self.op.inputs[*a]));
        Some((solids.try_into().ok()?, fluids.try_into().ok()?))
    }

    fn need(self, key: &str) -> f64 {
        self.op.runs_s * self.op.inputs[key]
    }
    fn capacity(self) -> f64 {
        self.yield_ * self.op.capacity(0)
    }
    fn min_width(self, parallel: i32, use_: f64) -> i32 {
        ((self.op.runs_s / (self.op.capacity(0) * parallel as f64 * use_) - EPS).ceil() as i32)
            .max(1)
    }

    fn place(self, b: &mut Board, plan: &Plan, p: P, d: u8, mirror: bool) -> Answer<()> {
        if self
            .op
            .inputs
            .keys()
            .chain(self.op.outputs.keys())
            .any(|k| data().is_fluid(k))
        {
            rows::oriented_machine(b, plan, self.id, p, d, mirror, false)
                .ok_or_else(|| format!("{} 管口冲突 {p:?}", self.op.recipe))
        } else {
            b.machine(self.op, p, d).map(drop)
        }
    }
}

fn require(ok: bool, reason: &str) -> Answer<()> {
    if !ok {
        return Err(reason.to_owned());
    }
    Ok(())
}

fn short(b: &mut Board, p: P, d: u8, fast: bool) -> Answer<usize> {
    let arm = if fast || !inserters::allowed("inserter") {
        inserters::pickup()
    } else {
        "inserter"
    };
    b.add(arm, p, d, json!({}))
}

fn long(b: &mut Board, p: P, d: u8) -> Answer<()> {
    b.add(inserters::LONG, p, d, json!({})).map(drop)
}

fn dir(a: P, z: P) -> Answer<u8> {
    [E, W, N, S]
        .into_iter()
        .find(|&d| a.step(d, a.distance(z)) == z)
        .ok_or_else(|| format!("折线缺少拐点 {a:?} {z:?}"))
}

fn path(b: &mut Board, points: &[P], exit: u8) -> Answer<()> {
    for edge in points.windows(2) {
        let (a, z) = (edge[0], edge[1]);
        let d = dir(a, z)?;
        for i in 0..a.distance(z) {
            b.belt(a.step(d, i), d)?;
        }
    }
    b.belt(*points.last().ok_or("空传送带")?, exit)?;
    Ok(())
}

fn straight(b: &mut Board, a: P, z: P) -> Answer<()> {
    path(b, &[a, z], dir(a, z)?)
}

fn under(b: &mut Board, a: P, z: P) -> Answer<()> {
    b.underground(a, z, dir(a, z)?, 1)
}

fn fork(b: &mut Board, p: P, d: u8) -> Answer<()> {
    b.add(BeltTier::ALL[0].splitter, p, d, json!({})).map(drop)
}

fn span(b: &mut Board, k: &str, a: P, z: P) -> Answer<()> {
    let d = dir(a, z)?;
    for i in 0..=a.distance(z) {
        b.pipe(a.step(d, i), k)?;
    }
    Ok(())
}

fn landing(b: &mut Board, k: &str, p: P, d: u8, reach: i32) -> Answer<()> {
    let z = p.step(d, reach);
    b.underground(p, z, d, 3)?;
    for q in [p, z] {
        b.tag(q, k);
        b.pipes.entry(k.into()).or_default().push(q);
    }
    Ok(())
}

pub(crate) fn check(job: &Job, plan: &Plan, b: &Board) -> Answer<Value> {
    let mut counts = BTreeMap::new();
    for e in &b.entities {
        if !data().allowed(&e.name, &plan.surface) {
            return Err(format!("地表无法放置 {}", e.name));
        }
        if !e.recipe.is_empty() {
            *counts.entry(&e.recipe).or_insert(0) += 1;
        }
    }
    let mut loads = vec![];
    for op in &plan.processes {
        let machines = counts.get(&op.recipe).copied().unwrap_or(0);
        let limit = if op.beacons {
            b.entities
                .iter()
                .filter(|e| e.recipe == op.recipe && e.name == op.machine)
                .map(|e| crate::towers::commissioned_capacity(b, op, e.pos))
                .sum()
        } else {
            op.capacity(0) * machines as f64
        };
        if limit * job.utilization + EPS < op.runs_s {
            return Err(format!(
                "{} 的 {} 台设备产能不足 {limit} / {}",
                op.recipe, machines, op.runs_s
            ));
        }
        loads.push(json!({"recipe":op.recipe,"machines":machines,
            "capacity_s":limit,"runs_s":op.runs_s,"fraction":op.runs_s/limit}));
    }
    Ok(Value::Array(loads))
}

pub(crate) fn eligible(job: &Job, plan: &Plan) -> bool {
    !job.beacons
        && !job.platform()
        && !job.recycle_overflow
        && plan.recycle_s.is_empty()
        && plan.fluid_void_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !data().lightning.contains_key(&plan.surface)
        && !plan.belts.input.stacked
        && !plan.belts.output.stacked
        && job.inserters.contains(inserters::LONG)
        && plan.processes.iter().all(|op| !op.beacons)
        && plan.outputs_s.keys().all(|k| !data().is_fluid(k))
}

pub(crate) fn build(job: &Job, plan: &Plan, trial: usize) -> Answer<report::Candidate> {
    let choice = Shape::parse(&job.floor["parallel_rows"])?;
    let assembled = if job.beacons {
        manifold::assemble(job, plan, &choice)?
    } else {
        require(eligible(job, plan), "工艺不支持对向生产排")?;
        let mut reserved;
        let sizing = if let Some(percent) = choice.capacity_reserve_percent {
            reserved = job.clone();
            reserved.utilization /= 1. + f64::from(percent) / 100.;
            &reserved
        } else {
            job
        };
        arrange::assemble(sizing, plan, &choice)?
    };
    let arrange::Floor {
        mut b,
        size,
        links,
        mut details,
    } = assembled;
    fabric::check_grid(size)?;
    if job.beacons {
        if let Some(percent) = choice.capacity_reserve_percent {
            let envelope = choice
                .nesting
                .filter(|s| s.fill_output)
                .and_then(|_| refining::output_envelope(plan));
            coverage::reduce(
                &mut b,
                envelope.as_ref().unwrap_or(plan),
                job.utilization,
                percent,
            );
        }
    }
    let mut size = size;
    if links.is_empty() && job.beacons {
        let (lo, hi) = b.bounds();
        if lo.1 > 0 {
            let mut packed = Board::default();
            packed.append(&b, P(0, -lo.1))?;
            size.1 = hi.1 - lo.1;
            b = packed;
        }
    }
    if choice.nesting.is_some_and(|v| v.complete_lines) {
        let pins = links
            .iter()
            .flat_map(|l| [l.from.next(), l.to.before()])
            .collect();
        let moves = crate::normalize::periods::complete(&mut b, &pins);
        details["completed_lines"] = json!(moves);
    }
    let mixed = choice.nesting.is_some_and(|v| v.mixed_grid);
    let mut compact;
    let routing_job = if mixed || choice.nesting.is_some_and(|v| v.medium_grid) {
        require(
            !job.power.contains_key("pole") && !power::strict(job),
            "自动选择杆型与指定杆型或严格格点不兼容",
        )?;
        compact = job.clone();
        compact
            .power
            .insert("pole".into(), json!("medium-electric-pole"));
        &compact
    } else {
        job
    };
    crate::progress::phase(crate::progress::Phase::Route, "连接并行生产线");
    let result = route_floor(
        b,
        size,
        &links,
        routing_job,
        plan,
        choice.nesting.is_some() || choice.service_gap,
    )?;
    let Plumbed {
        mut b,
        rounds,
        exchanges,
        ordering,
    } = result;
    if mixed {
        b = power::mixed::combine(&b, routing_job).ok_or("没有可减少杆数的混合电网")?;
    }
    crate::progress::phase(crate::progress::Phase::Check, "核算生产排负载");
    let loads = check(job, plan, &b)?;
    let mut metrics = report::estimate(&b, job, plan, &Value::Null);
    if choice.double_header {
        details["through"] = json!(choice.through);
    }
    metrics["parallel"] = details;
    if let Some(ordering) = ordering {
        metrics["parallel"]["routing_order"] = ordering;
    }
    metrics["transposed_pairs"] = json!(exchanges);
    let mut replay = crate::search::replay_settings(job, plan, trial, false)?;
    replay["floor"]["parallel_rows"] = json!(choice);
    Ok(report::Candidate {
        b,
        trial,
        rounds,
        metrics,
        loads,
        heating: Value::Null,
        replay,
        compaction_sites: None,
        dispatch: None,
    })
}

struct Plumbed {
    b: Board,
    rounds: usize,
    exchanges: usize,
    ordering: Option<Value>,
}

fn route_floor(
    base: Board,
    size: P,
    links: &[fabric::Link],
    job: &Job,
    plan: &Plan,
    flexible: bool,
) -> Answer<Plumbed> {
    let mut failures = Vec::new();
    let mut reasons = Vec::new();
    let route = |mut b: Board, order: &str| -> Answer<Plumbed> {
        match order {
            "scarce" => {
                power::guard::protect(&mut b, size, job, links, &BTreeSet::new(), usize::MAX)?;
            }
            "critical" => {
                power::construction(&mut b, size, job)?;
                power::guard::protect(&mut b, size, job, links, &BTreeSet::new(), 2)?;
            }
            "coverage" => power::construction(&mut b, size, job)?,
            "reserve" => power::reserve(&mut b, size, job, links)?,
            "grid" => {
                power::construction(&mut b, size, job)?;
                power::install(&mut b, size, job, &plan.surface)?;
            }
            _ => (),
        }
        let rounds = fabric::negotiated(&mut b, size, links, job.seed, &BTreeMap::new(), job)?;
        b.open_spans()?;
        let exchanges = fabric::access::transpose(&mut b, &job.build_prices);
        let supply=|board:&mut Board| -> Answer<()> {
            if order != "grid" {
                power::install(board, size, job, &plan.surface)?;
                power::construction(board, size, job)?;
            }
            if !job.platform() {power::check_consumers(board)?;}
            Ok(())
        };
        let aligned=crate::inserters::parallel(&b,order!="grid"||job.platform(),size,job)
            .and_then(|mut next|{
                supply(&mut next).ok()?;
                check(job,plan,&next).ok()?;
                Some(next)
            });
        if let Some(placed)=aligned{b=placed;}else{supply(&mut b)?;}
        crate::import::check_edges(&b)?;
        b.check_belt_spans()?;
        crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
        Ok(Plumbed {
            b,
            rounds,
            exchanges,
            ordering: None,
        })
    };
    if !flexible {
        let constrained = base.entities.iter().any(|e|e.hand_reach().is_some());
        if !constrained || links.is_empty() && base.pipes.is_empty(){return route(base, "routing");}
        let mut guarded=base.clone();
        if power::guard::protect(&mut guarded,size,job,links,&BTreeSet::new(),2).is_ok_and(|pads|!pads.is_empty()){
            if let Ok(routed)=route(guarded,"guarded"){return Ok(routed);}
        }
        return route(base, "routing");
    }
    for order in [
        "routing", "critical", "reserve", "coverage", "scarce", "grid",
    ] {
        match route(base.clone(), order) {
            Ok(mut ready) => {
                ready.ordering = Some(json!({"chosen":order,"discarded":failures}));
                return Ok(ready);
            }
            Err(e) => {
                failures.push(json!({"order":order,"reason":e}));
                if !reasons.contains(&e) {
                    reasons.push(e);
                }
            }
        }
    }
    Err(reasons.join(" / "))
}
