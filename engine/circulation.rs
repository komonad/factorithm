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

// A stack inserter waits for a full hand even on a lightly loaded belt.
// Retain stacking when the shared lane or a single arm requires it.
fn stack_drop(op: &Process, item: &str, hands: usize) -> bool {
    let db = data();
    let arm = crate::inserters::pickup();
    let batch = crate::inserters::hand_capacity(arm).min(db.stack(item));
    let speed = crate::inserters::belt_service_at(arm, false, false, batch);
    let lane = crate::inserters::belt(item).speed(db) / 2.;
    let qty = op.outputs[item];
    let peak = op.capacity(0) * qty / hands as f64;
    op.beacons || op.runs_s * qty / 2. > lane + EPS || peak > speed * 0.8 + EPS
}

fn hand(b: &mut Board, p: P, d: u8, k: &str, stack: bool, filter: bool) -> Answer<usize> {
    let mut a = json!({});
    if filter {
        a["filter_mode"] = json!("whitelist");
        a["filters"] = json!([{"index":1,"name":k,"quality":"normal","comparator":"="}]);
    }
    let arm = if stack { crate::inserters::output(k) } else { crate::inserters::pickup() };
    let id = b.add(arm, p, d, a)?;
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

/// A controlled drain consumes the balance after the burners. Routing,
/// tier choice and the heated perimeter can all change the burner demand.
pub(crate) fn update_demand(candidate: &mut Candidate, plan: &Plan) -> Answer<()> {
    let Some(current) = candidate.dispatch.as_deref() else {
        return Ok(());
    };
    if current.fluid_void_s.is_empty() || candidate.heating["self_fueled"] != true {
        return Ok(());
    }
    let Some(line) = split::Line::recognize(plan) else {
        return Ok(());
    };
    let dispatch = line.balance(plan, &candidate.heating)?;
    candidate.loads = loads(&candidate.b, &dispatch)?;
    candidate.dispatch = Some(std::sync::Arc::new(dispatch));
    Ok(())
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
    // With several independent panels the clearance between headers
    // affects every copy. Change that clearance before varying tower pitch.
    let frame_trial = if partitions > 2 && job.first_route.is_some() {
        rows::Frame::vary_clearance(trial)
    } else {
        trial
    };
    let frame = rows::Frame::new(&panel, frame_trial, job, partitions)?;
    if let Some(dense) = frame.compact(&panel) {
        let mut winner = Err("没有可行的回流间距".into());
        for variant in dense.folded(&panel).iter().chain([&dense, &frame]) {
            let next = assemble(job, plan, trial, &panel, variant);
            if job.first_route.is_some() && next.is_ok() {
                return next;
            }
            winner = crate::search::choose(job, plan, winner, next);
        }
        return winner;
    }
    assemble(job, plan, trial, &panel, &frame)
}

fn assemble(job: &Job, plan: &Plan, trial: usize, panel: &Cycle<'_>, frame: &rows::Frame) -> Answer<Candidate> {
    let mut b = Board::default();
    let partitions = frame.panels;
    let packed = frame.extent()?;
    let independent = partitions > 1 && job.best_effort && job.first_route.is_some()
        && (job.first_route == Some(crate::plan::RouteBounds::Free) || partitions > 2);
    let fits = partitions == 1 || job.max_interface.is_none_or(|h| h >= packed.1 - 2);
    let paired_first = (fits || independent) && bundle::precedes_stack(panel, frame, packed, trial);
    let pair = if paired_first {
        bundle::try_place(&mut b, panel, frame, plan, trial).ok().flatten()
    } else {
        None
    };
    let packed_result = if pair.is_some() {
        pair
    } else if independent {
        Some(supply::separate(&mut b, panel, frame, job, plan, trial)?)
    } else if !fits {
        None
    } else {
        match supply::place(&mut b, panel, frame, job, plan, trial) {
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
        let pair = if paired_first { None } else {
            bundle::try_place(&mut b, panel, frame, plan, trial)?
        };
        if let Some(result) = pair {
            result
        } else {
            strip::place(&mut b, panel, frame, job, plan, trial)?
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
    result.check_placement(job, plan)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_supply_preserves_an_ignition_path_and_outlet() -> Answer<()> {
        let job = Job::parse(include_str!("../examples/aquilo-120.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        let c = Cycle::match_graph(&plan, &job).unwrap();
        let mut errors = Vec::new();
        job.inserters.scope(|| job.quality.build(job.modules, || {
            crate::inserters::supply(&plan, || {
                for trial in 0..3 {
                    let frame = rows::Frame::new(&c, trial, &job, 1)?;
                    let dense = frame.compact(&c).unwrap();
                    for folded in dense.folded(&c).into_iter().rev() {
                        match assemble(&job, &plan, trial, &c, &folded) {
                            Ok(result) => {
                                assert!(result.metrics["interface_width"].as_i64().unwrap() < i64::from(dense.mid * 2 - 1));
                                return Ok(());
                            }
                            Err(e) => errors.push((trial, folded.offset, e)),
                        }
                    }
                }
                Err(format!("无法接通供热与回流网络 {errors:?}"))
            })
        }))
    }

    #[test]
    fn mirrored_banks_size_cooling_by_rate_and_connect_either_row_parity() -> Answer<()> {
        let mut source: Value = serde_json::from_str(include_str!("../examples/aquilo-120.json")).unwrap();
        for target in [90, 120, 150, 180] {
            source["per_min"]["cryogenic-science-pack"] = json!(target);
            let job = Job::parse(&source.to_string())?;
            let plan = crate::plan::for_layout(&job)?;
            let c = Cycle::match_graph(&plan, &job).unwrap();
            let full = rows::Frame::new(&c, 0, &job, 1)?;
            let compact = full.compact(&c).unwrap();
            assert!(compact.size().area() < full.size().area());
            assert!(compact.inlet_cooling);
            let required = c.product.runs_s / (2. * c.product.capacity(0));
            assert_eq!(compact.count, (required - EPS).ceil() as i32);
            for f in compact.folded(&c).iter().chain([&compact]) {
                let mut b = Board::default();
                rows::place(&mut b, &c, f, 0)?;
                b.open_spans()?;
                b.check_belt_spans()?;
                crate::pipeline::check(&b, crate::pipeline::LIMIT)?;
            }
        }
        Ok(())
    }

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
