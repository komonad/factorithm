use super::{balance::Ledger, equipment::input_price, Amounts, Answer, Job};
use crate::catalog::{Catalog, Map, Rates};
use crate::linear::{frac, rounded_up, scalar, whole, Q};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) fn floats(values: &Amounts) -> Rates {
    values.iter().map(|(k, q)| (k.clone(), scalar(q))).collect()
}

fn scaled(values: &Amounts, rate: &Q) -> Rates {
    values
        .iter()
        .map(|(k, q)| (k.clone(), scalar(&(q * rate))))
        .collect()
}

fn ports(db: &Catalog, side: crate::belts::Side, item: &str, q: &Q) -> u64 {
    if db.is_fluid(item) {
        1
    } else {
        rounded_up(&(q / whole(side.rate(db, item) as u64)))
    }
}

fn solid_cycle(edges: &Map<BTreeSet<String>>) -> Option<String> {
    fn visit<'a>(
        item: &'a str,
        edges: &'a Map<BTreeSet<String>>,
        done: &mut BTreeSet<&'a str>,
        path: &mut Vec<&'a str>,
    ) -> Option<String> {
        if let Some(n) = path.iter().position(|&k| k == item) {
            let mut nodes = path[n..].to_vec();
            nodes.push(item);
            return Some(nodes.join(" -> "));
        }
        if !done.insert(item) {
            return None;
        }
        path.push(item);
        for input in edges.get(item).into_iter().flatten() {
            if let Some(cycle) = visit(input, edges, done, path) {
                return Some(cycle);
            }
        }
        path.pop();
        None
    }
    let mut done = BTreeSet::new();
    for item in edges.keys() {
        if let Some(cycle) = visit(item, edges, &mut done, &mut Vec::new()) {
            return Some(cycle);
        }
    }
    None
}

impl Ledger {
    pub fn available(&self, mut have: BTreeSet<String>) -> BTreeSet<String> {
        loop {
            let n = have.len();
            for (op, _) in self.operations.values() {
                if op.inputs.keys().all(|k| have.contains(k)) {
                    have.extend(op.outputs.keys().cloned());
                }
            }
            for node in &self.nodes.items {
                if node.inputs_s.keys().all(|k|have.contains(k)){
                    have.extend(node.outputs_s.keys().cloned());
                }
            }
            if have.len() == n {
                return have;
            }
        }
    }
    pub fn blocked(&self, initial: BTreeSet<String>) -> Map<Rates> {
        let have = self.available(initial);
        let mut blocked = Map::new();
        for (op, _) in self.operations.values() {
            let needed: Rates = op
                .inputs
                .iter()
                .filter(|(k, _)| !have.contains(*k))
                .map(|(k, q)| (k.clone(), scalar(q)))
                .collect();
            if !needed.is_empty() {
                blocked.insert(op.recipe.clone(), needed);
            }
        }
        for node in &self.nodes.items {
            let missing:Rates=node.inputs_s.iter().filter(|(k,_)|!have.contains(*k)).map(|(k,v)|(k.clone(),*v)).collect();
            if !missing.is_empty(){blocked.insert(node.id.clone(),missing);}
        }
        blocked
    }
    pub fn issues(&self, job: &Job, site: &str) -> Vec<String> {
        let db = job.rules();
        let mut issues = Vec::new();
        if job.game != "space-age" {
            issues.push("实体布局采用太空时代设备".to_owned());
        }
        if job.connected() && !db.allowed("roboport", site) {
            issues.push(format!("roboports cannot be built on {site}"));
        }
        let solids = self.operations.values().any(|(op, _)| {
            op.inputs
                .keys()
                .chain(op.outputs.keys())
                .any(|k| !db.is_fluid(k))
        });
        if let Some(reason) = job.inserters.issue(
            !self.operations.is_empty() && db.heating.iter().any(|s| s == site),
            solids,
        ) {
            issues.push(reason.to_owned());
        }
        if !job.belts.output.stacked
            && self.outlets().keys().any(|k| !db.is_fluid(k))
            && ![crate::board::BULK, "fast-inserter", "inserter"]
                .iter()
                .any(|k| job.inserters.contains(k))
        {
            issues.push("单层出料至少需要电力、高速或集装机械臂之一".to_owned());
        }
        let drains = self.outlets();
        let closed = site == crate::catalyst::SURFACE
            && self.operations.len() == 1
            && self
                .operations
                .get(crate::catalyst::RECIPE)
                .is_some_and(|(op, _)| op.machine == "centrifuge")
            && self.inputs.len() == 1
            && self.inputs.contains_key(crate::catalyst::FEED)
            && drains.len() == 1
            && drains.contains_key(crate::catalyst::PRODUCT)
            && !job.recycle_overflow
            && job.recycle.is_empty();
        if closed && !job.inserters.contains(crate::board::BULK) {
            issues.push("铀浓缩回路需要允许集装机械臂".into());
        }
        let startup = self.blocked(self.inputs.keys().cloned().collect());
        if !startup.is_empty() && !closed {
            issues.push(format!(
                "startup inventory needed for the first craft: {}",
                json!(startup)
            ));
        }
        let mut edges = Map::<BTreeSet<String>>::new();
        for (op, _) in self.operations.values() {
            let r = &op.recipe;
            let machine = &db.machines[&op.machine];
            for k in op
                .inputs
                .keys()
                .filter(|k| db.is_fluid(k) && drains.contains_key(*k))
            {
                issues.push(format!(
                    "shared fluid outlet needs a priority tap for {k} consumed by {r}"
                ));
            }
            let sorted = job.recycle_overflow && op.machine == "recycler";
            if db.recipes[r].random() && !sorted {
                issues.push(format!(
                    "{r} has probabilistic outputs, expected rates only"
                ));
            }
            if machine.planning_only && !sorted {
                issues.push(format!("{} has no physical layout model", op.machine));
            }
            if let Some(fuel) = machine.burner.as_ref().filter(|_| !machine.automatic) {
                if !self.inputs.contains_key(&fuel.item) {
                    issues.push(format!(
                        "{r} requires an externally supplied fuel belt for {}",
                        fuel.item
                    ));
                }
            }
            let solids: Vec<_> = op.outputs.keys().filter(|k| !db.is_fluid(k)).collect();
            let feeds: BTreeSet<_> = op
                .inputs
                .keys()
                .filter(|k| !db.is_fluid(k))
                .cloned()
                .collect();
            if !sorted
                && !closed
                && (solids.len() > 1
                    || (op.outputs.len() > 1 && solids.is_empty() && !feeds.is_empty()))
            {
                issues.push(format!(
                    "joint outputs with solid ports require a dedicated cell for {r}"
                ));
            }
            for k in solids {
                edges
                    .entry(k.clone())
                    .or_default()
                    .extend(feeds.iter().cloned());
            }
        }
        if let Some(path) = solid_cycle(&edges).filter(|_| !closed) {
            issues.push(format!("solid return path needed for {path}"));
        }
        issues
    }
    pub fn input_index(&self, job: &Job) -> f64 {
        scalar(
            &self
                .inputs
                .iter()
                .map(|(item, q)| q * input_price(job, item))
                .sum(),
        )
    }
    pub fn score(&self, job: &Job, proof: &Value) -> f64 {
        if let Some(value) = proof["value"].as_f64() {
            return value;
        }
        if job.goal() == "inputs" {
            return self.input_index(job);
        }
        scalar(
            &self
                .operations
                .values()
                .map(|(op, q)| q * op.cost(job, job.goal()) / op.capacity(job.rules(), job.towers))
                .sum(),
        )
    }
    pub fn check_limits(&self, job: &Job) -> Answer<()> {
        let db = job.rules();
        let mut belts = 0;
        for (item, q) in &self.inputs {
            if job.exact_caps.get(item).is_some_and(|limit| q > limit) {
                return Err(format!("{item} 超过外部输入限额"));
            }
            if !db.is_fluid(item) {
                let minimum = ports(db, job.belts.input, item, q);
                belts += rounded_up(&(q*whole(2)/crate::linear::decimal(job.belts.input.rate(db,item))));
                if job.inlet_budget(item).is_some_and(|n| n < minimum)
                {
                    return Err(format!("{item} 至少需要 {minimum} 条满带"));
                }
            }
        }
        let belts=belts.div_ceil(2);
        if !job.best_effort
            && job
                .constraints
                .get("max_input_belts")
                .and_then(Value::as_f64)
                .is_some_and(|n| n < belts as f64)
        {
            return Err(format!("至少需要 {belts} 条输入传送带"));
        }
        Ok(())
    }

    fn materials(&self, job: &Job) -> Value {
        let db = job.rules();
        let mut rows = Map::new();
        for (item, quantity) in &self.inputs {
            let mut consumers = Rates::new();
            let mut suppliers = Rates::new();
            for (op, n) in self.operations.values() {
                if let Some(q) = op.inputs.get(item) {
                    consumers.insert(op.recipe.clone(), scalar(&(n * q)));
                }
                if let Some(q) = op.outputs.get(item) {
                    suppliers.insert(op.recipe.clone(), scalar(&(n * q)));
                }
            }
            for node in &self.nodes.items {
                if let Some(q)=node.inputs_s.get(item){consumers.insert(node.id.clone(),*q);}
                if let Some(q)=node.outputs_s.get(item){suppliers.insert(node.id.clone(),*q);}
            }
            let mut info = json!({"rate_s":scalar(quantity),"exact":quantity.to_string(),"consumers_s":consumers});
            if !suppliers.is_empty() {
                info["internal_supply_s"] = json!(suppliers);
            }
            if !db.is_fluid(item) {
                let n = ports(db, job.belts.input, item, quantity);
                let capacity = job.belts.input.rate(db, item) as u64;
                let total = whole(n) * whole(capacity);
                info["belt_capacity"] = json!(capacity);
                info["minimum_belts"] = json!(n);
                info["minimum_lanes"]=json!(rounded_up(&(quantity*whole(2)/whole(capacity))));
                info["utilization"] = json!(scalar(&(quantity / &total)));
                info["free_s"] = json!(scalar(&(total - quantity)));
            }
            rows.insert(item.clone(), info);
        }
        json!(rows)
    }
    pub fn summary(&self, job: &Job, site: &str) -> Value {
        let db = job.rules();
        let mut operations = Map::new();
        let mut minimum = self.nodes.items.iter().map(|v|u64::from(v.count)).sum::<u64>();
        for (name, (op, n)) in &self.operations {
            let recipe = &db.recipes[name];
            let capacity = op.capacity(db, job.towers);
            let count = rounded_up(&(n / &capacity));
            minimum = minimum.saturating_add(count);
            let mut detail = json!({
                "building":op.machine,
                "productivity_modules":op.prod,
                "speed_modules":op.speed,
                "empty_slots":db.machines[&op.machine].slots-op.prod-op.speed,
                "crafts_s":scalar(n),"factor":scalar(&op.factor),
                "minimum_machines":count,"nominal_crafts_s":scalar(&capacity),
                "inputs":scaled(&op.inputs,n),"outputs":scaled(&op.outputs,n),"net_s":scaled(&op.net,n),
            });
            if let Some((item, amount)) = &op.fuel {
                detail["fuel"] = json!({"item":item,"rate_s":scalar(&(amount*n)),"per_craft":scalar(amount),"towers":if op.beacons {job.towers} else {0}});
            }
            if recipe.random() {
                detail["expected_output"] = json!(true);
            }
            if !recipe.ignored_by_productivity.is_empty() {
                detail["excluded_per_craft"] = json!(recipe.ignored_by_productivity);
            }
            operations.insert(name.clone(), detail);
        }
        let mut summary=json!({"game":job.game,"version":db.version,"surface":site,"levels":job.levels,"quality":job.quality,"modules":job.modules,
            "towers":job.towers,"beacons":job.beacons,"machine_modules":job.machine_modules,"fill_machine_slots":job.fill_machine_slots,"alternatives":job.recipes,
            "targets":floats(&self.targets),"inputs":floats(&self.inputs),
            "materials":self.materials(job),"startup_blocked":self.blocked(self.inputs.keys().cloned().collect()),
            "surplus_s":floats(&self.surplus),"minimum_machines":minimum,"operations":operations});
        if !self.nodes.items.is_empty(){
            summary["nodes"]=json!(self.nodes.items);
            let cargo=super::nodes::shipments(&self.nodes.items);
            if !cargo.is_empty(){summary["orbital_exports_s"]=json!(cargo)}
            if let Some(power)=&self.nodes.power {
                summary["power"]=json!(power);
                summary["targets"]["electricity"]=json!(power.target_mw);
            }
        }
        summary
    }

    /// A 3×3 beacon reaches at most twelve non-overlapping recipient pads.
    /// A direct inserter can satisfy one output role and one input role.
    pub fn lower_bound(&self, job: &Job) -> Answer<Value> {
        let db = job.rules();
        let mut production = whole(self.nodes.footprint());
        let mut per_recipe = Map::new();
        for (name, (op, rate)) in &self.operations {
            let size = db.machines[&op.machine].size as usize;
            if op.machine == "recycler" {
                // A recycler can eject into a belt without an output arm.
                // Ignore beacon area and allow every transmission count here.
                let area = crate::board::dimensions(&op.machine, 0).area() as usize;
                let max = if op.beacons {
                    db.beacon.profile.len()
                } else {
                    0
                };
                let (bound, towers) = (0..=max)
                    .map(|t| (whole(area) * rate / op.capacity(db, t), t))
                    .min()
                    .unwrap();
                per_recipe.insert(
                    name.clone(),
                    json!({"area":scalar(&bound),"beacons":towers}),
                );
                production += bound;
                continue;
            }
            if size < 3 && op.beacons {
                return Err("面积松弛需要至少三格宽的生产设备".into());
            }
            let maximum = if op.beacons {
                db.beacon.profile.len().min(4 + 4 * (size + 2).div_ceil(3))
            } else {
                0
            };
            let ends = [&op.inputs, &op.outputs]
                .iter()
                .filter(|items| items.keys().any(|k| !db.is_fluid(k)))
                .count();
            let (area, towers) = (0..=maximum)
                .map(|t| {
                    let tiles = whole(size * size) + frac(9 * t as i64, 12) + frac(ends as i64, 2);
                    (tiles * rate / op.capacity(db, t), t)
                })
                .min()
                .unwrap();
            per_recipe.insert(name.clone(), json!({"area":scalar(&area),"beacons":towers}));
            production += area;
        }
        let sources=self.inputs.iter().map(|(k,q)|{
            if db.is_fluid(k){2}else{rounded_up(&(q*whole(2)/crate::linear::decimal(job.belts.input.rate(db,k))))}
        }).sum::<u64>().div_ceil(2);
        let mut sinks = 0;
        let mut solids = 0;
        for (k, q) in self.outlets() {
            if job.recycle.contains(&k) || (job.recycle_overflow && !job.per_min.contains_key(&k)) {
                continue;
            }
            let n = ports(db, job.effective_belts().output, &k, &q);
            sinks += n;
            if !db.is_fluid(&k) {
                solids += n;
            }
        }
        let low = sources.max(sinks).max(1);
        let grid = if job.platform() {
            0
        } else {
            job.grid_size()?.pow(2)
        };
        let core = rounded_up(&production) + grid + solids;
        let best = if job.connected() {
            connected_bound(low, core)
        } else {
            low.max(core)
        };
        Ok(
            json!({"area":best,"fractional_production":scalar(&production),"minimum_interface":low,"per_recipe":per_recipe}),
        )
    }
}

/// Connected roboports cover a 110-tile span plus 50 per additional port.
/// Skip heights that cannot reduce the number of columns at the current span.
fn connected_bound(low: u64, core: u64) -> u64 {
    let mut best = u64::MAX;
    let mut height = low;
    while height <= low.max(core) && height < best {
        let mut width = core.div_ceil(height);
        let total = loop {
            let count = 1 + width.max(height).saturating_sub(110).div_ceil(50);
            let required = core + 16 * count;
            let columns = required.div_ceil(height);
            if columns <= width {
                break required;
            }
            width = columns;
        };
        best = best.min(width * height);
        if width <= 1 {
            break;
        }
        let relaxed = core + 16 * (1 + height.saturating_sub(110).div_ceil(50));
        let lower = if height >= width { total } else { relaxed };
        height = (height + 1).max(lower.div_ceil(width - 1));
    }
    best
}
