//! Post-routing compaction. A trial can release the power grid and lightning
//! protection together. Only commit a fully supplied, covered floor.
use super::*;
use crate::power;
use serde_json::{json, Value};

fn free_grid(b: &Board, rods: bool) -> Option<Board> {
    let mut free = power::without_service_grid(b)?;
    if rods {
        let anchors = free.entities.iter()
            .filter(|e| e.name == "lightning-rod")
            .map(|e| e.pos)
            .collect::<BTreeSet<_>>();
        if free.wires.iter().any(|&[a, _, z, _]| {
            [a, z].iter().any(|&i| anchors.contains(&free.entities[i - 1].pos))
        }) {
            return None;
        }
        free.remove_unwired(&anchors);
    }
    free.open_spans().ok()?;
    Some(free)
}

fn evaluate(job: &Job, plan: &Plan, prev: &Candidate, mut b: Board) -> Option<Candidate> {
    let lo=b.bounds().0;
    if lo!=P::default() {
        let mut aligned=Board::default();
        aligned.append(&b,P::default()-lo).ok()?;
        b=aligned;
    }
    b.check_belt_spans().ok()?;
    crate::pipeline::check(&b, crate::pipeline::LIMIT).ok()?;
    crate::import::check_edges(&b).ok()?;
    let size = b.bounds().1;
    power::extend_lightning(&mut b, size, job, &plan.surface).ok()?;
    let mut metrics = prev.metrics.clone();
    let mut physical = report::estimate(&b, job, plan, &prev.heating);
    metrics.as_object_mut()?.append(physical.as_object_mut()?);
    let old = &prev.metrics;
    if metrics["area"].as_i64() > old["area"].as_i64()
        || metrics["area"].as_i64()? + metrics["routing_tiles"].as_i64()?
            > old["area"].as_i64()? + old["routing_tiles"].as_i64()?
        || metrics["construction_missing"].as_i64() > old["construction_missing"].as_i64()
        || ["direct", "machines", "arms", "beacons", "automatic_transfers", "open_chest_slots"]
            .iter().any(|&key| metrics[key] != old[key])
    {
        return None;
    }
    if metrics["area"] == old["area"] && metrics["routing_tiles"] == old["routing_tiles"]
        && (metrics["route_gap_tiles"].as_i64(),metrics["equipment_gaps"].as_i64(), metrics["manhattan_hull"].as_i64())
            >= (old["route_gap_tiles"].as_i64(),old["equipment_gaps"].as_i64(), old["manhattan_hull"].as_i64())
    {
        return None;
    }
    if old.get("connected_supply").is_some() {
        let fraction = crate::placement::adaptive::supply::coverage(&b, plan)?;
        if fraction + crate::plan::EPS < old["connected_supply"].as_f64()?.min(1.) {
            return None;
        }
        metrics["connected_supply"] = json!(fraction);
    }
    let proposal = Candidate { b, metrics, ..prev.clone() };
    proposal.check_step(prev, job, plan).ok()?;
    (crate::search::select_metrics(job, &[old, &proposal.metrics]).ok()? == Some(1))
        .then_some(proposal)
}

fn slide(job: &Job, plan: &Plan, prev: &Candidate, axis: Axis, radius: i32) -> Option<Candidate> {
    let free = free_grid(&prev.b, data().lightning.contains_key(&plan.surface))?;
    let mut best = None;
    for tracks in [false,true] {
        let Some(layout) = model::change(job, &free, axis, radius, true, tracks) else {continue};
        let (lo,hi)=layout.bounds();
        let aligned=if !data().lightning.contains_key(&plan.surface) {
            let mut placed=Board::default();
            placed.append(&layout,P::default()-lo).ok()?;
            crate::inserters::parallel(&placed,true,hi-lo,job)
                .and_then(|next|power::supply_moves(&next,job,&plan.surface))
        }else{None};
        let Some(b) = aligned.or_else(||power::supply_moves(&layout,job,&plan.surface)) else {continue};
        if let Some(c)=evaluate(job,plan,best.as_ref().unwrap_or(prev),b) {
            best=Some(c);
        }
    }
    best
}

fn repipe(job: &Job, plan: &Plan, prev: &Candidate, free: &Board) -> Option<Candidate> {
    if free.pipes.is_empty() {
        return None;
    }
    let mut bare = free.clone();
    crate::pipeline::disconnect(&mut bare)?;
    let (lo, hi) = free.bounds();
    let mut best = None;
    for axis in [Axis::Y, Axis::X] {
        let mut variants = Vec::new();
        if let Some(moved) = model::translate(job, &bare, axis, 3, true) {
            variants.push(moved);
        }
        if axis == Axis::Y {
            for north in [true, false] {
                if let Some(clipped) = crate::fabric::access::contract_row(&bare, job, north) {
                    variants.push(clipped);
                }
            }
        }
        for v in variants {
            let (a, z) = v.bounds();
            if (z - a).area() > (hi - lo).area() { continue; }
            let Some(b) = super::strips::connect(&v, job, plan) else { continue };
            if let Some(c) = evaluate(job, plan, best.as_ref().unwrap_or(prev), b) {
                best = Some(c);
            }
        }
    }
    best
}

/// Power, construction links and the fluid tree can span different
/// cuts. Release their contacts in the same translation and reconnect
/// before committing any move.
fn release(job: &Job, plan: &Plan, prev: &Candidate, free: &Board) -> Option<Candidate> {
    let mut best = None;
    let mut bare = free.clone();
    let pipes = !bare.pipes.is_empty() && crate::pipeline::disconnect(&mut bare).is_some();
    for reroute in [false, true] {
        if reroute && !pipes { continue; }
        let base = if reroute { &bare } else { free };
        for axis in [Axis::X,Axis::Y] {
            let Some(moved)=model::release(job,base,axis,3) else {continue;};
            let (lo,hi)=moved.bounds();
            let (start,end)=free.bounds();
            if axis.along(hi-lo)>=axis.along(end-start) {continue;}
            let routed=if reroute {
                super::strips::connect(&moved,job,plan)
            }else{
                power::supply_moves(&moved,job,&plan.surface)
            };
            if let Some(b)=routed {
                if let Some(c)=evaluate(job,plan,best.as_ref().unwrap_or(prev),b) {
                    best=Some(c);
                }
            }
        }
    }
    best
}

pub(crate) fn summary(m: &Value) -> Value {
    json!({"width":m["width"],"height":m["height"],"area":m["area"],
        "routing_tiles":m["routing_tiles"],"equipment_gaps":m["equipment_gaps"]})
}

pub(crate) fn polish(job: &Job, plan: &Plan, result: &mut Candidate) {
    if job.platform() || data().heating.contains(&plan.surface)
        || !result.b.heat_clearance.is_empty() || result.b.ports.is_empty()
        || !plan.fluid_void_s.is_empty() || job.joint_compaction == Some(false)
    {
        return;
    }
    let before = summary(&result.metrics);
    let mut edits = Vec::new();
    let mut tested = 0;
    // A shorter path may release a seam on the other axis. A grid
    // replacement can in turn release a belt or pipe crossing.
    loop {
        let initial = edits.len();
        for axis in [Axis::X, Axis::Y] {
            for distance in [3, 1] {
                tested += 1;
                if let Some(next) = slide(job, plan, result, axis, distance) {
                    edits.push(json!({"axis": if axis == Axis::X {"x"} else {"y"},
                        "radius":distance, "size":summary(&next.metrics)}));
                    *result = next;
                    break;
                }
            }
        }
        let mut refined = result.clone();
        super::refine(job, plan, &mut refined);
        tested += 1;
        if let Some(next) = evaluate(job, plan, result, refined.b) {
            edits.push(json!({"paths":summary(&next.metrics)}));
            *result = next;
        }
        if initial != edits.len() { continue; }
        let Some(free) = free_grid(&result.b, data().lightning.contains_key(&plan.surface)) else {
            break;
        };
        for north in [true, false] {
            tested += 1;
            let Some(shifted) = crate::fabric::access::contract_row(&free, job, north) else { continue };
            let Some(wired) = power::supply_moves(&shifted, job, &plan.surface) else { continue };
            if let Some(next) = evaluate(job, plan, result, wired) {
                edits.push(json!({"edge": if north {"north"} else {"south"},
                    "size":summary(&next.metrics)}));
                *result = next;
                break;
            }
        }
        if initial == edits.len() && !free.pipes.is_empty() {
            tested += 1;
            if let Some(next) = repipe(job, plan, result, &free) {
                edits.push(json!({"fluid_paths":summary(&next.metrics)}));
                *result = next;
            }
        }
        if initial == edits.len() && (job.connected() || !free.wires.is_empty()) {
            tested += 1;
            if let Some(next) = release(job, plan, result, &free) {
                edits.push(json!({"service_links":summary(&next.metrics)}));
                *result = next;
            }
        }
        if initial == edits.len() {
            if let Some(next) = super::inlet::solve(job, plan, &free, |layout| {
                tested += 1;
                evaluate(job, plan, result, layout)
            }) {
                edits.push(json!({"inlet":summary(&next.metrics)}));
                *result = next;
            }
        }
        if initial == edits.len() { break; }
    }
    result.metrics["post_optimization"] = json!({
        "before":before,"after":summary(&result.metrics),"trials":tested,"steps":edits
    });
}
