//! Inspect the finite domains and the first physical probes without
//! routing every candidate to completion.
use super::*;

fn xy(p: P) -> [i32; 2] {
    [p.0, p.1]
}

fn sample(model: &Problem, p: &Proposal) -> Answer<Value> {
    let job = model.assignment(p);
    let (demand, graph, m, offset) = model.mount(&job)?;
    let links = m
        .links
        .iter()
        .map(|l| json!([l.item, xy(l.from.p), l.from.d, xy(l.to.p), l.to.d]))
        .collect::<Vec<_>>();
    let mut conflict = fabric::Conflict::default();
    let routes = match fabric::probe(&m.b, m.size, &m.links, job.seed, &job, &mut conflict) {
        Ok(r) => {
            json!({"hot":r.hot.into_iter().map(xy).collect::<Vec<_>>(),"belts":r.belts,"pipes":r.pipe_tiles})
        }
        Err(reason) => json!({"error":reason}),
    };
    let coverage = if job.beacons {
        crate::towers::quote(&job, &demand, model.variant, &graph, &m)
    } else {
        Value::Null
    };
    Ok(
        json!({"size":xy(m.size),"shift":xy(offset),"cost":p.cost,"links":links,
        "routes":routes,"coverage":coverage,"assignment":job.floor["assignment"],
        "layout":crate::report::preview(&m.b)}),
    )
}

pub fn survey(request: &str) -> Answer<String> {
    let req: Value = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let job = Job::parse(&req["job"].to_string())?;
    let plan = crate::plan::for_layout(&job)?;
    let round = req["trial"]
        .as_u64()
        .unwrap_or_default()
        .min(u32::MAX as u64) as usize;
    let count = req["count"].as_u64().unwrap_or(4).min(128) as usize;
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(&job,&plan,||{
        let model=problem(&job,&plan,round,None)?;
        let mut stats=Stats::default();
        let f=&model.floor;
        let choices=if f.size==P::default(){f.pack(&job,round,&mut stats)}else{f.propose(&job,round,&[],&mut stats)};
        let units=f.units.iter().map(|u|{
            let s=&u.shapes[0];
            json!({"id":u.id,"size":xy(s.size),"at":xy(u.at),"poses":u.shapes.len(),
                "body":s.body.len(),"ports":s.inputs.len()+s.outputs.len(),"pipes":s.pipes.len(),
                "requirements":s.beacon_load.iter().map(|&(p,w,n)|(xy(p),w,n)).collect::<Vec<_>>()})
        }).collect::<Vec<_>>();
        let views=choices.iter().take(count).map(|p|sample(&model,p).unwrap_or_else(|reason|json!({"error":reason}))).collect::<Vec<_>>();
        Ok(json!({"original":xy(f.size),"units":units,"proposals":choices.len(),"samples":views}).to_string())
    })))
}
