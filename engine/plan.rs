//! Build a hypergraph of feasible activities, then close all material balances.
//! Gross inputs determine first-craft reachability. Net columns determine rates.

use crate::catalog::{data, profile, Catalog, Map, Rates};
use crate::linear;
use crate::linear::scalar;
pub(crate) use equipment::Scope;
use report::floats;
use serde::Serialize;
use serde_json::{json, Value};

pub const EPS: f64 = 1e-7;
pub(crate) fn input_price(job: &Job, name: &str) -> f64 {
    scalar(&equipment::input_price(job, name))
}

pub type Answer<T> = Result<T, String>;

mod alternatives;
pub(crate) use alternatives::layout_candidates;
mod balance;
mod equipment;
mod job;
pub(crate) mod nodes;
mod network;
pub use network::{network, payload};
mod report;
mod settings;
pub(crate) use settings::{defaults, equipment};
type Amounts = Map<linear::Q>;
pub(crate) use job::RouteBounds;
pub use job::{Effort, Job, PlacementMode, SurplusStrategy};

#[derive(Clone, Debug, Serialize)]
pub struct Process {
    pub recipe: String,
    pub machine: String,
    pub prod: usize,
    pub speed: usize,
    #[serde(skip)]
    pub(crate) beacons: bool,
    pub inputs: Rates,
    pub outputs: Rates,
    pub runs_s: f64,
    #[serde(skip)]
    base: bool,
    #[serde(skip)]
    quality: crate::quality::Quality,
    #[serde(skip)]
    modules: crate::quality::Modules,
}

impl Process {
    fn rules(&self) -> &'static Catalog {
        if self.base {
            profile("base").unwrap()
        } else {
            data()
        }
    }
    pub fn capacity(&self, towers: usize) -> f64 {
        let db = self.rules();
        let m = &db.machines[&self.machine];
        let sent = if self.beacons {
            db.transmission(towers, self.quality.beacons)
        } else {
            0.
        };
        let factor = self.modules.speed_factor(db, self.prod, self.speed, sent);
        self.quality.machines.multiplier(db) * m.speed * factor / db.recipes[&self.recipe].time
    }
    /// A fuel pickup can occupy the ingredient hand during a crafting cycle.
    /// The per-row population needs positive spare capacity to recover.
    pub(crate) fn fueled_population(&self, utilization: f64, rows: usize) -> Option<usize> {
        if self.beacons || self.rules().machines[&self.machine].burner.is_none() || rows == 0 {
            return None;
        }
        let nominal = self.runs_s / self.capacity(0) / rows as f64;
        let minimum = (nominal / utilization - EPS).ceil() as usize;
        Some(minimum.max(((nominal + EPS).floor() as usize).saturating_add(1)))
    }

    pub fn solid_output(&self) -> Option<(&str, f64)> {
        self.outputs
            .iter()
            .find(|(k, _)| !self.rules().is_fluid(k))
            .map(|(k, &v)| (k.as_str(), v))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inserter_capacity_level: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub belt_stack_size: Option<u8>,
    pub(crate) belts: crate::belts::Belts,
    pub(crate) quality: crate::quality::Quality,
    pub(crate) modules: crate::quality::Modules,
    pub surface: String,
    pub outputs_s: Rates,
    pub inputs_s: Rates,
    #[serde(skip_serializing_if = "Rates::is_empty")]
    pub recycle_s: Rates,
    #[serde(skip_serializing_if = "Rates::is_empty")]
    pub fluid_void_s: Rates,
    #[serde(skip)]
    pub(crate) melt_threshold: u8,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<nodes::Node>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<nodes::Power>,
    pub processes: Vec<Process>,
    pub objective: f64,
    pub levels: Map<u32>,
    pub summary: Value,
    pub solver: Value,
    pub layout_limitations: Vec<String>,
    pub lower_bound: Value,
}

fn solve_at(job: &Job, site: &str, layout: bool) -> Answer<(Plan, f64)> {
    let job = &*job.for_surface(site);
    let scope = Scope::at(job, site, layout)?;
    let first = solve_scope(scope, site, layout)?;
    if !job.recycle_overflow {
        return Ok(first);
    }
    // Only production draws can demand an upstream recycling branch.
    // Price disposal after those draws and the launch contract are fixed.
    let (mut plan, cost) = alternatives::sortable(job, site, layout, first)?;
    if let Some(residue) = crate::salvage::account_residue(job, &plan.recycle_s) {
        plan.solver["recovery"] = residue;
    }
    Ok((plan, cost))
}

fn solve_scope(mut scope: Scope<'_>, site: &str, layout: bool) -> Answer<(Plan, f64)> {
    let job = scope.job;
    let lava = site == "vulcanus" && scope.raw.contains("lava") && !job.recycle_overflow;
    if lava
        && !scope.raw.contains("heavy-oil")
        && scope.choices.contains_key("simple-coal-liquefaction")
        && !job.recipes.values().any(|r| r == "coal-liquefaction")
    {
        scope.choices.remove("coal-liquefaction");
    }
    let result = match scope.solve() {
        Err(original) if (lava || !job.fluid_overflow.is_empty())
            && !job.byproducts && !job.recycle_overflow && job.recycle.is_empty() => {
            // Each alternative relaxes one balance only. Disposing of both
            // sides of a joint output would allow unproductive cycles.
            let mut choices = Vec::new();
            if lava {
                if !scope.raw.contains("stone") && !job.per_min.contains_key("stone") {
                    choices.push("landfill");
                }
                choices.push("stone");
                if job.overflow_threshold() != 0 {
                    choices.push("molten-copper");
                }
            }
            for (item, &level) in &job.fluid_overflow {
                if level > 0 && !choices.contains(&item.as_str()) {
                    choices.push(item);
                }
            }
            choices.into_iter().find_map(|item| {
                if scope.raw.contains(item) || job.per_min.contains_key(item) {
                    return None;
                }
                let candidate = scope.balance_with_sink(item).ok()?;
                let product = if item == "landfill" { "stone" } else { item };
                let produced = candidate.ledger.operations.values().any(|(op, _)| {
                    op.outputs.len() > 1 && op.outputs.contains_key(product)
                        && (job.fluid_overflow.contains_key(item) || op.inputs.contains_key("lava"))
                });
                (produced && candidate.ledger.disposed.contains_key(item)).then_some(candidate)
            }).ok_or(original)?
        }
        Err(_) if layout && job.raw.is_none() => {
            scope.infer_inputs();
            scope.solve()?
        }
        result => result?,
    };
    let ledger = result.ledger;
    ledger.check_limits(job)?;
    let objective = ledger.score(job, &result.proof);
    let input_index = ledger.input_index(job);
    let mut issues = ledger.issues(job, site);
    let summary = if layout {
        Value::Null
    } else {
        ledger.summary(job, site)
    };
    let processes: Vec<_> = ledger
        .operations
        .values()
        .map(|(op, n)| Process {
            recipe: op.recipe.clone(),
            machine: op.machine.clone(),
            prod: op.prod,
            speed: op.speed,
            beacons: op.beacons,
            inputs: floats(&op.inputs),
            outputs: floats(&op.outputs),
            runs_s: scalar(n),
            base: job.game == "base",
            quality: job.quality,
            modules: job.modules,
        })
        .collect();
    // The nominal row footprint only selects when to compute the exact
    // relaxation. Machine sharing and alternate arrangements can beat it.
    let bounded = job.max_interface.is_some()
        || job.constraints.contains_key("max_area")
        || processes
            .iter()
            .map(|p| {
                let side = f64::from(p.rules().machines[&p.machine].size);
                (p.runs_s / p.capacity(job.towers) - EPS).ceil() * side * (side + 7.)
            })
            .sum::<f64>()
            >= crate::fabric::GRID_TILES as f64;
    let lower_bound = if (layout && !bounded) || !issues.is_empty() {
        Value::Null
    } else {
        ledger.lower_bound(job)?
    };
    let mut outputs_s = floats(&ledger.outlets());
    if job.recycle_overflow {
        if let Err(reason) = crate::salvage::validate(job, &processes, &outputs_s) {
            issues.push(reason);
        }
    }
    let mut recycle_s: Rates = job
        .recycle
        .iter()
        .filter_map(|k| outputs_s.remove(k).map(|rate| (k.clone(), rate)))
        .collect();
    if job.recycle_overflow {
        outputs_s.retain(|k, q| {
            if job.per_min.contains_key(k) {
                return true;
            }
            recycle_s.insert(k.clone(), *q);
            false
        });
    }
    let mut fluid_void_s = floats(&ledger.disposed);
    for item in ["stone", "landfill"] {
        if let Some(rate) = fluid_void_s.remove(item) {
            recycle_s.insert(item.to_owned(), rate);
        }
    }
    if site == "vulcanus"
        && (recycle_s.contains_key("stone") || recycle_s.contains_key("landfill"))
        && !job.inserters.contains(crate::board::BULK)
    {
        issues.push("石矿回收需要集装机械臂，或开启允许剩余副产物并持续接走石矿".into());
    }
    let plan = Plan {
        inserter_capacity_level: job.inserter_capacity_level,
        belt_stack_size: job.belt_stack_size,
        belts: job.effective_belts(),
        quality: job.quality,
        modules: job.modules,
        surface: site.to_owned(),
        outputs_s,
        recycle_s,
        fluid_void_s,
        melt_threshold: job.overflow_threshold(),
        inputs_s: floats(&ledger.inputs),
        processes,
        nodes: ledger.nodes.items,
        power: ledger.nodes.power,
        objective,
        levels: job.levels.clone(),
        solver: result.proof,
        summary,
        lower_bound,
        layout_limitations: issues,
    };
    Ok((plan, input_index))
}

fn select_site(job: &Job, layout: bool) -> Answer<Plan> {
    if job.surface != "auto" {
        return solve_at(job, &job.surface, layout).map(|p| p.0);
    }
    let mut options = Map::new();
    let mut best: Option<((bool, f64, f64), Plan)> = None;
    let mut errors = Vec::new();
    for site in &job.rules().site_order {
        match solve_at(job, site, layout) {
            Err(e) => {
                errors.push(format!("{site}: {e}"));
                options.insert(site.clone(), json!({"error":e}));
            }
            Ok((plan, materials)) => {
                options.insert(site.clone(),json!({"value":plan.objective,"input_index":materials,"layout_limitations":plan.layout_limitations}));
                let key = (
                    !plan.layout_limitations.is_empty(),
                    plan.objective,
                    materials,
                );
                if best.as_ref().is_none_or(|(score, _)| key < *score) {
                    best = Some((key, plan));
                }
            }
        }
    }
    let Some((_, mut plan)) = best else {
        return Err(format!(
            "没有地表能独立满足全部生产需求。{}",
            errors.join(" / ")
        ));
    };
    plan.solver["surface_options"] = json!(options);
    Ok(plan)
}

pub fn solve(job: &Job) -> Answer<Plan> {
    select_site(job, false)
}

pub fn for_layout(job: &Job) -> Answer<Plan> {
    let plan = select_site(job, true)?;
    if !plan.layout_limitations.is_empty() {
        return Err(format!(
            "物料平衡可解，当前布局还需满足这些条件。{}",
            plan.layout_limitations.join(" / ")
        ));
    }
    Ok(plan)
}

pub fn overview(plan: &Plan) -> Value {
    json!(plan)
}

#[cfg(test)]
mod tests;
