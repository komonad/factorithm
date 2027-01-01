//! Reserve actual port approaches and beacon pads while combining blocks.
use super::*;
mod tiers;
use crate::board::P;
use crate::placement::{
    self,
    joint::{independent, Assignment},
};

pub(super) fn candidates(
    base: &Job,
    plan: &Plan,
    g: &Graph,
    count: usize,
    trial: usize,
    steps: usize,
) -> Answer<Vec<Job>> {
    let framed = g.blocks.iter().any(|u| u.details.get("rail").is_some());
    if !(2..=if framed { 32 } else { 8 }).contains(&count)
        || !plan.outputs_s.is_empty()
        || steps == 0
    {
        return Ok(Vec::new());
    }
    let floor = independent(g, plan)?;
    let mut ranked = Vec::new();
    let offers = if framed {
        tiers::layouts(g, &floor, trial)?
    } else {
        floor.interlock(base, trial)
    };
    for proposal in offers {
        let mut job = base.clone();
        job.floor.insert("variant".into(), json!(trial));
        job.floor.insert(
            "assignment".into(),
            json!(Assignment::encode(P::default(), &proposal)),
        );
        let mut production = g.clone();
        let Ok(p) = placement::layout(&job, plan, &mut production, trial) else {
            continue;
        };
        let cover = crate::towers::estimated_coverage(&job, plan, trial, &production, &p);
        if cover < 0.985 {
            continue;
        }
        let mut wire = 0;
        for l in &p.links {
            wire += super::super::ports::estimate(l.from, l.to);
        }
        let cost = (p.size.0 - 2) * p.size.1 + 2 * wire;
        ranked.push((cost, job));
    }
    ranked.sort_by_key(|v| v.0);
    Ok(ranked.into_iter().take(steps.min(3)).map(|v| v.1).collect())
}
