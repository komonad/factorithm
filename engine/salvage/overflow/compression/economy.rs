//! Aggregate residual flows before splitting them into physical belts.
//! A closed manufacturing loop consumes only its net fresh ingredients.
//! Its returned items stay local and never enter the production ledger.
use super::{hand_capacity, throughput, Job, Loop, Rates, BULK, EPS, RECYCLER};
use crate::catalog::Map;
use crate::linear::{decimal, scalar, whole, Program, Terms, Q};
use crate::plan::SurplusStrategy;
use serde_json::{json, Value};

struct Residue {
    pairs: usize,
    direct: Map<usize>,
    loops: Vec<(usize, usize, String, [f64; 5])>,
}

impl Residue {
    fn report(&self, solution: &[Q], costs: &Map<[f64; 5]>) -> Value {
        let rate = |i: usize| scalar(&solution[i]);
        let mut operations = Vec::new();
        let mut machines = 2. * rate(self.pairs);
        let used = |i: usize| {
            self.direct
                .iter()
                .map(|(k, &j)| costs[k][i] * rate(j))
                .sum::<f64>()
        };
        let tight = (0..5).max_by(|&i, &j| used(i).total_cmp(&used(j))).unwrap();
        for &(run, groups, ref recipe, load) in &self.loops {
            if rate(run) > EPS {
                machines += 2. * rate(groups);
                let saved = 2. * (load[tight] - rate(groups) / rate(run)).max(0.);
                operations.push(json!({"recipe":recipe,"runs_s":rate(run),"pairs":rate(groups),"saved_per_run":saved}));
            }
        }
        let direct = self
            .direct
            .iter()
            .filter_map(|(k, &i)| (rate(i) > EPS).then(|| (k, rate(i))))
            .collect::<std::collections::BTreeMap<_, _>>();
        json!({"mixed_pairs":rate(self.pairs),"machines":machines,"direct_s":direct,"manufacturing":operations})
    }
}

pub(super) fn seconds(job: &Job, recipe: &str, machine: &str, beacons: usize) -> f64 {
    let db = job.rules();
    let spec = &db.machines[machine];
    let modules = job
        .speed_override(recipe)
        .unwrap_or(spec.slots)
        .min(spec.slots);
    let boost = if job.beacons && spec.beacons {
        db.transmission(beacons.min(job.towers), job.quality.beacons)
    } else {
        0.
    };
    let speed = spec.speed
        * job.quality.machines.multiplier(db)
        * job.modules.speed_factor(db, 0, modules, boost);
    db.recipes[recipe].time / speed
}

fn mixed(job: &Job, item: &str, transfer: f64) -> Option<[f64; 5]> {
    let mut stages = [Rates::new(), Rates::new()];
    super::super::expand(job, item, [1., 0.], &mut Vec::new(), &mut stages).ok()?;
    let mut rates = [0.; 5];
    let mut returns = 0.;
    for (side, stage) in stages.iter().enumerate() {
        rates[side] = stage
            .iter()
            .map(|(k, q)| q * seconds(job, &format!("{k}-recycling"), RECYCLER, 2 - side))
            .sum::<f64>()
            / job.utilization.min(0.75);
        let amount = (stage.values().sum::<f64>() - f64::from(side == 0)).max(0.);
        rates[2 + side] = amount / (transfer * job.utilization.min(0.75));
        returns += amount;
    }
    rates[4] = (1. + returns) / (transfer * job.utilization.min(0.95));
    Some(rates)
}

fn capacity(job: &Job, unit: &Loop, stacked: bool, transfer: f64) -> f64 {
    let recipe = &job.rules().recipes[&unit.recipe];
    let amount = unit.product_s / unit.runs;
    let hand = hand_capacity(BULK) as f64;
    let swing = transfer / hand;
    let belt = throughput(BULK, "feed-running-single");
    let loads = unit
        .fresh
        .iter()
        .map(|(k, q)| {
            let layers = if stacked {
                job.rules().stack(k).min(crate::inserters::stack_height())
            } else {
                1
            };
            (q / unit.runs) / (swing * layers as f64).min(belt)
        })
        .sum::<f64>();
    let movements = unit
        .returned
        .values()
        .map(|q| ((q / unit.product_s).ceil() / hand).ceil())
        .sum::<f64>();
    let intake = if recipe.inputs.len() > 1 { 3. } else { 2. };
    let time = seconds(job, &unit.recipe, &unit.machine, 0)
        .max(seconds(job, &unit.reverse, RECYCLER, 0) * amount)
        .max(loads / intake)
        .max(movements.max(1.) * amount / swing);
    job.utilization.min(0.75) / time
}

/// The assembly and its recycler form one service station. The two
/// alternating stages of the mixed bank share a count but have independent
/// workloads. An integer model rounds the bank counts inside the program.
pub(crate) fn account(job: &Job, surplus: &Rates) -> Option<Value> {
    let mut p = Program::default();
    let integer = job.planner == "milp";
    if !job.recycle_overflow || !job.inserters.contains(BULK) || surplus.is_empty() {
        return None;
    }
    job.inserters.scope(|| {
        job.quality.build(job.modules, || {
            let stacked = job.inserters.contains(crate::board::STACK);
            let transfer = throughput(BULK, "direct");
            let costs = surplus
                .keys()
                .filter_map(|k| Some((k.clone(), mixed(job, k, transfer)?)))
                .collect::<Map<_>>();
            if costs.len() != surplus.len() {
                return None;
            }
            let pairs = p.variable(2., None, integer);
            let mut rows = Map::new();
            let mut direct = Map::new();
            let mut duty: [Terms; 5] = std::array::from_fn(|_| Terms::from([(pairs, whole(-1))]));
            for (k, coeff) in &costs {
                let id = p.variable(0., None, false);
                direct.insert(k.clone(), id);
                rows.insert(k.clone(), Terms::from([(id, whole(1))]));
                for (i, &q) in coeff.iter().enumerate() {
                    if q > 0. {
                        duty[i].insert(id, decimal(q));
                    }
                }
            }
            for row in duty {
                p.at_most(row, whole(0));
            }
            let mut loops = Vec::new();
            if job.surplus_strategy != SurplusStrategy::Direct {
                let items = costs.keys().map(|k| (k.clone(), 1.)).collect::<Rates>();
                for unit in Loop::candidates(&items, job, stacked)
                    .into_iter()
                    .filter(|v| !v.returns_to_belt())
                {
                    let speed = capacity(job, &unit, stacked, transfer);
                    if !(speed > EPS && speed.is_finite()) {
                        continue;
                    }
                    let run = p.variable(0., None, false);
                    let groups = p.variable(2., None, integer);
                    p.at_most(
                        Terms::from([(run, whole(1)), (groups, -decimal(speed))]),
                        whole(0),
                    );
                    let mut load = [0.; 5];
                    for (k, q) in unit.fresh {
                        let fresh = q / unit.runs;
                        for (entry, cost) in load.iter_mut().zip(costs[&k]) {
                            *entry += fresh * cost;
                        }
                        rows.get_mut(&k)
                            .unwrap()
                            .insert(run, decimal((fresh * 1e9).round() / 1e9));
                    }
                    loops.push((run, groups, unit.recipe, load));
                }
            }
            for (k, row) in rows {
                p.equal(row, decimal(surplus[&k]));
            }
            let solution = p.minimize(&[], Terms::new()).ok()?;
            let portfolio = Residue {
                pairs,
                direct,
                loops,
            };
            Some(portfolio.report(&solution.rates, &costs))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Answer;
    use serde_json::json;
    #[test]
    fn a_closed_loop_only_draws_its_net_share_of_recovered_material() -> Answer<()> {
        let mut cfg = json!({"surface":"fulgora","recycle_overflow":true,"expected":true,"byproducts":true,
          "quality":{"machines":"legendary","modules":"legendary","inserters":"legendary","beacons":"legendary"},
          "surplus_strategy":"direct"});
        let surplus = Rates::from([
            ("low-density-structure".into(), 15.),
            ("steel-plate".into(), 15.),
            ("processing-unit".into(), 3.75),
        ]);
        let job = Job::parse(&cfg.to_string())?;
        let direct = account(&job, &surplus).unwrap();
        assert_eq!(direct["manufacturing"], json!([]));
        cfg["surplus_strategy"] = json!("manufacture");
        let job = Job::parse(&cfg.to_string())?;
        let result = account(&job, &surplus).unwrap();
        assert!(result["machines"].as_f64().unwrap() < direct["machines"].as_f64().unwrap());
        assert_eq!(result["direct_s"], json!({}));
        let rows = result["manufacturing"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["recipe"], "cargo-bay");
        assert!((rows[0]["runs_s"].as_f64().unwrap() - 1.).abs() < EPS);
        Ok(())
    }

    #[test]
    fn balancing_disposal_cannot_replace_a_production_branch() -> Answer<()> {
        let mut cfg = json!({"surface":"fulgora","raw":["scrap","heavy-oil"],"planner":"auto",
            "expected":true,"byproducts":true,"recycle_overflow":true,"objective":"inputs",
            "quality":{"machines":"legendary","modules":"legendary","inserters":"legendary","beacons":"legendary"},
            "levels":{"scrap-recycling":10,"rocket-part":10},
            "sinks":[{"entity":"rocket-silo","quality":"legendary","productivity_modules":4,
                "cargo_per_min":{"electromagnetic-science-pack":14400}}],"surplus_strategy":"direct"});
        let direct = crate::plan::for_layout(&Job::parse(&cfg.to_string())?)?;
        cfg["surplus_strategy"] = json!("manufacture");
        let plan = crate::plan::for_layout(&Job::parse(&cfg.to_string())?)?;
        assert_eq!(plan.inputs_s, direct.inputs_s);
        assert_eq!(plan.recycle_s, direct.recycle_s);
        assert_eq!(plan.nodes[0].inputs_s, direct.nodes[0].inputs_s);
        let demand = &plan.solver["recovery"];
        assert!(
            demand["machines"].as_f64().unwrap()
                < direct.solver["recovery"]["machines"].as_f64().unwrap()
        );
        let runs = demand["manufacturing"]
            .as_array()
            .unwrap()
            .iter()
            .find(|op| op["recipe"] == "cargo-bay")
            .unwrap()["runs_s"]
            .as_f64()
            .unwrap();
        assert!((runs * 15. - plan.recycle_s["low-density-structure"]).abs() < EPS);
        Ok(())
    }
}
