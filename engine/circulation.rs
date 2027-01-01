//! A process with one return fluid can share its two headers with the
//! reverse conversion. Solid ingredients and product travel on opposite faces.

use crate::{
    board::*,
    catalog::data,
    plan::{Answer, Job, Plan, Process, EPS},
    report::{self, Candidate},
};
use serde_json::{json, Value};

mod bundle;
mod split;
mod rows;
mod start;
mod strip;

mod supply;

struct Cycle<'a> {
    job: &'a Job,
    product: &'a Process,
    cooling: &'a Process,
    makeup: &'a Process,
    split: &'a Process,
    fuel: &'a Process,
    refining: &'a Process,
    smelt: &'a Process,
    flow: &'a str,
    back: &'a str,
    exhaust: &'a str,
    combustible: &'a str,
}

fn one<'a>(mut xs: impl Iterator<Item = &'a String>) -> Option<&'a str> {
    let k = xs.next()?;
    xs.next().is_none().then_some(k.as_str())
}

fn solid(op: &Process) -> Answer<&str> {
    op.solid_output()
        .map(|(k, _)| k)
        .ok_or_else(|| format!("{} 没有固态产物", op.recipe))
}

fn feed(op: &Process) -> Answer<&str> {
    one(op.inputs.keys().filter(|k| !data().is_fluid(k)))
        .ok_or_else(|| format!("{} 需要单一固态输入", op.recipe))
}

impl<'a> Cycle<'a> {
    fn match_graph(plan: &'a Plan, job: &'a Job) -> Option<Self> {
        let db = data();
        let product_key = one(plan.outputs_s.keys())?;
        let combustible = one(plan.recycle_s.keys())?;
        if !db.thermal.fuels.contains_key(combustible) || !db.heating.contains(&plan.surface) {
            return None;
        }
        let producer = |k: &str| plan.processes.iter().find(|op| op.outputs.contains_key(k));
        let product = producer(product_key)?;
        let flow = one(product.inputs.keys().filter(|k| db.is_fluid(k)))?;
        let back = one(product.outputs.keys().filter(|k| db.is_fluid(k)))?;
        let cooling = producer(flow)?;
        if !cooling.inputs.contains_key(back)
            || cooling.inputs.len() != 1
            || cooling.outputs.len() != 1
        {
            return None;
        }
        let makeup = plan
            .processes
            .iter()
            .find(|op| op.outputs.contains_key(back) && op.inputs.contains_key(combustible))?;
        let fuel = producer(combustible)?;
        let exhaust = one(fuel
            .inputs
            .keys()
            .filter(|k| makeup.inputs.contains_key(*k) && db.is_fluid(k)))?;
        let split = producer(exhaust)?;
        let split_product = split.solid_output()?.0;
        let plate = one(product
            .inputs
            .keys()
            .filter(|k| !db.is_fluid(k) && k.as_str() != split_product))?;
        let smelt = producer(plate)?;
        let precursor = feed(smelt).ok()?;
        let refining = producer(precursor)?;
        if !product.inputs.contains_key(split_product)
            || !refining.inputs.contains_key(exhaust)
            || !makeup.inputs.contains_key(precursor)
            || plan.processes.len() != 7
            || !plan
                .inputs_s
                .keys()
                .all(|k| db.is_fluid(k) || feed(refining) == Ok(k.as_str()))
        {
            return None;
        }
        for op in [product, cooling, makeup, split, refining, fuel] {
            if db.machines[&op.machine].size != 5 {
                return None;
            }
        }
        if db.machines[&smelt.machine].size != 3 {
            return None;
        }
        Some(Self {
            job,
            product,
            cooling,
            makeup,
            split,
            fuel,
            refining,
            smelt,
            flow,
            back,
            exhaust,
            combustible,
        })
    }
}

fn hand(b: &mut Board, p: P, d: u8, k: &str, stack: bool, filter: bool) -> Answer<usize> {
    let mut a = json!({});
    if filter {
        a["filter_mode"] = json!("whitelist");
        a["filters"] = json!([{"index":1,"name":k,"quality":"normal","comparator":"="}]);
    }
    let id = b.add(if stack { STACK } else { BULK }, p, d, a)?;
    b.tag(p, k);
    Ok(id)
}

fn tube(b: &mut Board, p: P, q: P, d: u8, item: &str) -> Answer<()> {
    b.underground(p, q, d, 3)?;
    for t in [p, q] {
        b.tag(t, item);
        b.pipes.entry(item.to_string()).or_default().push(t);
    }
    Ok(())
}

fn forward(s: i32) -> u8 {
    if s > 0 {
        S
    } else {
        N
    }
}
fn reach_radius(side: i32) -> i32 {
    side / 2 + 4
}

fn reach(b: &Board, pos: P, side: i32) -> usize {
    b.entities
        .iter()
        .filter(|e| {
            e.name == BEACON
                && (pos.0 - e.pos.0).abs().max((pos.1 - e.pos.1).abs()) <= reach_radius(side)
        })
        .count()
}

fn loads(b: &Board, plan: &Plan) -> Answer<Value> {
    let mut entries = vec![];
    for op in &plan.processes {
        let mut capacity = 0.;
        let mut count = 0;
        for e in b
            .entities
            .iter()
            .filter(|e| e.recipe == op.recipe && e.name == op.machine
                && e.attrs["control_behavior"]["set_recipe"] != true)
        {
            capacity += op.capacity(reach(b, e.pos, e.size.0));
            count += 1;
        }
        if capacity + EPS < op.runs_s {
            return Err(format!(
                "{} 容量不足 {:.2}/{:.2}",
                op.recipe, capacity, op.runs_s
            ));
        }
        entries.push(json!({"recipe":op.recipe,"machines":count,"capacity_s":capacity,"runs_s":op.runs_s,"fraction":op.runs_s/capacity}));
    }
    Ok(Value::Array(entries))
}

pub(crate) fn synthesize(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    if let Some(line) = split::Line::recognize(plan) {
        return line.build(job, plan, trial);
    }
    let cycle =
        Cycle::match_graph(plan, job).ok_or("余料回收需要可连接的供料、回流及自供热单元")?;
    let partitions = rows::partitions(&cycle)?;
    let mut local;
    let panel = if partitions > 1 {
        local = plan.clone();
        for proc in &mut local.processes {
            proc.runs_s /= partitions as f64;
        }
        Cycle::match_graph(&local, job).ok_or("无法拆分回流生产区")?
    } else {
        cycle
    };
    let mut b = Board::default();
    let frame = rows::Frame::new(&panel, trial, job, partitions)?;
    let packed = frame.extent()?;
    let packed_result = if partitions > 1 && job.max_interface.is_some_and(|h| h < packed.1 - 2) {
        None
    } else {
        match supply::place(&mut b, &panel, &frame, job, plan, trial) {
            Ok(rounds) => Some((packed, rounds)),
            Err(e) if partitions == 1 => return Err(e),
            Err(_) => {
                b = Board::default();
                None
            }
        }
    };
    let (size, rounds) = if let Some(result) = packed_result {
        result
    } else {
        // Keep the independent supply panels in the search when shared
        // banks need more local heat or electrical clearance.
        if let Some(result) = bundle::try_place(&mut b, &panel, &frame, plan, trial)? {
            result
        } else {
            strip::place(&mut b, &panel, &frame, job, plan, trial)?
        }
    };

    // Routing reservations expire when the headers are complete. A construction
    // port can now reuse an empty pad touching the commissioned heat network.
    crate::power::construction(&mut b, size, job)?;
    crate::power::install(&mut b, size, job, &plan.surface)?;
    b.open_spans()?;
    crate::heat::compact_belts(&mut b)?;
    let heating = crate::heat::self_fueled::commission(&mut b, panel.combustible, job)?;
    let loads = loads(&b, plan)?;
    let metrics = report::estimate(&b, job, plan, &heating);
    let result = Candidate {
        compaction_sites: None,
        dispatch: None,
        b,
        metrics,
        trial,
        rounds,
        heating,
        replay: Value::Null,
        loads,
    };
    result.check(job, plan)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_count_tracks_each_solid_lane_and_cooling_capacity() -> Answer<()> {
        let job = Job::parse(include_str!("../examples/planet-aquilo.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        let cycle = Cycle::match_graph(&plan, &job).unwrap();
        assert_eq!(rows::partitions(&cycle)?, 2);
        let mut split = plan.clone();
        for op in &mut split.processes {
            op.runs_s *= 0.5;
        }
        let cycle = Cycle::match_graph(&split, &job).unwrap();
        assert_eq!(rows::partitions(&cycle)?, 1);
        for k in [
            &cycle.product.recipe,
            &cycle.fuel.recipe,
            &cycle.cooling.recipe,
        ] {
            let mut spike = split.clone();
            let operation = spike
                .processes
                .iter_mut()
                .find(|op| op.recipe == *k)
                .unwrap();
            operation.runs_s = if *k == cycle.cooling.recipe {
                operation.capacity(4) * 4. + 1.
            } else {
                let (item, per_run) = operation.solid_output().unwrap();
                (data().belt_rate(item) + 1.) / per_run
            };
            assert_eq!(
                rows::partitions(&Cycle::match_graph(&spike, &job).unwrap())?,
                2
            );
        }
        Ok(())
    }
}
