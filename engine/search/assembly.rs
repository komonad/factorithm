//! Topological alternatives are compiled independently of the positions
//! assigned to the incumbent. Only recipe choices survive a netlist change.
use super::{attempt, resolve, Candidate, Job, Plan};
use crate::solver::assembly::{Catalog, Program};
use serde_json::{json, Value};
mod shelves;
mod suppliers;

fn seed(base: &Job, source: Option<&Candidate>, round: usize) -> Job {
    let mut job = source
        .filter(|c| c.replay["design"]["shared"] == true)
        .and_then(|c| resolve(base, &c.replay).ok())
        .unwrap_or_else(|| base.clone());
    for key in ["machine_counts", "assembly", "return_lanes"] {
        job.design.remove(key);
    }
    for key in [
        "crop",
        "assignment",
        "compaction",
        "refit",
        "sequence",
        "rotations",
        "repair",
        "tighten",
        "inlet_faces",
        "row_counts",
        "route_pressure",
        "contact_rows",
        "regions",
        "transverse",
        "contacts",
        "recovery_links",
        "recovery_capacity",
        "recovery_overlap",
        "recovery_faces",
    ] {
        job.floor.remove(key);
    }
    job.allocation.remove("arrival_limit");
    job.allocation.remove("inlet_run");
    job.design.insert("shared".into(), json!(true));
    job.floor.insert("variant".into(), json!(round));
    job
}

/// Lower a compact supplier graph independently of the current shelf plan.
/// The service model still checks every hand at the full material rate.
fn independent(base:&Job,proposal:&Job,programs:&[Program],round:usize)->Job{
    let mut branch=proposal.clone();
    for (k,v) in [
        ("reserve",json!(0.)),
        ("facing_suppliers",json!(true)),
        ("dense",json!(true)),
        ("independent_feeds",json!(true)),
    ] {branch.design.insert(k.into(),v);}
    // Group raw material after placing the consuming rows. The inlet policy
    // still limits each material to the requested number of external belts.
    branch.floor.insert("spatial_inputs".into(),json!(true));
    if base.constraints.get("minimum_input_belts")==Some(&Value::Bool(true)) {
        branch.floor.insert("residual".into(),json!("optimize_all"));
    }
    branch.floor.insert("packing".into(),json!("dense_front"));
    branch.floor.insert("variant".into(),json!(round));
    branch.design.insert("assembly".into(),json!(programs));
    branch
}

/// The supplier variant changes with the trial. Cycle the two incoming
/// lane orders independently on each side of the discharge belt.
fn orientations(program:&Program,round:usize)->[Program;2]{
    [false,true].map(|reverse|{
        let mut option=program.clone();
        option.side^=reverse;
        option.lanes^=(round/2+2*usize::from(option.side))%4;
        if reverse && round.is_multiple_of(2){option.pattern=Some(round+1);}
        option
    })
}

fn choices(space: &Catalog, round: usize, count: usize) -> Vec<Program> {
    let n = if space.len()>0 {space.len()} else {space.options()};
    if n == 0 {
        return Vec::new();
    }
    let mut programs = Vec::new();
    for i in 0..count {
        let turn = round + i;
        let (family, epoch) = if count==1 {
            (round%n,round/n)
        }else if i == 0 {
            (0, 2 * (round / n) + round % 2)
        } else {
            (turn % n, turn / n)
        };
        let choice = space.choice(family, epoch);
        if programs.iter().all(|old: &Program| {
            old.rows != choice.rows
                || old.side != choice.side
                || old.offset != choice.offset
                || old.phase != choice.phase
                || old.pattern != choice.pattern
                || old.lanes != choice.lanes
                || old.faces != choice.faces
        }) {
            programs.push(choice);
        }
    }
    programs
}

pub(super) fn explore(
    job: &Job,
    plan: &Plan,
    round: usize,
    source: Option<&Candidate>,
) -> Option<(Value, Vec<Candidate>)> {
    if !super::population::active(job)
        || job.recycle_overflow
        || job.platform()
        || plan.outputs_s.is_empty()
        || !plan.recycle_s.is_empty()
    {
        return None;
    }
    let budget = job.joint_search_steps.unwrap_or(2);
    if budget == 0 {
        return None;
    }
    let mut space = job
        .inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(job, plan, || Ok(Catalog::new(plan)))
            })
        })
        .ok()?;
    let enumerated=space.len();
    space.fit(job);
    if space.options() == 0 {
        return None;
    }
    let mut observations = vec![];
    let mut ready = vec![];
    for (index, program) in choices(&space, round, budget.min(space.len() + 1))
        .into_iter()
        .enumerate()
    {
        let mut cfg = seed(job, source, round);
        cfg.design.insert("assembly".into(), json!([program]));
        let mut row = json!({"program":program});
        let inherited=shelves::schedule(&cfg,plan,round,index,budget,&mut row);
        match inherited.and_then(|choice|attempt(&choice,plan,0)) {
            Ok(v) => {
                row["area"] = v.metrics["area"].clone();
                row["routes"] = v.metrics["routing_tiles"].clone();
                ready.push(v);
            }
            Err(e) => row["error"] = json!(e),
        }
        if index == 0
            && !job.beacons
            && !plan
                .processes
                .iter()
                .any(|op| op.inputs.keys().any(|k| crate::catalog::data().is_fluid(k)))
        {
            let bound=source.and_then(|s|s.metrics["area"].as_i64()).unwrap_or(crate::fabric::GRID_TILES);
            let mut branches=Vec::new();
            let budget=job.joint_search_steps.unwrap_or(6);
            // A different incumbent may carry production and floor decisions
            // unrelated to these endpoints. Sample the native supplier graph
            // in both orientations before inheriting any of those decisions.
            let neutral=seed(job,None,round);
            let options=orientations(&program,round);
            for option in &options {
                branches.push(independent(job,&neutral,std::slice::from_ref(option),round));
            }
            if budget>1 {
                let extra=suppliers::branches(plan,&branches,round);
                row["supplier_contacts"]=json!(extra.len());
                branches.extend(extra);
            }
            if budget>2 {
                let mut alternate=space.sample(job.seed,round);
                for (index,p) in alternate.iter_mut().enumerate() {
                    p.pattern=Some(round.wrapping_add(index));
                    p.lanes^=(round+index)%4;
                }
                if round%3==2 {
                    let upstream=job.inserters.scope(||job.quality.build(job.modules,||
                        crate::inserters::dispatch(job,plan,||Ok(Catalog::suppliers(plan,&alternate)))));
                    if let Ok(mut sub)=upstream {
                        sub.fit(job);
                        if sub.options()>0 {
                            let index=(round/3)%sub.options();
                            alternate.push(sub.choice(index,round/3));
                        }
                    }
                }
                if !alternate.is_empty(){
                    branches.push(independent(job,&cfg,&alternate,round));
                }
                let parity=(round/2)%2;
                let inherited=independent(job,&cfg,std::slice::from_ref(&options[parity]),round);
                let original=&branches[parity];
                if (inherited.design!=original.design || inherited.floor!=original.floor ||
                    inherited.allocation!=original.allocation || inherited.seed!=original.seed) && budget>3 {
                    branches.push(inherited);
                }
            }
            match super::reopen::redistribute(job,plan,branches,round,bound,budget) {
                Ok((trace,all)) => {row["independent"]=trace;ready.extend(all);}
                Err(reason)=>row["independent"]=json!({"error":reason}),
            }
        }
        observations.push(row);
    }
    Some((
        json!({"families":space.len(),"options":space.options(),"enumerated":enumerated,"attempted":observations.len(),
        "routed":ready.len(),"witnesses":observations}),
        ready,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_supplier_orientations_see_every_pair_of_lane_orders(){
        let mut seen=std::collections::BTreeSet::new();
        for round in 0..8 {
            let mut seed = Program::default();
            seed.side = round % 2 == 1;
            for p in orientations(&seed,round) {
                seen.insert((round%2,p.side,p.lanes));
            }
        }
        assert_eq!(seen.len(),16);
    }
}
