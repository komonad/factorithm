//! The recovery floor and manufacturing cells share one routing and power graph.

mod mixed;
mod pocket;
mod floor;
mod ports;
mod locality;
mod screen;
pub(crate) use screen::{candidates, shared_face_budget};
mod frontier;
pub(super) use frontier::select as frontier;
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

fn intake(b: &mut Board, plant: &Plant<'_>, fluid_row: i32, slots: &[i32], independent: bool, grouped:bool) -> Answer<i32> {
    let n = slots.len() as i32;
    let start = (slots[0] + slots[slots.len() - 1] + 1 - n) / 2;
    let k = plant.net.feed;
    let source = plant.inlets;
    let left = if independent && source == n && slots[0] > fluid_row {
        for &y in slots {
            let p = P(0, y);
            b.port(p, k, false)?;
            b.feeder_load.insert(p, plant.net.root.runs_s / f64::from(n));
        }
        2
    } else {
        feed(b, slots, source, k, plant.net.root.runs_s, grouped)?
    };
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
    top: i32,
    sources: crate::placement::Sources,
    clearance: i32,
    fluid_row: i32,
    overlap: i32,
}

fn attach(plant:&Plant<'_>,graph:&mut crate::synthesis::Graph,job:&Job,probe:bool)->Answer<Plan>{
    let mut placed=plant.net.factory.clone();
    plant.processors(graph,&mut placed.inputs_s,Some((job,probe)))?;
    Ok(placed)
}

fn station(
    plant: &Plant<'_>,
    trial: usize,
    lateral: bool,
    job:&Job,
) -> Answer<Station> {
    let demand = &plant.net.factory;
    let top = 2;
    let mut sources = plant.sources();
    let overlap = job.floor.get("recovery_overlap").and_then(Value::as_i64).unwrap_or(0) as i32;
    if overlap > 0 {
        if lateral || crate::placement::joint::free(job) {
            return Err("回收区重叠需要上下布置的生产区与回收区".into());
        }
        sources.size.1 = (sources.size.1 - overlap).max(0);
        for pin in sources.ports.values_mut().flatten() {
            pin.p.1 -= overlap;
        }
    }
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
    let clearance = if plant.rack.shared && lateral {fluid_row+1} else if job.floor.contains_key("recovery_columns") {
        let (lo, hi) = plant.rack.board.bounds();
        (job.max_interface.unwrap_or(hi.1 - lo.1 + 2) - (hi.1 - lo.1)).clamp(0, 2)
    } else if lateral && job.floor.contains_key("recovery_rows") {
        let (lo, hi) = plant.rack.board.bounds();
        let room = job.max_interface.unwrap_or(i32::MAX) - (hi.1 - lo.1);
        clearance.min(room.max(fluid_row + 1))
    } else {
        clearance
    };
    if lateral {
        // The lower rack starts one tile below the manufacturing floor.
        // Translate its pins into the coordinate frame of the first strip.
        sources.lateral = true;
        for pin in sources.ports.values_mut().flatten() {
            pin.p.1 += clearance - top - 1;
        }
    }
    Ok(Station {
        top,
        sources,
        clearance,
        fluid_row,
        overlap,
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
    let placed=attach(plant,&mut graph,job,false)?;
    let guided=lateral && job.floor.get("route_feedback").is_some_and(|v|v==true);
    let pressure=if guided {
        let (g,p,_)=position(job,plant,graph.clone(),&placed,trial,lateral,None,None)?;
        let probe=crate::towers::project(job,&plant.net.factory,trial,&g,&p)?;
        Some(floor::Pressure{hot:probe.routes.hot,lost:probe.lost})
    }else{None};
    position(job,plant,graph,&placed,trial,lateral,None,pressure.as_ref())
}

fn position(
    job:&Job,
    plant:&mut Plant<'_>,
    mut graph:crate::synthesis::Graph,
    placed:&Plan,
    trial:usize,
    lateral:bool,
    clearance_limit: Option<&mut i32>,
    pressure: Option<&floor::Pressure>,
) -> Answer<(crate::synthesis::Graph, crate::placement::Placement, P)> {
    let Station {
        top,
        mut sources,
        clearance,
        fluid_row,
        overlap,
    } = station(plant, trial, lateral,job)?;
    crate::progress::phase(crate::progress::Phase::Place, "组合生产区与回收区");
    let interleave = lateral && plant.rack.shared && job.floor.get("recovery_pack").is_some_and(|v|v==true);
    let spatial = job.floor.get("spatial_inputs").is_some_and(|v|v==true);
    if spatial || job.floor.get("balanced_inputs").is_some_and(|v|v==true) {
        locality::expose(&mut graph, placed)?;
    }
    let first_drain=graph.blocks.len();
    for unit in &plant.rack.drains {
        let mut block=crate::synthesis::Block::new("drain",0);
        block.cell.board=unit.board.clone();
        graph.blocks.push(block.finish()?);
    }
    let fixed=if interleave{None}else{pocket::fit(plant,&mut graph,&mut sources,job,trial)};
    let scope=if fixed.is_some(){&plant.net.factory}else{placed};
    let mut p = crate::placement::open(job, scope, &mut graph, trial, sources)?;
    let height = p.size.1 + top;
    let mut b = Board::default();
    if !lateral && !job.floor.contains_key("recovery_columns") {
        plant.arrange(&graph, &p.offsets, p.size.0 - plant.rack.width - 1);
    }
    let ordered = plant.by_consumer(job, &graph, &p.offsets)?;
    let rack = ordered.as_ref().unwrap_or(&plant.rack);
    if overlap > height {
        return Err("回收区重叠超出生产区高度".into());
    }
    let line = (if lateral { clearance } else { height + 1 - overlap }) - rack.board.bounds().0 .1;
    let slots = rack.slots.iter().map(|&y| y + line).collect::<Vec<_>>();
    let start = intake(
        &mut b,
        plant,
        if lateral { fluid_row } else { height / 2 },
        &slots,
        job.floor.get("recovery_columns").is_some_and(|s| s["independent"] == true || s["through_feeds"] == true),
        !job.allocation.get("group_inputs").is_some_and(|v| v == false),
    )?;
    let nested=if interleave && job.floor.get("nest_inputs").is_some_and(|v|v==true){
        super::junction::leading::nest(&b,&rack.board,&rack.slots,plant.net.feed,start,line)
    }else{None};
    let start=if let Some((joined,x))=nested{
        b=joined;
        x
    }else{
        b.append(&rack.board,P(start,line))?;
        start
    };
    let shift=P(start,line);
    let right = if lateral {
        start + rack.width + 1 + p.size.0
    } else {
        (start + rack.width + 1).max(p.size.0)
    };
    let size = crate::power::guard::powered_extent(&b, P(right, b.bounds().1 .1.max(height)), job)?;
    let by = P(size.0 - p.size.0, top);
    if let Some(limit) = clearance_limit {
        let free = frontier::approach(&p.b, by, &b, height + 1 - overlap);
        *limit = overlap + free.min(height - overlap);
    }
    if overlap > 0 && (p.b.reserved.iter().any(|&v| b.get(v + by).is_some())
        || p.b.occ.keys().any(|&v| b.reserved.contains(&(v + by))))
    {
        return Err("回收区占据了生产区的预留接口".into());
    }
    let packed=if interleave {
        floor::arrange(job,placed,&mut p,&mut graph,rack,&b,shift,by,size,trial,pressure)?
    } else {None};
    let size=if let Some((board,span))=packed {
        b=board;
        span
    } else {
    b.append(&p.b, by)?;
    for offset in &mut p.offsets {
        *offset = *offset + by;
    }
    for link in &mut p.links {
        link.from = link.from.shift(by);
        link.to = link.to.shift(by);
    }
    size
    };
    for (index,unit) in rack.drains.iter().enumerate(){
        let mut l=unit.transfer.clone();
        l.from=l.from.shift(shift);
        l.to=l.to.shift(p.offsets[first_drain+index]);
        p.links.push(l);
    }
    for arc in &rack.transfers {
        let mut link=arc.clone();
        link.from=link.from.shift(shift);
        link.to=link.to.shift(shift);
        p.links.push(link);
    }
    if let Some(part)=fixed{part.install(&mut b,&mut graph,&mut p.offsets,shift)?;}
    if let Some(mode)=job.floor.get("output_ends").and_then(Value::as_str) {
        let mut draft=crate::floor::Draft{b,size,links:p.links,offsets:p.offsets};
        crate::fabric::lanes::terminal::orient_outputs(&mut draft,mode=="longest");
        b=draft.b;
        p.offsets=draft.offsets;
        p.links=draft.links;
    }
    let mut bus = Bus {
        spatial_inputs:spatial,
        draw_limits: plant.draw_limits.clone(),
        separate_draws: job
            .floor
            .get("recovery_supply")
            .is_some_and(|v| v == "separate" || v == "pooled"),
        ..Bus::default()
    };
    bus.add_consumers(&graph, &p.offsets);
    for &a in &graph.supply {
        bus.add(graph.source(a).clone(), p.offsets[a.owner], true);
    }
    for (k, points) in &rack.ports {
        let sinks = bus
            .sinks
            .get(k)
            .ok_or_else(|| format!("缺少 {k} 的消耗端"))?;
        let required = sinks.iter().map(|v| v.rate).sum::<f64>();
        let local = bus.sources.get(k).into_iter().flatten().map(|v|v.rate).sum::<f64>();
        let q = (required-local)/points.len() as f64;
        if q <= crate::plan::EPS || q > data().belt_rate(k) + crate::plan::EPS {
            return Err(format!("{k} 的分拣输出与下游需求不匹配"));
        }
        for &pos in points {
            let dir=if rack.shared {rack.board.get(pos).ok_or("分拣出料点缺少输送带")?.d}else{N};
            bus.add(Flow::new(k, q, pos, dir), shift, true);
        }
    }
    let routes = flow::distributed(bus, &mut b, size, &p.links)?;
    p.links.extend(routes);
    if rack.shared && job.floor.get("sort_ports").is_some_and(|v|v==true){
        ports::reorder(&mut b,&mut p.links);
    }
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
    crate::progress::phase(crate::progress::Phase::Place, "分析回收产物");
    let net = Network::new(plan)?;
    let mut local = job.clone();
    local.raw = Some(net.factory.inputs_s.keys().cloned().collect());
    local.recycle_overflow = false;
    crate::progress::stage("匹配生产单元与消费设备");
    if !local.design.contains_key("choices") {
        // Group indices describe the graph after paired faces are chosen.
        // Applying the counts to the sizing probe would resize them twice.
        let mut probe = local.clone();
        probe.design.remove("machine_counts");
        let choices = crate::synthesis::paired_rows(&probe, &net.factory, trial)?;
        local.design.insert("choices".into(), Value::Array(choices));
    }
    let mut graph = crate::synthesis::unfed(&local, &net.factory, trial)?;
    crate::discharge::stage(&mut graph, &local, &net.factory)?;
    crate::progress::stage("分配回收与分拣线路");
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
    let placed=attach(&plant,&mut graph,&local,true)?;
    let Station {sources,..} = station(&plant,trial,lateral,&local)?;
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
    place_family(job,plan,trial,&local,&graph,&mut plant)
}

fn place_family(job:&Job,plan:&Plan,trial:usize,local:&Job,graph:&crate::synthesis::Graph,plant:&mut Plant<'_>)->Answer<Candidate>{
    let fixed = if crate::placement::joint::free(job) || job.floor.contains_key("recovery_overlap") {
        Some(false)
    } else {
        job.floor.get("recovery_lateral").and_then(Value::as_bool).or_else(|| job.floor
            .get("assignment")
            .and_then(|v| v.get("lateral"))
            .and_then(Value::as_bool))
    };
    let compare =
        job.max_interface.is_some() || job.placement == crate::plan::PlacementMode::Adaptive;
    let mut result = loop {
        let mut build = |side| {
            assemble(local, plant, graph.clone(), trial, side).map(|mut c| {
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
    let rail_capacity=super::array::balance(&mut result.b,plant.net.root,job)?;
    if rail_capacity.is_some() {
        result.metrics=report::estimate(&result.b,job,plan,&result.heating);
    }
    let b = &result.b;
    for p in plan.processes.iter().filter(|p| p.machine == "recycler") {
        let machines = b.entities.iter().filter(|e| e.recipe == p.recipe).count();
        let capacity = if p.recipe == plant.net.root.recipe {
            rail_capacity.unwrap_or_else(||plant.feed_capacity(machines))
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
    result.replay = if job.floor.contains_key("assignment")
        || job.floor.contains_key("recovery_supply")
        || job.floor.contains_key("recovery_links")
        || job.floor.contains_key("recovery_contacts")
        || job.floor.contains_key("recovery_storage")
        || job.floor.contains_key("recovery_capacity")
        || job.floor.contains_key("recovery_overlap")
        || job.floor.contains_key("recovery_sort")
        || job.floor.contains_key("recovery_band")
        || job.floor.contains_key("recovery_rows")
        || job.floor.contains_key("recovery_lateral")
        || job.floor.contains_key("recovery_columns")
        || job.floor.contains_key("recovery_reserve")
    {
        crate::search::replay_settings(job, plan, trial, true)?
    } else {
        Value::Null
    };
    Ok(result)
}

#[cfg(not(target_arch = "wasm32"))]
mod study;
#[cfg(not(target_arch = "wasm32"))]
pub use study::sweep;

/// Quantities for the first recovery graph. Routing may select another
/// topology, whose actual production contracts travel with its machines.
pub(crate) fn estimate(job: &Job, plan: &Plan) -> Answer<Value> {
    let job = &*job.for_surface(&plan.surface);
    let estimate = || {
        let trial = job
            .floor
            .get("variant")
            .and_then(Value::as_u64)
            .unwrap_or_default() as usize;
        let detached = crate::placement::joint::free(job);
        let (_, mut graph, plant) = assembly(job, plan, trial, detached)?;
        let mut demand = plant.net.factory.clone();
        if detached {
            plant.expose(&mut graph, &mut demand)?;
        } else {
            plant.processors(&mut graph, &mut demand.inputs_s,Some((job,false)))?;
        }
        let boards =
            std::iter::once(&plant.rack.board)
            .chain(plant.rack.drains.iter().map(|d|&d.board))
            .chain(graph.blocks.iter().map(|b| &b.cell.board));
        let mut report = super::manifest(boards, &plan.recycle_s, false);
        report["variant"] = json!(trial);
        report["rows"] = json!(plant.rows);
        report["pitch"] = json!(plant.pitch);
        Ok(report)
    };
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::dispatch(job, plan, estimate)
        })
    })
}
