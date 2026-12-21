//! A placement snapshot retains the incidence graph, the actual pin coordinates
//! and the beacon constraints before negotiated routing changes the open pads.
use super::{strips, topology::Origin, Answer, Graph, Job, Outline, Plan, Settings, Topology, P};
use crate::{board::Flow, plan, search, synthesis};
use serde_json::{json, Value};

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
    let mut t = Topology::new(&g)?;
    t.shelves.clone_from(&frame.order);
    let (size, offsets) = frame.positions(&t, job, plan, &f)?;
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
    match super::mount(job, plan, &mut g, trial, &frame) {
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
            model["coverage"] = crate::towers::quote(job, plan, trial, &g, &p);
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

pub fn floor_model(input: &str) -> Answer<String> {
    let job = Job::parse(input)?;
    let plan = plan::for_layout(&job)?;
    let trial = job
        .floor
        .get("variant")
        .and_then(Value::as_u64)
        .ok_or("需要完整的排布回放")? as usize;
    let job = &*job.for_surface(&plan.surface);
    let demand = search::design_plan(job, &plan);
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            crate::inserters::supply(&plan, || {
                let g = synthesis::lower(job, &demand, trial)?;
                Ok(snapshot(job, &demand, g, trial)?.to_string())
            })
        })
    })
}
