//! Recipe setup domains. Narrowing a domain always precedes material balance,
//! so capacity, catalyst returns and upstream demand use the same setup.

use super::{for_layout, Answer, Job, Map, Plan};
use serde_json::Value;
use std::collections::BTreeSet;

type Machines = Map<Vec<usize>>;
pub(crate) type Equipment = Map<Machines>;

/// Competing recovery sources cannot share a sorting outlet. Rebalance one
/// branch per conflicting recipe before allocating any placement trials.
pub(super) fn sortable(
    job: &Job,
    site: &str,
    layout: bool,
    mut first: (Plan, f64),
) -> Answer<(Plan, f64)> {
    let Some(conflict) = crate::salvage::sorting_conflict(&first.0) else {
        return Ok(first);
    };
    let mut pending = vec![(BTreeSet::<String>::new(), conflict.recipes)];
    let mut visited = BTreeSet::new();
    let mut best = None;
    let score = |(p, price): &(Plan, f64)| (!p.layout_limitations.is_empty(), p.objective, *price);
    while let Some((banned, recipes)) = pending.pop() {
        for recipe in recipes {
            if job.recipes.values().any(|r| r == &recipe) {
                continue;
            }
            let mut excluded = banned.clone();
            excluded.insert(recipe);
            if !visited.insert(excluded.clone()) {
                continue;
            }
            let mut scope = super::Scope::at(job, site, layout)?;
            scope.choices.retain(|recipe, _| !excluded.contains(recipe));
            let Ok(candidate) = super::solve_scope(scope, site, layout) else {
                continue;
            };
            if let Some(next) = crate::salvage::sorting_conflict(&candidate.0) {
                pending.push((excluded, next.recipes));
            } else if best.as_ref().is_none_or(|p| score(&candidate) < score(p)) {
                best = Some(candidate);
            }
        }
    }
    first.0.layout_limitations.push(conflict.reason);
    Ok(best.unwrap_or(first))
}

pub(super) fn parse(job: &Job, value: &Value) -> Answer<Equipment> {
    let db = job.rules();
    let recipes = value.as_object().ok_or("equipment 应按配方列出可选设备")?;
    let mut options = Equipment::new();
    for (name, row) in recipes {
        let recipe = db
            .recipes
            .get(name)
            .ok_or_else(|| format!("未知配方 {name}"))?;
        let legal = db.options(recipe, None);
        let mut machines = Machines::new();
        let mut insert = |machine: &str, counts: Option<&Value>| -> Answer<()> {
            if !legal.contains(&machine) {
                return Err(format!("设备 {machine} 无法执行配方 {name}"));
            }
            let slots = if recipe.prod {
                db.machines[machine].slots
            } else {
                0
            };
            let allowed = match counts {
                None if !job.fill_machine_slots => vec![job.productivity_modules.get(name).copied().unwrap_or(0)],
                None => (0..=slots).collect(),
                Some(v) if v == "all" => (0..=slots).collect(),
                Some(v) => {
                    let list = v.as_array().filter(|a| !a.is_empty()).ok_or_else(|| {
                        format!("{name} 的 {machine} 需要非空产能插件数量数组或 all")
                    })?;
                    let mut values = BTreeSet::new();
                    for n in list {
                        let k = n.as_u64().filter(|&k| k <= slots as u64).ok_or_else(|| {
                            format!("{machine} 执行 {name} 时允许 0 至 {slots} 个产能插件")
                        })?;
                        if !values.insert(k as usize) {
                            return Err(format!("{name} 的 {machine} 产能插件数量重复 {k}"));
                        }
                    }
                    values.into_iter().collect()
                }
            };
            if machines.insert(machine.to_owned(), allowed).is_some() {
                return Err(format!("{name} 的设备重复 {machine}"));
            }
            Ok(())
        };
        match row {
            Value::Array(names) => {
                for item in names {
                    insert(
                        item.as_str()
                            .ok_or_else(|| format!("{name} 的设备名应为字符串"))?,
                        None,
                    )?;
                }
            }
            Value::Object(spec) => {
                for (machine, counts) in spec {
                    insert(machine, Some(counts))?;
                }
            }
            _ => return Err(format!("{name} 需要可选设备数组或设备与产能插件数量表")),
        }
        if machines.is_empty() {
            return Err(format!("{name} 的可选设备列表不能为空"));
        }
        if let Some(fixed) = job.buildings.get(name) {
            machines.retain(|machine, _| machine == fixed);
        }
        machines.retain(|m, counts| {
            let Some(max) = job.max_prod(name, m) else {
                return false;
            };
            counts.retain(|&n| {
                n <= max && job.productivity_modules.get(name).is_none_or(|&p| p == n)
            });
            !counts.is_empty()
        });
        if machines.is_empty() {
            return Err(format!(
                "{name} 的 equipment 与指定设备、产能或速度插件数量冲突"
            ));
        }
        options.insert(name.clone(), machines);
    }
    Ok(options)
}

struct Branch {
    domain: Equipment,
    plan: Plan,
}

impl Branch {
    /// Partition by the first active recipe whose setup changes. One child
    /// varies its machine and one varies only its module count. Every later
    /// recipe is free to adapt to the new material demand in either child.
    fn branch(&self, job: &Job, pending: &mut Vec<Self>) {
        let mut next = job.clone();
        next.equipment.clone_from(&self.domain);
        for op in &self.plan.processes {
            let Some(domain) = next.equipment.get(&op.recipe) else {
                continue;
            };
            let mut others = domain.clone();
            let mut counts = others.remove(&op.machine).expect("chosen equipment");
            counts.retain(|&n| n != op.prod);
            let mut modules = Machines::new();
            if !counts.is_empty() {
                modules.insert(op.machine.clone(), counts);
            }
            for choices in [others, modules] {
                if choices.is_empty() {
                    continue;
                }
                next.equipment.insert(op.recipe.clone(), choices);
                if let Ok(plan) = for_layout(&next) {
                    pending.push(Self {
                        domain: next.equipment.clone(),
                        plan,
                    });
                }
            }
            next.equipment.insert(
                op.recipe.clone(),
                Machines::from([(op.machine.clone(), vec![op.prod])]),
            );
        }
    }
}

/// Solve at most two subproblems per active configurable recipe per retained
/// plan. A new machine geometry is useful before additional module counts on
/// the same footprint. The material objective breaks ties within either set.
pub(crate) fn layout_candidates(job: &Job, limit: usize) -> Answer<Vec<Plan>> {
    if limit == 0 {
        return Err("生产计划数量应为正整数".into());
    }
    // A cap on raw belts affects equipment selection before geometry exists.
    // Prefer a plan meeting the cap whenever the material system permits one.
    if job.best_effort && job.constraints.contains_key("max_input_belts") {
        let mut bounded = job.clone();
        bounded.best_effort = false;
        if let Ok(plans) = layout_candidates(&bounded, limit) {
            return Ok(plans);
        }
    }
    let first = for_layout(job)?;
    if !first.nodes.is_empty(){return Ok(vec![first])}
    if limit == 1 || job.equipment.is_empty() {
        return Ok(vec![first]);
    }
    let mut pending = vec![Branch {
        domain: job.equipment.clone(),
        plan: first,
    }];
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut machines = Map::<BTreeSet<String>>::new();
    while !pending.is_empty() {
        let familiar = |p: &Plan| {
            p.processes.iter().all(|op| {
                !job.equipment.contains_key(&op.recipe)
                    || machines
                        .get(&op.recipe)
                        .is_some_and(|m| m.contains(&op.machine))
            })
        };
        let (i, _) = pending
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                familiar(&a.plan)
                    .cmp(&familiar(&b.plan))
                    .then_with(|| a.plan.objective.total_cmp(&b.plan.objective))
            })
            .unwrap();
        let winner = pending.remove(i);
        let signature = winner
            .plan
            .processes
            .iter()
            .map(|op| {
                (
                    op.recipe.clone(),
                    op.machine.clone(),
                    op.prod,
                    op.speed,
                    op.runs_s.to_bits(),
                )
            })
            .collect::<Vec<_>>();
        if !seen.insert((winner.plan.surface.clone(), signature)) {
            continue;
        }
        if selected.len() + 1 < limit {
            for op in &winner.plan.processes {
                if job.equipment.contains_key(&op.recipe) {
                    machines
                        .entry(op.recipe.clone())
                        .or_default()
                        .insert(op.machine.clone());
                }
            }
            winner.branch(job, &mut pending);
        }
        selected.push(winner.plan);
        if selected.len() == limit {
            break;
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests;
