//! A placement snapshot retains the incidence graph, the actual pin coordinates
//! and the beacon constraints before negotiated routing changes the open pads.
use super::{strips, topology::Origin, Answer, Graph, Job, Outline, Plan, Settings, Topology, P};
use crate::{board::Flow, plan, search, synthesis};
use serde_json::{json, Value};
mod compose;
mod outlets;
pub use compose::compose;
pub use outlets::outlets;

fn intake(p: &super::Placement) -> Value {
    let mut items = std::collections::BTreeMap::<&str, Vec<f64>>::new();
    for (pos, name, out) in &p.b.ports {
        if !out {
            if let Some(&flow) = p.b.feeder_load.get(pos) {
                items.entry(name).or_default().push(flow / 240.);
            }
        }
    }
    json!(items)
}

fn xy(p: P) -> [i32; 2] {
    [p.0, p.1]
}
fn pins(edges: &[Flow]) -> Vec<Value> {
    edges
        .iter()
        .map(|e| json!([e.name, e.rate, e.pin.p.0, e.pin.p.1, e.pin.d]))
        .collect()
}
fn block(b: &synthesis::Block, job: &Job, plan: &Plan) -> Value {
    let c = &b.cell;
    let core = strips::core(b);
    let fields=c.services.iter().map(|s| {
        let op=&plan.processes[s.step];
        let curve=(0..=job.rules().beacon.profile.len()).map(|k|op.capacity(k)).collect::<Vec<_>>();
        json!({"recipe":op.recipe,"need":s.required,"sites":s.centers.iter().copied().map(xy).collect::<Vec<_>>(),"rates":curve})
    }).collect::<Vec<_>>();
    let mut m = json!({});
    crate::report::physical::transport(&c.board, &mut m);
    let mut value = json!({
        "kind":b.kind,"item":b.details.get("item"),"count":c.count,
        "core":[core.left,core.top,core.width,core.height],
        "in":pins(&c.inputs),"out":pins(&c.outputs),
        "work":fields,
        "machines":c.board.entities.iter().filter(|e|!e.recipe.is_empty()||job.rules().machines.contains_key(&e.name)).map(|e|json!([e.pos.0,e.pos.1,e.size.0,e.size.1,e.recipe])).collect::<Vec<_>>(),
        "arms":c.board.entities.iter().filter(|e|e.name.ends_with("inserter")).map(|e|json!([e.pos.0,e.pos.1,e.d])).collect::<Vec<_>>(),
        "occupied":c.board.occ.keys().copied().map(xy).collect::<Vec<_>>(),
        "reserved":c.board.reserved.iter().copied().map(xy).collect::<Vec<_>>(),
        "fluids":c.board.terminals.iter().map(|(k,v)|(k,v.iter().copied().map(xy).collect::<Vec<_>>())).collect::<std::collections::BTreeMap<_,_>>(),
        "transport":m["logistics_tiles"]
    });
    if c.count > 0 {
        let costs = crate::report::body(&c.board, &job.build_prices, false);
        value["cost"] = costs["cost_index"].clone();
    }
    value
}

fn snapshot(job: &Job, plan: &Plan, mut g: Graph, trial: usize) -> Answer<Value> {
    let original = g.clone();
    crate::discharge::stage(&mut g, job, plan)?;
    super::adaptive::apply(job, &mut g)?;
    let frame = Outline::prepare(job, plan, &mut g, trial)?;
    let f = Settings::new(job, plan, &g, trial)?;
    let mut mounted = g.clone();
    let (size, offsets) = frame.arrange(job, plan, &mut g, &f)?;
    let t = Topology::new(&g)?;
    let mut blocks = Vec::new();
    for (i, b) in g.blocks.iter().enumerate() {
        let mut row = block(b, job, plan);
        row["at"] = json!(xy(offsets[i]));
        if let Some(old) = original.blocks.get(i) {
            let mut options = Vec::new();
            for n in [old.cell.count.saturating_sub(1), old.cell.count + 1] {
                if let Some(new) = synthesis::resized(job, plan, trial, old, n) {
                    options.push(block(&new, job, plan));
                }
            }
            if !options.is_empty() {
                row["resize"] = json!(options);
            }
        }
        blocks.push(row);
    }
    let paths = t
        .paths
        .iter()
        .map(|e| {
            let a = match e.start {
                Origin::Local(a) => json!([a.owner, a.port]),
                Origin::External(_) => Value::Null,
            };
            let z = e.end;
            json!([a, [z.owner, z.port], e.weight, e.share])
        })
        .collect::<Vec<_>>();
    let mut model =
        json!({"size":xy(size),"order":frame.order,"goals":t.goals,"blocks":blocks,"paths":paths});
    let layout = if super::joint::free(job) {
        super::layout(job, plan, &mut mounted, trial)
    }else{
        super::mount(job, plan, &mut mounted, trial, &frame)
    };
    match layout {
        Ok(p) => {
            // Rebuilding the supply network may renumber non-production
            // nodes. The original shelf indices belong to the block table.
            model["terminals"] = json!(p
                .b
                .terminals
                .iter()
                .map(|(k, v)| (k, v.iter().copied().map(xy).collect::<Vec<_>>()))
                .collect::<std::collections::BTreeMap<_, _>>());
            model["placed_size"] = json!(xy(p.size));
            model["movable"] = json!(crate::fabric::hand_pools(&p.b).into_iter().map(|(used,slots)|[
                used.into_iter().map(xy).collect::<Vec<_>>(),
                slots.into_iter().map(xy).collect::<Vec<_>>()
            ]).collect::<Vec<_>>());
            if super::joint::free(job) {
                model["layout"]=crate::report::preview(&p.b);
            }
            model["intake"] = intake(&p);
            model["reserve"] = json!(super::contention::reserve(&mounted));
            model["coverage"] = crate::towers::quote(job, plan, trial, &mounted, &p);
            model["links"] = json!(p
                .links
                .iter()
                .map(|l| json!([l.item, l.rate, xy(l.from.p), xy(l.to.p)]))
                .collect::<Vec<_>>());
            model["wire"] = json!(p
                .links
                .iter()
                .map(|l| (l.from.p.distance(l.to.p) - 1).max(0))
                .sum::<i32>());
        }
        Err(e) => model["mount_error"] = json!(e),
    }
    Ok(model)
}

fn quote(
    job: &Job,
    demand: &Plan,
    trial: usize,
    graph: &Graph,
    placement: &super::Placement,
) -> Value {
    let p = placement;
    let mut m = json!({});
    crate::report::physical::transport(&p.b, &mut m);
    let internal = m["belt_tiles"].as_u64().unwrap_or_default();
    let mut by_item = std::collections::BTreeMap::new();
    let mut blocked = 0;
    for l in &p.links {
        let a = l.from.next();
        let z = l.to.before();
        if a != l.to.p && (p.b.occ.contains_key(&a) || p.b.occ.contains_key(&z)) {
            blocked += 1;
        }
        let distance = (l.from.p.distance(l.to.p) - 1).max(0) as u64;
        *by_item.entry(&l.item).or_insert(0u64) += distance;
    }
    let wire = by_item.values().sum::<u64>();
    let coverage = crate::towers::estimated_coverage(job, demand, trial, graph, p);
    json!({
        "wire":wire, "internal":internal, "length":wire+internal,
        "equipment":crate::synthesis::Estimate::from_graph(graph),
        "size":xy(p.size), "links":p.links.len(),"blocked":blocked,
        "coverage":coverage, "by_item":by_item,
        "reserve": super::contention::reserve(graph), "intake":intake(p)
    })
}

pub fn floor_model(input: &str) -> Answer<String> {
    inspect(input, Detail::Snapshot)
}

pub fn direct_cells(input:&str)->Answer<String>{
    let job=Job::parse(input)?;
    let plan=plan::for_layout(&job)?;
    let job=&*job.for_surface(&plan.surface);
    let trial=job.floor.get("variant").and_then(Value::as_u64).unwrap_or_default() as usize;
    let demand=search::design_plan(job,&plan);
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::supply(&plan,||{
        let graph=synthesis::lower(job,&demand,trial)?;
        let candidates=synthesis::bank_sets(job,&demand,trial)?;
        Ok(json!({"baseline":synthesis::Estimate::from_graph(&graph),"candidates":candidates}).to_string())
    })))
}

pub fn floor_banks(input:&str)->Answer<String>{
    inspect(input,Detail::Banks)
}

pub fn floor_permutations(input:&str)->Answer<String>{
    inspect(input,Detail::Permutations)
}

/// Short quotes share the full model's mount step and omit board snapshots.
pub fn floor_quote(input: &str) -> Answer<String> {
    inspect(input, Detail::Quote)
}

/// A probe includes contention after the same negotiation budget as the
/// production block search. It cannot certify a completed route.
pub fn floor_probe(input: &str) -> Answer<String> {
    inspect(input, Detail::Probe)
}

pub fn floor_screen(input: &str) -> Answer<String> {
    inspect(input, Detail::Screen)
}

#[derive(Clone, Copy)]
enum Detail {
    Snapshot,
    Banks,
    Permutations,
    Quote,
    Probe,
    Screen,
}

fn inspect(input: &str, detail: Detail) -> Answer<String> {
    let job = Job::parse(input)?;
    let plan = plan::for_layout(&job)?;
    let variant = job.floor.get("variant").and_then(Value::as_u64);
    let job = &*job.for_surface(&plan.surface);
    let demand = if plan.nodes.is_empty() {search::design_plan(job,&plan)} else {plan.clone()};
    let evaluate =
        |settings: &Job, demand:&Plan, trial: usize, g: &Graph, p: &super::Placement| -> Answer<Value> {
            let mut value = quote(settings, demand, trial, g, p);
            if matches!(detail,Detail::Screen) && value["blocked"]==0 {
                let model=crate::towers::project(settings,demand,trial,g,p)?;
                let routes=model.routes;
                let cover=model.cover;
                value["coverage"]=json!(model.initial);
                value["served"]=json!(cover.minimum);
                value["weak"]=json!(cover.weak.iter().copied().map(xy).collect::<Vec<_>>());
                value["lost"]=json!(model.lost.iter().copied().map(xy).collect::<Vec<_>>());
                value["conflicts"]=json!(routes.hot.len());
                value["hot"]=json!(routes.hot.iter().copied().map(xy).collect::<Vec<_>>());
                value["projected"]=json!(crate::report::hull::projected(&p.b,p.size,&routes.occupied,&cover.pads));
                value["routes"]=json!(routes.belts.iter().map(|r|r[0]).sum::<usize>()+routes.pipe_tiles+value["internal"].as_u64().unwrap_or_default() as usize);
            }
            if matches!(detail, Detail::Probe) {
                let seed = settings.floor.get("seed").and_then(Value::as_u64)
                    .unwrap_or(settings.seed.into()) as u32;
                let sample=crate::fabric::survey(&p.b,p.size,&p.links,seed,settings,
                    &mut crate::fabric::Conflict::default())?;
                value["conflicts"]=json!(sample.hot.len());
                value["routes"]=json!(sample.belts.iter().map(|r|r[0]).sum::<usize>() + sample.pipe_tiles
                    + value["internal"].as_u64().unwrap_or_default() as usize);
                value["initially_blocked"]=value["blocked"].take();
                value["blocked"]=json!(0);
            }
            Ok(value)
        };
    let run = || -> Answer<String> {
        if job.recycle_overflow {
            let trial=variant.unwrap_or_default() as usize;
            let lateral=job.floor.get("assignment").and_then(|a|a["lateral"].as_bool()).unwrap_or(false);
            let (factory,graph,p,shift)=crate::salvage::decision_probe(job,&plan,trial,lateral)?;
            let mut value=evaluate(job,&factory,trial,&graph,&p)?;
            value["shift"]=json!(xy(shift));
            if matches!(detail,Detail::Snapshot) {
                value["layout"]=crate::report::preview(&p.b);
                value["links"]=json!(p.links.iter().map(|l|json!([l.item,l.rate,xy(l.from.p),xy(l.to.p)])).collect::<Vec<_>>());
                value["pads"]=crate::towers::quote(job,&factory,trial,&graph,&p);
            }
            return Ok(value.to_string())
        }
        if variant.is_none() && super::explore::large(job, &demand) {
            let (settings, g, p) = super::explore::draft(job, &demand, 0)?;
            let mut value = evaluate(&settings, &demand,0, &g, &p)?;
            value["replay"] = search::replay_settings(&settings, &plan, 0, true)?;
            return Ok(value.to_string());
        }
        let trial = variant.ok_or("需要完整的排布回放或大型生产任务")? as usize;
        let mut g = synthesis::lower(job, &demand, trial)?;
        if matches!(detail, Detail::Snapshot) {
            return Ok(snapshot(job, &demand, g, trial)?.to_string());
        }
        crate::discharge::stage(&mut g, job, &demand)?;
        super::adaptive::apply(job, &mut g)?;
        if matches!(detail,Detail::Banks) {
            let model=super::joint::matched(job,&demand,g.clone(),trial)?;
            let options=super::adaptive::grouped(job,&g,&model,0,36);
            let offers=options.iter().filter_map(|p|{
                Some((super::joint::Assignment::translated(job,model.size,p).ok()?,p.cost,p.changes.len()))
            }).collect::<Vec<_>>();
            return Ok(json!({"proposals":offers}).to_string())
        }
        if matches!(detail,Detail::Permutations){
            let model=super::joint::matched(job,&demand,g.clone(),trial)?;
            let mut pads=super::joint::Assignment::incumbent(job).map(|p|p.pads).unwrap_or_default();
            if job.beacons && pads.is_empty() {
                let mounted=super::layout(job,&demand,&mut g,trial)?;
                pads=crate::towers::coverage(job,&demand,trial,&g,&mounted).pads;
            }
            let offers=super::joint::Assignment::permutations(job,&model,&pads,0);
            return Ok(json!({"proposals":offers}).to_string())
        }
        let p = super::layout(job, &demand, &mut g, trial)?;
        Ok(evaluate(job, &demand, trial, &g, &p)?.to_string())
    };
    job.inserters.scope(|| {
        job.quality
            .build(job.modules, || if job.recycle_overflow{
                crate::inserters::dispatch(job,&plan,run)
            }else{crate::inserters::supply(&plan,run)})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_links_follow_the_exported_cell_ports() -> Answer<()> {
        let mut config: Value =
            serde_json::from_str(include_str!("../../examples/green-circuits.json")).unwrap();
        config["design"] = json!({"shared":true,"return_lanes":1,
            "choices":[["electronic-circuit","contact","copper-cable"]]});
        config["floor"] = json!({"crop":[0,0,0,0],"variant":1});
        let model: Value = serde_json::from_str(&floor_model(&config.to_string())?).unwrap();
        let links = model["links"].as_array().unwrap();
        let row = model["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["count"].as_u64().is_some_and(|n| n > 0))
            .unwrap();
        for (key, end) in [("in", 3usize), ("out", 2)] {
            for flow in row[key].as_array().unwrap() {
                let p = [0, 1].map(|axis| {
                    row["at"][axis].as_i64().unwrap() + flow[axis + 2].as_i64().unwrap()
                });
                assert!(links.iter().any(|l| l[0] == flow[0] && l[end] == json!(p)));
            }
        }
        Ok(())
    }
}
