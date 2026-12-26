//! The recovery floor and manufacturing cells share one routing and power graph.

mod mixed;
use super::{array::Plant, junction::feed, production::Network};
use crate::{
    board::*,
    catalog::data,
    flow::{self, Bus},
    plan::{Answer, Job, Plan},
    report::{self, Candidate},
};
pub(crate) use mixed::independent;
use serde_json::{json, Value};

fn intake(b: &mut Board, plant: &Plant<'_>, fluid_row: i32, slots: &[i32]) -> Answer<i32> {
    let n = slots.len() as i32;
    let start = (slots[0] + slots[slots.len() - 1] + 1 - n) / 2;
    let k = plant.net.feed;
    let source = plant.net.input_belts();
    let left = feed(b, slots, source, k, plant.net.root.runs_s)?;
    for (i, liquid) in plant
        .net
        .factory
        .inputs_s
        .keys()
        .filter(|k| data().is_fluid(k))
        .enumerate()
    {
        let row = fluid_row.min(start - 2) - i as i32 * 2;
        b.port(P(0, row), liquid, false)?;
        b.pipe(P(1, row), liquid)?;
    }
    Ok(left)
}

struct Station {
    placed: Plan,
    top: i32,
    sources: crate::placement::Sources,
    clearance: i32,
    fluid_row: i32,
}

fn station(
    plant: &Plant<'_>,
    graph: &mut crate::synthesis::Graph,
    trial: usize,
    lateral: bool,
) -> Answer<Station> {
    let demand = &plant.net.factory;
    let mut placed = demand.clone();
    plant.processors(graph, &mut placed.inputs_s)?;
    let top = 2;
    let mut sources = plant.sources();
    let lanes = sources.ports.values().map(Vec::len).sum::<usize>() as i32;
    let fluid_row = 2 * demand
        .inputs_s
        .keys()
        .filter(|k| data().is_fluid(k))
        .count() as i32
        - 1;
    let clearance = if trial.is_multiple_of(2) {
        4
    } else {
        (lanes + 2).max(4)
    }
    .max(fluid_row + 2);
    if lateral {
        // The lower rack starts one tile below the manufacturing floor.
        // Translate its pins into the coordinate frame of the first strip.
        sources.lateral = true;
        for pin in sources.ports.values_mut().flatten() {
            pin.p.1 += clearance - top - 1;
        }
    }
    Ok(Station {
        placed,
        top,
        sources,
        clearance,
        fluid_row,
    })
}

fn mount(
    job: &Job,
    plant: &mut Plant<'_>,
    mut graph: crate::synthesis::Graph,
    trial: usize,
    lateral: bool,
) -> Answer<(crate::synthesis::Graph, crate::placement::Placement, P)> {
    if crate::placement::joint::free(job) {
        return mixed::place(job, plant, graph, trial);
    }
    let Station {
        placed,
        top,
        sources,
        clearance,
        fluid_row,
    } = station(plant, &mut graph, trial, lateral)?;
    let mut p = crate::placement::open(job, &placed, &mut graph, trial, sources)?;
    let height = p.size.1 + top;
    let mut b = Board::default();
    if !lateral {
        plant.arrange(&graph, &p.offsets, p.size.0 - plant.rack.width - 1);
    }
    let rack = &plant.rack;
    let line = (if lateral { clearance } else { height + 1 }) - rack.board.bounds().0 .1;
    let slots = rack.slots.iter().map(|&y| y + line).collect::<Vec<_>>();
    let start = intake(
        &mut b,
        plant,
        if lateral { fluid_row } else { height / 2 },
        &slots,
    )?;
    let shift = P(start, line);
    b.append(&rack.board, shift)?;
    let right = if lateral {
        start + rack.width + 1 + p.size.0
    } else {
        (start + rack.width + 1).max(p.size.0)
    };
    let size = crate::power::guard::powered_extent(&b, P(right, b.bounds().1 .1.max(height)), job)?;
    let by = P(size.0 - p.size.0, top);
    b.append(&p.b, by)?;
    for offset in &mut p.offsets {
        *offset = *offset + by;
    }
    for link in &mut p.links {
        link.from = link.from.shift(by);
        link.to = link.to.shift(by);
    }
    let mut bus = Bus {
        draw_limits: plant.draw_limits.clone(),
        separate_draws: job
            .floor
            .get("recovery_supply")
            .is_some_and(|v| v == "separate" || v == "pooled"),
        ..Bus::default()
    };
    for &z in &graph.external {
        bus.add(graph.sink(z).clone(), p.offsets[z.owner], false)
    }
    for &a in &graph.supply {
        bus.add(graph.source(a).clone(), p.offsets[a.owner], true);
    }
    for (k, points) in &rack.ports {
        let sinks = bus
            .sinks
            .get(k)
            .ok_or_else(|| format!("缺少 {k} 的消耗端"))?;
        let q = sinks.iter().map(|v| v.rate).sum::<f64>() / points.len() as f64;
        for &pos in points {
            bus.add(Flow::new(k, q, pos, N), shift, true);
        }
    }
    let routes = flow::distributed(bus, &mut b, size, &p.links)?;
    p.links.extend(routes);
    p.b = b;
    p.size = size;
    Ok((graph, p, by))
}

fn assemble(
    job: &Job,
    plant: &mut Plant<'_>,
    graph: crate::synthesis::Graph,
    trial: usize,
    lateral: bool,
) -> Answer<Candidate> {
    let producers = graph.blocks.len();
    let (graph, p, _) = mount(job, plant, graph, trial, lateral)?;
    let cells = graph
        .blocks
        .into_iter()
        .take(producers)
        .map(|block| block.cell)
        .collect();
    let draft = crate::floor::Draft {
        b: p.b,
        size: p.size,
        links: p.links,
        offsets: p.offsets,
    };
    crate::search::finish(job, &plant.net.factory, trial, cells, draft, true)
}

fn assembly<'a>(
    job: &Job,
    plan: &'a Plan,
    trial: usize,
    detached: bool,
) -> Answer<(Job, crate::synthesis::Graph, Plant<'a>)> {
    let net = Network::new(plan)?;
    let mut local = job.clone();
    local.raw = Some(net.factory.inputs_s.keys().cloned().collect());
    local.recycle_overflow = false;
    if !local.design.contains_key("choices") {
        let choices = crate::synthesis::paired_rows(&local, &net.factory, trial)?;
        local.design.insert("choices".into(), Value::Array(choices));
    }
    let mut graph = crate::synthesis::unfed(&local, &net.factory, trial)?;
    crate::discharge::stage(&mut graph, &local, &net.factory)?;
    let plant = if detached {
        Plant::create(job, net, &graph, trial, true)
    } else {
        Plant::new(job, net, &graph, trial)
    }?;
    Ok((local, graph, plant))
}

pub(crate) fn decision_floor(
    job: &Job,
    plan: &Plan,
    trial: usize,
    lateral: bool,
) -> Answer<crate::solver::floor::Floor> {
    let (local, mut graph, plant) = assembly(job, plan, trial, crate::placement::joint::free(job))?;
    let Station {
        placed, sources, ..
    } = station(&plant, &mut graph, trial, lateral)?;
    crate::placement::joint::prepare(&local, &placed, graph, trial, sources)
}

pub(crate) fn decision_probe(
    job: &Job,
    plan: &Plan,
    trial: usize,
    lateral: bool,
) -> Answer<(
    Plan,
    crate::synthesis::Graph,
    crate::placement::Placement,
    P,
)> {
    let (local, graph, mut plant) = assembly(job, plan, trial, crate::placement::joint::free(job))?;
    let (graph, p, by) = mount(&local, &mut plant, graph, trial, lateral)?;
    Ok((plant.net.factory.clone(), graph, p, by))
}

pub(crate) fn synthesize(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    let result = realize(job, plan, trial);
    if result.is_ok()
        || job.floor.contains_key("assignment")
        || job.floor.contains_key("recovery_supply")
    {
        return result;
    }
    let mut alternative = job.clone();
    if super::joint(job) {
        alternative
            .floor
            .insert("recovery_supply".into(), json!("priority"));
        if let Ok(solution) = realize(&alternative, plan, trial) {
            return Ok(solution);
        }
    }
    if plan
        .processes
        .iter()
        .filter(|p| p.machine == "recycler")
        .any(|p| {
            p.outputs
                .iter()
                .any(|(k, v)| v * p.runs_s > data().belt_rate(k))
        })
    {
        alternative
            .floor
            .insert("recovery_supply".into(), json!("separate"));
        if let Ok(solution) = realize(&alternative, plan, trial) {
            return Ok(solution);
        }
    }
    if job.surplus_strategy == crate::plan::SurplusStrategy::Auto {
        if plan.processes.iter().any(|p| {
            p.machine == "recycler" && p.inputs.keys().any(|k| p.runs_s > data().belt_rate(k))
        }) {
            alternative
                .floor
                .insert("recovery_supply".into(), json!("joint"));
            if let Ok(solution) = realize(&alternative, plan, trial) {
                return Ok(solution);
            }
        }
        alternative
            .floor
            .insert("recovery_supply".into(), json!("pooled"));
        return realize(&alternative, plan, trial).or(result);
    }
    result
}

fn realize(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    let (local, graph, mut plant) = assembly(job, plan, trial, crate::placement::joint::free(job))?;
    let fixed = if crate::placement::joint::free(job) {
        Some(false)
    } else {
        job.floor
            .get("assignment")
            .and_then(|v| v.get("lateral"))
            .and_then(Value::as_bool)
    };
    let compare =
        job.max_interface.is_some() || job.placement == crate::plan::PlacementMode::Adaptive;
    let mut result = loop {
        let mut build = |side| {
            assemble(&local, &mut plant, graph.clone(), trial, side).map(|mut c| {
                c.metrics = report::estimate(&c.b, job, plan, &Value::Null);
                c
            })
        };
        let result = match fixed {
            Some(side) => build(side),
            None if compare => {
                let side = build(true);
                crate::search::choose(job, plan, build(false), side)
            }
            None => build(false),
        };
        match result {
            Ok(candidate) => break candidate,
            Err(reason) => {
                if !plant.retry_feed() {
                    return Err(reason);
                }
            }
        }
    };
    let b = &result.b;
    for p in plan.processes.iter().filter(|p| p.machine == "recycler") {
        let machines = b.entities.iter().filter(|e| e.recipe == p.recipe).count();
        let capacity = if p.recipe == plant.net.root.recipe {
            plant.net.machine_rate(plant.beacons) * machines as f64 / 2.
        } else {
            let spec = plant
                .net
                .branches
                .iter()
                .zip(&plant.branches)
                .find(|((_, op), _)| op.recipe == p.recipe)
                .ok_or_else(|| format!("缺少回收支路 · {}", p.recipe))?
                .1;
            spec.rate * machines as f64 / spec.sides as f64
        };
        result.loads.as_array_mut().ok_or("缺少回收机的负载记录")?.push(json!({"recipe":p.recipe,"machines":machines,"capacity_s":capacity,"runs_s":p.runs_s,"fraction":p.runs_s/capacity}));
    }
    result.replay =
        if job.floor.contains_key("assignment") || job.floor.contains_key("recovery_supply") {
            crate::search::replay_settings(job, plan, trial, true)?
        } else {
            Value::Null
        };
    Ok(result)
}

/// Quantities for the first recovery graph. Routing may select another
/// topology, whose actual production contracts travel with its machines.
pub(crate) fn estimate(job: &Job, plan: &Plan) -> Answer<Value> {
    let job = &*job.for_surface(&plan.surface);
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,||{
        let trial=job.floor.get("variant").and_then(Value::as_u64).unwrap_or_default() as usize;
        let detached=crate::placement::joint::free(job);
        let (_,mut graph,plant)=assembly(job,plan,trial,detached)?;
        let mut demand=plant.net.factory.clone();
        let producers=graph.blocks.len();
        if detached{
            plant.expose(&mut graph,&mut demand)?;
        }else{
            plant.processors(&mut graph,&mut demand.inputs_s)?;
        }
        let boards=std::iter::once(&plant.rack.board).chain(graph.blocks[producers..].iter().map(|b|&b.cell.board));
        let mut stages=Vec::new();
        let mut mixed=0;
        let mut fixed=0;
        for b in boards{
            for e in &b.entities{
                if e.name=="recycler"{
                    if e.recipe.is_empty(){mixed+=1;}else{fixed+=1;}
                }
                if let Some(spec)=&e.disposal{
                    let mut row=json!(spec.as_ref());
                    row["recipe"]=json!(e.recipe);
                    row["machine"]=json!(e.name);
                    stages.push(row);
                }
            }
        }
        Ok(json!({"variant":trial,"manufacturing":stages,"fixed_recyclers":fixed,"mixed_recyclers":mixed}))
    })))
}
