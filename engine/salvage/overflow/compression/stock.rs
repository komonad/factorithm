//! Size the shared inventory from the residual material balance. A face
//! provides a finite number of pickup positions. Both directions of a
//! closed process consume machine time, but only net draws cross the face.

use super::{economy::seconds, Job, Loop, Rates, BULK, EPS, RECYCLER};
use crate::catalog::Map;
use crate::inserters::{hand_capacity, throughput};
use crate::plan::{Answer, SurplusStrategy};
use crate::salvage::{Dispatch, Role};
use std::sync::Arc;

mod groups;
mod boundary;
pub(crate) use boundary::{face,Contract};
pub(crate) use groups::{Group, Port};

#[derive(Clone)]
pub(crate) struct Form {
    pub machine: String,
    pub recipe: String,
    pub speed: usize,
    pub contract: Dispatch,
}

impl Form {
    pub fn dispatch(&self) -> Arc<Role> {
        Arc::new(Role::Assembly(self.contract.clone()))
    }
}

pub(crate) struct Program {
    pub forms: Vec<Form>,
    pub groups: Vec<Group>,
    pub guards: Map<usize>,
    pub reverse_slots: usize,
}

#[derive(Clone)]
struct OptionSet {
    form: Form,
    cycle: f64,
    gross: f64,
    gain: f64,
}

fn service(job: &Job, item: &str) -> Option<f64> {
    let mut steps = [Rates::new(), Rates::new()];
    super::super::expand(job, item, [1., 0.], &mut Vec::new(), &mut steps).ok()?;
    let mut cost = 0.;
    for (i, stage) in steps.into_iter().enumerate() {
        for (k, q) in stage {
            let recipe = format!("{k}-recycling");
            let craft = seconds(job, &recipe, RECYCLER, 3);
            let transfer = if i == 0 {
                1. / throughput(BULK, "direct")
            } else {
                0.
            };
            cost += q * (craft + transfer);
        }
    }
    let storage = job.rules().cargo.get(item)?.weight / job.rules().rocket.weight as f64;
    Some(cost + throughput(BULK, "direct") / hand_capacity(BULK) as f64 * storage)
}

fn alternatives(job: &Job, q: &Rates) -> Vec<OptionSet> {
    if job.surplus_strategy == SurplusStrategy::Direct {
        return vec![];
    }
    let unit = q.keys().map(|k| (k.clone(), 1.)).collect::<Rates>();
    let deltas = unit
        .keys()
        .filter_map(|k| Some((k.clone(), service(job, k)?)))
        .collect::<Rates>();
    Loop::candidates(&unit, job, true)
        .into_iter()
        .filter_map(|op| {
            if op.returns_to_belt() {
                return None;
            }
            let runs = op.runs;
            let factor = op.product_s / runs;
            let norm = |x: Rates| x.into_iter().map(|(k, v)| (k, v / runs)).collect::<Rates>();
            let fresh = norm(op.fresh);
            let returned = norm(op.returned);
            if fresh.keys().any(|k| !deltas.contains_key(k)) {
                return None;
            }
            let hand = hand_capacity(BULK) as f64;
            let gross = job.rules().recipes[&op.recipe]
                .inputs
                .iter()
                .map(|(_, n)| (n / hand).ceil() * hand)
                .sum::<f64>();
            let period = seconds(job, &op.recipe, &op.machine, 2);
            let cycle = factor * seconds(job, &op.reverse, RECYCLER, 2);
            let gain = fresh.iter().map(|(k, v)| v * deltas[k]).sum::<f64>() - cycle;
            let speed = job
                .speed_override(&op.recipe)
                .unwrap_or(job.rules().machines[&op.machine].slots);
            if speed > job.rules().machines[&op.machine].slots || gain <= EPS {
                return None;
            }
            let contract = Dispatch {
                runs_s: 1.,
                fresh_s: fresh,
                returned_s: returned,
                product: op.output,
                product_s: factor,
                recycling: op.reverse,
                to_mixed_belt: false,
                capacity_s: period.recip(),
            };
            Some(OptionSet {
                form: Form {
                    machine: op.machine,
                    recipe: op.recipe,
                    speed,
                    contract,
                },
                cycle,
                gross,
                gain,
            })
        })
        .collect()
}

fn fit(job: &Job, q: &Rates, ops: &[&OptionSet]) -> Option<(f64, Vec<Form>)> {
    let cap = throughput(BULK, "direct");
    let margin = job.utilization.min(0.8);
    let mut rows = Vec::new();
    for (k, &available) in q {
        let terms = ops
            .iter()
            .map(|op| op.form.contract.fresh_s.get(k).copied().unwrap_or_default())
            .collect::<Vec<_>>();
        if terms.iter().any(|&x| x > EPS) {
            rows.push((terms, available));
        }
    }
    let mut limits = Vec::new();
    for (j, op) in ops.iter().enumerate() {
        let mut one = vec![0.; ops.len()];
        one[j] = 1.;
        let speed = op
            .form
            .contract
            .capacity_s
            .min(cap * (3 - j) as f64 / op.gross);
        limits.push(speed);
        rows.push((one, speed * margin));
    }
    rows.push((ops.iter().map(|op| op.cycle).collect(), margin));
    let objective = ops.iter().map(|op| -op.gain).collect::<Vec<_>>();
    let values = crate::linear::minimum(&objective, rows).ok()?;
    if values.iter().any(|&q| q <= EPS) {
        return None;
    }
    let mut gain = 0.;
    let mut forms = Vec::new();
    for ((op, rate), limit) in ops.iter().zip(values).zip(limits) {
        gain += op.gain * rate;
        let mut form = op.form.clone();
        let c = &mut form.contract;
        c.runs_s = rate;
        c.product_s *= rate;
        c.capacity_s = limit;
        for v in c.fresh_s.values_mut().chain(c.returned_s.values_mut()) {
            *v *= rate;
        }
        forms.push(form);
    }
    Some((gain, forms))
}

// Consumer inventories identify supply already accepted by a recipe.
// No stock needs to wait inside the dispatch silo for this signal.
fn guards(job: &Job, forms: &[Form]) -> Map<usize> {
    let mut batch = Map::<usize>::new();
    for f in forms {
        for (k, n) in &job.rules().recipes[&f.recipe].inputs {
            *batch.entry(k.clone()).or_default() += n.ceil() as usize;
        }
    }
    batch
}

/// Enumerate whole equipment sets before routing. A shared reverse
/// machine has one time budget, regardless of how many arms feed it.
pub(crate) fn plan(job: &Job, peak: &Rates, steady: &Rates) -> Answer<Program> {
    let ops = alternatives(job, steady);
    let mut choices = vec![(0., vec![])];
    for (i, a) in ops.iter().enumerate() {
        choices.extend(fit(job, steady, &[a]));
        for (j, b) in ops.iter().enumerate() {
            if i == j {
                continue;
            }
            choices.extend(fit(job, steady, &[a, b]));
        }
    }
    choices.sort_by(|a, b| (b.0 - b.1.len() as f64).total_cmp(&(a.0 - a.1.len() as f64)));
    let mut best = None;
    let mut seen = std::collections::BTreeSet::new();
    for (gain, forms) in choices {
        let mut signature = forms.iter().map(|f|(f.recipe.clone(),f.machine.clone())).collect::<Vec<_>>();
        signature.sort();

        if seen.contains(&signature) {
            continue;
        }
        let mut rem = peak.clone();
        for f in &forms {
            for (k, &v) in &f.contract.fresh_s {
                *rem.get_mut(k).ok_or("组装机缺少库存来源")? -= v;
            }
        }
        let guards = guards(job, &forms);
        let Some((groups, pressure)) = groups::allocate(job, &rem, &guards) else {
            continue;
        };
        seen.insert(signature);
        let machines = groups.len()*3+forms.len()+usize::from(!forms.is_empty())+2*groups.iter().filter(|g|g.separate.is_some()).count();
        let fill = forms
            .iter()
            .map(|f| f.contract.runs_s / f.contract.capacity_s)
            .fold(0., f64::max);
        // A pickup can service only one item per swing. Price the time
        // spent clearing a late batch relative to the available mass per
        // independently scheduled return intake.
        let active=groups.iter().map(|g|g.arms).sum::<usize>();
        let mass=rem.iter().map(|(k,q)|job.rules().cargo.get(k).map_or(0.,|v|v.weight*q)).sum::<f64>();
        let exposure=mass*active as f64/job.rules().rocket.weight as f64;
        let cost=machines as f64+pressure-gain+fill+exposure;
        let score=((cost*1000.).round()as i64,machines);
        #[cfg(not(target_arch="wasm32"))]
        if std::env::var_os("FBG_STAGE_TRACE").is_some(){
            eprintln!("stock {:?} {machines} devices {pressure:.2} work {gain:.2} saved {cost:.2} cost",
                forms.iter().map(|f|(&f.recipe,f.contract.runs_s)).collect::<Vec<_>>());
        }
        let slots = forms
            .iter()
            .map(|form| {
                job.speed_override(&form.contract.recycling)
                    .unwrap_or(job.rules().machines[RECYCLER].slots)
            })
            .max()
            .unwrap_or(0);
        if forms.iter().any(|f| {
            job.speed_override(&f.contract.recycling)
                .is_some_and(|n| n != slots)
        }) {
            continue;
        }
        if best.as_ref().is_none_or(|(s, _)| score < *s) {
            best = Some((
                score,
                Program {
                    forms,
                    groups,
                    guards,
                    reverse_slots: slots,
                },
            ));
        }
    }
    best.map(|(_, p)| p)
        .ok_or("余料处理超出共用库存的取料能力".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_station_accounts_for_the_net_consumption_of_all_assemblers() -> Answer<()> {
        let job=Job::parse(&json!({"surface":"fulgora","raw":["scrap","heavy-oil"],"planner":"auto",
            "expected":true,"byproducts":true,"recycle_overflow":true,"objective":"inputs",
            "quality":{"machines":"legendary","modules":"legendary","inserters":"legendary","beacons":"legendary"},
            "levels":{"scrap-recycling":10,"rocket-part":10},
            "sinks":[{"entity":"rocket-silo","quality":"legendary","productivity_modules":4,
                "cargo_per_min":{"electromagnetic-science-pack":14400}}],"surplus_strategy":"manufacture"}).to_string())?;
        let p = crate::plan::for_layout(&job)?;
        let raw = p
            .processes
            .iter()
            .find(|p| p.recipe == "scrap-recycling")
            .unwrap();
        let mut fresh = p.recycle_s.clone();
        for op in p
            .processes
            .iter()
            .filter(|o| o.machine == RECYCLER && o.recipe != raw.recipe)
        {
            for (k, q) in &op.outputs {
                if let Some(v) = fresh.get_mut(k) {
                    *v -= op.runs_s * q;
                }
            }
        }
        fresh.retain(|_, v| *v > EPS);
        for v in fresh.values_mut() {
            *v /= 3.;
        }
        let mut peak = fresh.clone();
        for (k, q) in &raw.outputs {
            if k != "holmium-ore" {
                *peak.entry(k.clone()).or_default() += q * (720. - raw.runs_s / 3.);
            }
        }
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                let program = plan(&job, &peak, &fresh)?;
                for f in &program.forms {
                    eprintln!("{} @ {:.3}/s", f.recipe, f.contract.runs_s);
                    for (k, q) in &f.contract.fresh_s {
                        *fresh.get_mut(k).unwrap() -= q;
                    }
                }
                eprintln!("residual {:?} guards {:?}", fresh, program.guards);
                for g in &program.groups {
                    eprintln!("{:.2} {} {:?}", g.rate, g.stacked, g.ports);
                }
                assert!(fresh.values().all(|&q| q >= -EPS));
                assert!(!program.forms.is_empty());
                let seen = program
                    .groups
                    .iter()
                    .flat_map(|g| g.ports.iter().flatten().flat_map(|p| &p.items))
                    .collect::<std::collections::BTreeSet<_>>();
                assert_eq!(seen, peak.keys().collect());
                Ok(())
            })
        })
    }
}
