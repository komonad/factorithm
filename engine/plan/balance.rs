//! Material columns use net amounts. Startup inventory is checked separately
//! against gross ingredients, so a recycled catalyst need not be imported per craft.

use super::{
    equipment::{default_price, input_price, Scope, Setup},
    Amounts, Answer,
};
use crate::catalog::Map;
use crate::linear::{self, decimal, rounded_up, scalar, whole, Program, Terms, Q};
use num_traits::{One, Signed, Zero};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Columns<C, M> = BTreeMap<C, BTreeMap<M, Q>>;

/// Keep closed reaction loops eligible when they merely require a seed.
/// A pair of exactly opposite columns tied by a private material contributes
/// no net flow and cannot supply any demand.
fn trim<C: Ord + Clone, M: Ord + Clone>(
    columns: &mut Columns<C, M>,
    raw: &BTreeSet<M>,
    targets: &BTreeSet<M>,
) {
    let mut incident = BTreeMap::<M, Vec<C>>::new();
    for (recipe, net) in columns.iter() {
        for k in net.keys() {
            if !raw.contains(k) && !targets.contains(k) {
                incident.entry(k.clone()).or_default().push(recipe.clone());
            }
        }
    }
    let mut drop = BTreeSet::new();
    for (item, touching) in incident {
        let [u, v] = touching.as_slice() else {
            continue;
        };
        let a = &columns[u];
        let b = &columns[v];
        if a.len() == b.len()
            && a[&item].is_positive() != b[&item].is_positive()
            && a.iter()
                .all(|(k, q)| b.get(k).is_some_and(|p| q * &b[&item] == p * &a[&item]))
        {
            drop.extend(touching);
        }
    }
    columns.retain(|k, _| !drop.contains(k));
    loop {
        let mut possible = raw.clone();
        for col in columns.values() {
            possible.extend(
                col.iter()
                    .filter(|(_, q)| q.is_positive())
                    .map(|(k, _)| k.clone()),
            );
        }
        let n = columns.len();
        columns.retain(|_, net| net.keys().all(|k| possible.contains(k)));
        if columns.len() == n {
            break;
        }
    }
}

fn recovery<C: Ord + Clone, M: Ord + Clone>(
    columns: &Columns<C, M>,
    active: &BTreeSet<C>,
    raw: &BTreeSet<M>,
    targets: &BTreeSet<M>,
) -> BTreeSet<C> {
    let mut consumed = BTreeSet::new();
    let mut available = BTreeSet::new();
    for c in active {
        for (k, q) in &columns[c] {
            if q.is_negative() {
                consumed.insert(k.clone());
            } else {
                available.insert(k.clone());
            }
        }
    }
    available.retain(|k| !consumed.contains(k) && !targets.contains(k));
    if available.is_empty() {
        return BTreeSet::new();
    }
    let mut candidates = BTreeSet::new();
    loop {
        let n = candidates.len();
        for (k, net) in columns {
            if active.contains(k) || candidates.contains(k) {
                continue;
            }
            if net
                .iter()
                .any(|(m, q)| q.is_negative() && available.contains(m))
            {
                candidates.insert(k.clone());
                available.extend(
                    net.iter()
                        .filter(|(_, q)| q.is_positive())
                        .map(|(m, _)| m.clone()),
                );
            }
        }
        if candidates.len() == n {
            break;
        }
    }
    let mut wanted: BTreeSet<_> = raw.intersection(&consumed).cloned().collect();
    let mut useable = BTreeSet::new();
    loop {
        let n = useable.len();
        for c in &candidates {
            if useable.contains(c) {
                continue;
            }
            let net = &columns[c];
            if net
                .iter()
                .any(|(m, q)| q.is_positive() && wanted.contains(m))
            {
                useable.insert(c.clone());
                wanted.extend(
                    net.iter()
                        .filter(|(_, q)| q.is_negative())
                        .map(|(m, _)| m.clone()),
                );
            }
        }
        if n == useable.len() {
            return useable;
        }
    }
}

/// Shared closure for individual factories and inter-surface shipments.
/// A terminal may still be supplied by a shipment or recovered co-product.
pub(super) fn select<C: Ord + Clone, M: Ord + Clone>(
    mut columns: Columns<C, M>,
    raw: &BTreeSet<M>,
    terminals: &BTreeSet<M>,
    targets: &BTreeSet<M>,
    fixed: bool,
    preferred: impl Fn(&C, &M) -> Option<String>,
    is_shipment: impl Fn(&C) -> bool,
) -> Result<BTreeSet<C>, M> {
    trim(&mut columns, raw, targets);
    let mut ready = raw.clone();
    if fixed {
        loop {
            let n = ready.len();
            for net in columns.values() {
                if net
                    .iter()
                    .all(|(k, q)| q.is_positive() || ready.contains(k))
                {
                    ready.extend(net.keys().cloned());
                }
            }
            if n == ready.len() {
                break;
            }
        }
    }
    let mut supply = BTreeMap::<M, Vec<C>>::new();
    for (key, net) in &columns {
        if fixed
            && net
                .iter()
                .any(|(k, v)| v.is_negative() && !ready.contains(k))
        {
            continue;
        }
        for (k, v) in net {
            if v.is_positive() {
                supply.entry(k.clone()).or_default().push(key.clone());
            }
        }
    }
    let mut active = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut todo = targets.iter().cloned().collect::<Vec<_>>();
    while let Some(item) = todo.pop() {
        if !seen.insert(item.clone()) {
            continue;
        }
        let Some(providers) = supply.get(&item) else {
            if raw.contains(&item) {
                continue;
            }
            return Err(item);
        };
        let primary = if fixed {
            providers.iter().find_map(|c| preferred(c, &item))
        } else {
            None
        };
        for key in providers {
            if (terminals.contains(&item) && !is_shipment(key))
                || (primary.is_some() && preferred(key, &item) != primary)
                || !active.insert(key.clone())
            {
                continue;
            }
            todo.extend(
                columns[key]
                    .iter()
                    .filter(|(_, v)| v.is_negative())
                    .map(|(k, _)| k.clone()),
            );
        }
    }
    let mut extra = recovery(&columns, &active, raw, targets)
        .into_iter()
        .collect::<Vec<_>>();
    while let Some(key) = extra.pop() {
        if !active.insert(key.clone()) {
            continue;
        }
        for (item, q) in &columns[&key] {
            if q.is_negative() && !terminals.contains(item) && seen.insert(item.clone()) {
                if let Some(v) = supply.get(item) {
                    extra.extend(v.iter().cloned());
                }
            }
        }
    }
    Ok(active)
}

#[derive(Default)]
pub(super) struct Ledger {
    pub nodes: super::nodes::ResultNodes,
    pub operations: Map<(Setup, Q)>,
    pub targets: Amounts,
    pub inputs: Amounts,
    pub surplus: Amounts,
    pub disposed: Amounts,
}
impl Ledger {
    pub fn check(&self) -> Answer<()> {
        let mut balances = self.inputs.clone();
        self.nodes.balance(&mut balances);
        for (op, rate) in self.operations.values() {
            if rate <= &Q::zero() {
                return Err(format!("{} 的运行速率无效", op.recipe));
            }
            for (k, q) in &op.inputs {
                *balances.entry(k.clone()).or_default() -= q * rate;
            }
            for (k, q) in &op.outputs {
                *balances.entry(k.clone()).or_default() += q * rate;
            }
        }
        for (k, n) in self
            .targets
            .iter()
            .chain(&self.surplus)
            .chain(&self.disposed)
        {
            *balances.entry(k.clone()).or_default() -= n;
        }
        if let Some((k, v)) = balances.iter().find(|(_, v)| !v.is_zero()) {
            return Err(format!("物料 {k} 存在未平衡的流量 {v}"));
        }
        Ok(())
    }
    pub fn outlets(&self) -> Amounts {
        let mut output = self.targets.clone();
        for (k, q) in &self.surplus {
            *output.entry(k.clone()).or_default() += q;
        }
        output
    }
}

pub(super) struct ResultPlan {
    pub ledger: Ledger,
    pub proof: Value,
}

struct System {
    recipes: BTreeSet<String>,
    inputs: Vec<String>,
    rows: Map<Terms>,
}

impl Scope<'_> {
    fn system(&self, fixed: bool) -> Answer<System> {
        self.system_with_target(fixed, None)
    }
    fn system_with_target(&self, fixed: bool, extra: Option<&str>) -> Answer<System> {
        let targets = self
            .nodes
            .targets
            .keys()
            .chain(&self.nodes.requirements)
            .chain(&self.job.recycle)
            .cloned()
            .chain(extra.map(str::to_owned))
            .collect();
        let terminals = self
            .raw
            .iter()
            .filter(|k| !self.job.recipes.contains_key(*k))
            .cloned()
            .collect();
        let mut columns = Columns::new();
        let mut alternate_items = Map::<BTreeSet<String>>::new();
        for name in self.choices.keys() {
            for (index, net) in self.routes(name).into_iter().enumerate() {
                if index > 0 {
                    alternate_items
                        .entry(name.clone())
                        .or_default()
                        .extend(net.keys().cloned());
                }
                columns.insert((name.clone(), index), net);
            }
        }
        let selected = select(
            columns,
            &self.raw,
            &terminals,
            &targets,
            fixed,
            |(name, _), product| {
                (name.starts_with("casting-") || name == product).then(|| name.clone())
            },
            |_| false,
        )
        .map_err(|k| self.explain(&k))?;
        let mut recipes: BTreeSet<String> = selected.into_iter().map(|(r, _)| r).collect();
        if recipes.contains("advanced-oil-processing") {
            if self.job.oil == "crude" && recipes.contains("light-oil-cracking") {
                recipes.remove("basic-oil-processing");
            } else if self.job.oil == "water" && recipes.contains("basic-oil-processing") {
                recipes.remove("heavy-oil-cracking");
            }
        }
        let mut rows = Map::<Terms>::new();
        for (i, r) in recipes.iter().enumerate() {
            if let Some(items) = alternate_items.get(r) {
                for k in items {
                    rows.entry(k.clone()).or_default();
                }
            }
            for (k, q) in &self.choices[r].net {
                rows.entry(k.clone()).or_default().insert(i, q.clone());
            }
        }
        if self.job.has_nodes() {
            for item in targets.intersection(&self.raw) {
                rows.entry(item.clone()).or_default();
            }
        }
        if let Some(item) = targets.iter().find(|k| !rows.contains_key(*k)) {
            return Err(self.explain(item));
        }
        let inputs = rows
            .keys()
            .filter(|k| self.raw.contains(*k) && !self.nodes.supplied.contains(*k))
            .cloned()
            .collect();
        Ok(System {
            recipes,
            inputs,
            rows,
        })
    }

    fn direct(&self, system: &System) -> Answer<Option<ResultPlan>> {
        let targets = &self.job.exact_rates;
        let equations = system
            .rows
            .iter()
            .filter(|(k, _)| !self.raw.contains(*k))
            .map(|(k, row)| (row.clone(), targets.get(k).cloned().unwrap_or_default()))
            .collect::<Vec<_>>();
        let Some(rates) =
            linear::eliminate(&equations, &(0..system.recipes.len()).collect(), None)?
        else {
            return Ok(None);
        };
        let mut ledger = Ledger {
            targets: targets.clone(),
            ..Default::default()
        };
        for k in &system.inputs {
            let amount: Q = system.rows[k].iter().map(|(i, q)| -q * &rates[i]).sum();
            if amount.is_negative() {
                return Err(format!("副产品 {k} 没有出口"));
            }
            if !amount.is_zero() {
                ledger.inputs.insert(k.clone(), amount);
            }
        }
        for (i, k) in system.recipes.iter().enumerate() {
            if !rates[&i].is_zero() {
                ledger
                    .operations
                    .insert(k.clone(), (self.choices[k].clone(), rates[&i].clone()));
            }
        }
        ledger.check()?;
        Ok(Some(ResultPlan {
            ledger,
            proof: json!({"engine":"fractions"}),
        }))
    }

    /// A supply limit can reject the fastest setup yet admit a slower, more
    /// productive one. Per-material limits bound flows directly. A shared
    /// budget counts two independent lanes per physical input belt.
    fn inlet_limits(&self, program: &mut Program, inputs: &Map<usize>) -> bool {
        let total = self
            .job
            .constraints
            .get("max_input_belts")
            .filter(|_| !self.job.best_effort)
            .and_then(Value::as_f64);
        let individual = self.job.floor.get("inlets");
        if self.job.equipment.is_empty() || (total.is_none() && individual.is_none()) {
            return false;
        }
        let mut belts = Terms::new();
        for (item, &i) in inputs {
            if self.db.is_fluid(item) {
                continue;
            }
            let capacity = decimal(self.job.belts.input.rate(self.db, item));
            if let Some(n) = self.job.inlet_budget(item) {
                program.at_most(Terms::from([(i, Q::one())]), whole(n) * &capacity);
            }
            if total.is_some() {
                let n = program.variable(0., None, true);
                program.at_most(Terms::from([(i, whole(2)), (n, -capacity)]), Q::zero());
                belts.insert(n, Q::one());
            }
        }
        if let Some(n) = total.filter(|_| !belts.is_empty()) {
            program.at_most(belts, decimal(n.floor())*whole(2));
            return true;
        }
        false
    }

    pub(super) fn balance_with_sink(&self, sink: &str) -> Answer<ResultPlan> {
        self.optimize_with_sink(
            &self.system_with_target(
                self.job.planner == "fixed",
                (sink == "landfill").then_some(sink),
            )?,
            self.job.planner == "milp",
            self.job.planner == "auto",
            Some(sink),
        )
    }

    fn optimize(&self, model: &System, integer: bool, automatic: bool) -> Answer<ResultPlan> {
        self.optimize_with_sink(model, integer, automatic, None)
    }

    fn optimize_with_sink(
        &self,
        model: &System,
        integer: bool,
        automatic: bool,
        sink: Option<&str>,
    ) -> Answer<ResultPlan> {
        let mut load=decimal(self.job.auxiliary_mw.unwrap_or_default());
        if self.nodes.generates && self.nodes.export.is_zero() && load.is_zero(){load=linear::frac(1,1_000_000);}
        loop {
            let plan=self.dispatch(model,integer,automatic,sink,&load)?;
            if !self.nodes.generates {return Ok(plan)}
            let required=super::nodes::load(self.job,&plan.ledger);
            if required<=load {return Ok(plan)}
            if required>whole(1_000_000_000) {
                return Err("内部用电超过发电链供给能力".into());
            }
            load=required;
        }
    }

    fn dispatch(
        &self,model:&System,integer:bool,automatic:bool,sink:Option<&str>,load:&Q,
    )->Answer<ResultPlan>{
        let optimized = integer || automatic || !self.job.equipment.is_empty();
        let objective = if optimized { self.job.goal() } else { "inputs" };
        let mut program = Program::default();
        let mut balances = Map::<Terms>::new();
        let mut primary = Terms::new();
        let mut inputs = Map::new();
        let mut runs = Vec::new();
        let mut groups = Vec::new();
        let mut joint = BTreeSet::new();
        let mut exports = Map::new();
        for k in &model.inputs {
            let price = if optimized {
                input_price(self.job, k)
            } else {
                default_price(k)
            };
            let cap = if optimized {
                self.job.exact_caps.get(k).cloned()
            } else {
                None
            };
            let i = program.variable(
                if objective == "inputs" {
                    0.
                } else {
                    scalar(&price)
                },
                cap,
                false,
            );
            inputs.insert(k.clone(), i);
            balances.entry(k.clone()).or_default().insert(i, Q::one());
            if objective == "inputs" {
                primary.insert(i, price);
            }
        }
        let integer_inlets = self.inlet_limits(&mut program, &inputs);
        for recipe in &model.recipes {
            let mut group = Vec::new();
            for variant in self.variants(recipe, automatic, objective) {
                let capacity = variant.speed * decimal(self.job.utilization);
                let cost = if objective == "inputs" && !integer {
                    let machines = scalar(&capacity.recip());
                    if self.job.recycle_overflow {
                        // Mixed recovery plans with equal imports can have very
                        // different internal transfer loads and split counts.
                        let transfers = variant
                            .setup
                            .inputs
                            .iter()
                            .filter(|(k, _)| !self.db.is_fluid(k))
                            .map(|(k, q)| scalar(q) / self.db.belt_rate(k))
                            .sum::<f64>();
                        transfers + 1e-6 * machines
                    } else {
                        machines
                    }
                } else {
                    1e-6
                };
                let j = program.variable(cost, None, false);
                group.push(j);
                for (k, q) in &variant.setup.net {
                    balances.entry(k.clone()).or_default().insert(j, q.clone());
                }
                let mut count = None;
                if integer {
                    let n = program.variable(1., None, true);
                    program.at_most(Terms::from([(j, Q::one()), (n, -capacity)]), Q::zero());
                    if objective != "inputs" {
                        primary.insert(n, variant.price);
                    }
                    count = Some(n);
                } else if objective != "inputs" {
                    primary.insert(j, variant.price / capacity);
                }
                runs.push((variant.setup, j, count));
            }
            if group.len() > 1 {
                groups.push(group);
            }
            if self.job.byproducts && self.choices[recipe].outputs.len() > 1 {
                joint.extend(self.choices[recipe].outputs.keys().cloned());
            }
        }
        let nodes=self.nodes.variables(&mut program,&mut balances);
        if self.nodes.supplied.contains("depleted-uranium-fuel-cell") {
            joint.insert("depleted-uranium-fuel-cell".into());
        }
        joint.extend(self.job.recycle.iter().cloned());
        joint.extend(sink.map(str::to_owned));
        for k in joint {
            if let Some(row) = balances.get_mut(&k) {
                let j = program.variable(1e-6, None, false);
                exports.insert(k, j);
                row.insert(j, -Q::one());
            }
        }
        for (item, row) in balances {
            program.equal(
                row,
                if item==super::nodes::ELECTRICITY { &self.nodes.export+load }
                else { self.nodes.targets.get(&item).cloned().unwrap_or_default() },
            );
        }
        let solution = program.minimize(&groups, primary)?;
        let values = solution.rates;
        let recover = |cols: Map<usize>| {
            cols.into_iter()
                .filter(|(_, i)| !values[*i].is_zero())
                .map(|(k, i)| (k, values[i].clone()))
                .collect::<Amounts>()
        };
        let mut ledger = Ledger {
            inputs: recover(inputs),
            surplus: recover(exports),
            targets: self.nodes.targets.clone(),
            nodes: self.nodes.resolve(self.job,nodes,&values,load)?,
            ..Default::default()
        };
        if let Some(item) = sink {
            if let Some(rate) = ledger.surplus.remove(item) {
                ledger.disposed.insert(item.to_owned(), rate);
            }
        }
        let mut counts = Map::new();
        let variants = runs.len();
        for (op, j, n) in runs {
            let rate = &values[j];
            if rate.is_zero() {
                continue;
            }
            let cap = op.capacity(self.db, self.job.towers) * decimal(self.job.utilization);
            let count = n.map_or_else(|| rounded_up(&(rate / &cap)), |k| rounded_up(&values[k]));
            if whole(count) * cap < *rate {
                return Err(format!("{} 机器容量不足", op.recipe));
            }
            counts.insert(op.recipe.clone(), count);
            if ledger
                .operations
                .insert(op.recipe.clone(), (op, rate.clone()))
                .is_some()
            {
                return Err("同一配方使用多种互斥设备".into());
            }
        }
        ledger.check()?;
        let engine = if integer || integer_inlets {
            "Rust MILP"
        } else {
            "Rust LP"
        };
        let proof = if optimized {
            let value = scalar(&solution.value);
            json!({"engine":engine,"value":value,"bound":value,"counts":counts,"variants":variants})
        } else {
            json!({"engine":engine})
        };
        Ok(ResultPlan { ledger, proof })
    }

    pub(super) fn solve(&self) -> Answer<ResultPlan> {
        if self.job.exact_rates.keys().any(|k| self.raw.contains(k) && !self.nodes.supplied.contains(k)) {
            return Err("目标物品必须由本地生产".into());
        }
        let fixed = self.job.planner == "fixed";
        if self.job.has_nodes() && fixed && self.job.equipment.is_empty() {
            return self.system(true).and_then(|model|self.optimize(&model,false,false))
                .or_else(|reason|self.system(false).and_then(|model|self.optimize(&model,false,false)).or(Err(reason)));
        }
        if !fixed
            || self.job.has_nodes()
            || self.job.byproducts
            || !self.job.recycle.is_empty()
            || !self.job.equipment.is_empty()
        {
            return self.optimize(
                &self.system(fixed)?,
                self.job.planner == "milp",
                self.job.planner == "auto",
            );
        }
        let first = self
            .system(true)
            .and_then(|model| self.direct(&model).map(|plan| (model, plan)));
        match first {
            Ok((_, Some(p))) => Ok(p),
            Ok((model, None)) => self.optimize(&model, false, false),
            Err(reason) => {
                let full = self.system(false)?;
                match self.direct(&full) {
                    Ok(Some(p)) => Ok(p),
                    Ok(None) => self.optimize(&full, false, false),
                    Err(_) => Err(reason),
                }
            }
        }
    }
}
