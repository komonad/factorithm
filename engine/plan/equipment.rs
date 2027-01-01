use super::{Amounts, Answer, Job};
use crate::catalog::{Catalog, Map, Rates};
use crate::linear::{decimal, frac, whole, Q};
use crate::quality::{Grade, Modules, Quality};
use num_traits::{One, Signed, Zero};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(Deserialize)]
struct PriceTable {
    unit: Rates,
    quality: Rates,
}

fn price(job: &Job, name: &str, grade: Grade) -> Q {
    static TABLE: OnceLock<PriceTable> = OnceLock::new();
    let db = TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../../resources/prices.json")).expect("price table")
    });
    let grade = grade.name();
    if let Some(v) = job.build_prices.get(&format!("{name}@{grade}")) {
        return decimal(*v);
    }
    let base = job
        .build_prices
        .get(name)
        .or_else(|| db.unit.get(name))
        .copied()
        .unwrap_or(1.);
    decimal(base) * decimal(db.quality[grade])
}

pub(super) fn input_price(job: &Job, name: &str) -> Q {
    job.input_prices
        .get(name)
        .copied()
        .map(decimal)
        .unwrap_or_else(|| default_price(name))
}
pub(super) fn default_price(name: &str) -> Q {
    match name {
        "molten-iron" | "molten-copper" | "crude-oil" => frac(1, 10),
        "water" => frac(1, 1000),
        _ => Q::one(),
    }
}

fn multiplier(db: &Catalog, grade: Grade) -> Q {
    Q::one() + frac(3, 10) * decimal(grade.level(db))
}

impl Job {
    /// None leaves spare slots available to the machine's sizing policy.
    pub(crate) fn speed_override(&self, recipe: &str) -> Option<usize> {
        if !self.machine_modules {
            return Some(0);
        }
        self.speed_modules.get(recipe).copied().or((!self.fill_machine_slots).then_some(0))
    }

    /// Reserve an explicit speed count before enumerating productivity.
    /// None excludes a machine that cannot fit the requested loadout.
    pub(super) fn max_prod(&self, recipe: &str, machine: &str) -> Option<usize> {
        let db = self.rules();
        let slots = if self.machine_modules {
            db.machines[machine].slots
        } else {
            0
        };
        let free = slots.checked_sub(self.speed_override(recipe).unwrap_or(0))?;
        Some(if db.recipes[recipe].prod { free } else { 0 })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Setup {
    quality: Quality,
    modules: Modules,
    pub recipe: String,
    pub machine: String,
    pub prod: usize,
    pub speed: usize,
    pub beacons: bool,
    pub factor: Q,
    pub inputs: Amounts,
    pub outputs: Amounts,
    pub net: Amounts,
    pub fuel: Option<(String, Q)>,
}

impl Setup {
    fn new(job: &Job, db: &Catalog, recipe: &str, machine: &str, prod: usize) -> Self {
        let r = &db.recipes[recipe];
        let m = &db.machines[machine];
        let speed = job.speed_override(recipe).unwrap_or(m.slots - prod);
        let research = db.bonus.get(recipe).map_or_else(Q::zero, |(key, v)| {
            decimal(*v) * whole(*job.levels.get(key).unwrap_or(&0))
        });
        let bonus =
            decimal(m.prod) + research + whole(prod) * decimal(job.modules.productivity_bonus(db));
        let factor = Q::one() + bonus.min(decimal(r.limit));
        let mut setup = Self {
            quality: job.quality,
            modules: job.modules,
            recipe: recipe.into(),
            machine: machine.into(),
            prod,
            speed,
            beacons: job.beacons && m.beacons,
            inputs: r
                .inputs
                .iter()
                .map(|(k, q)| (k.clone(), decimal(*q)))
                .collect(),
            outputs: r
                .outputs
                .iter()
                .map(|(k, q)| (k.clone(), r.output(k, *q, &factor)))
                .collect(),
            factor,
            net: Map::new(),
            fuel: None,
        };
        if let Some(fuel) = &m.burner {
            let (item, joules) = match job.furnace_fuel.as_ref().filter(|_| m.automatic) {
                Some(k) => (k, db.furnace_fuels[k]),
                None => (&fuel.item, fuel.joules),
            };
            let power = Q::one()
                + whole(prod) * decimal(db.modules[job.modules.productivity_id()]["consumption"])
                + whole(speed) * decimal(db.modules[job.modules.speed_id()]["consumption"])
                + setup.transmitted(db, job.towers)
                    * decimal(db.modules[job.modules.beacon_id()]["consumption"]);
            let amount = decimal(fuel.watts) * power.max(frac(1, 5))
                / decimal(joules)
                / decimal(fuel.effectivity)
                / setup.capacity(db, job.towers);
            *setup.inputs.entry(item.clone()).or_default() += &amount;
            setup.fuel = Some((item.clone(), amount));
        }
        setup.net = setup.outputs.clone();
        for (k, v) in &setup.inputs {
            *setup.net.entry(k.clone()).or_default() -= v;
        }
        setup.net.retain(|_, q| !q.is_zero());
        setup
    }
    fn transmitted(&self, db: &Catalog, towers: usize) -> Q {
        let b = &db.beacon;
        if towers > 0 && self.beacons {
            whole(towers)
                * decimal(b.slots)
                * (decimal(b.base)
                    + decimal(self.quality.beacons.level(db)) * decimal(b.per_quality))
                * decimal(b.profile[towers - 1])
        } else {
            Q::zero()
        }
    }
    pub fn capacity(&self, db: &Catalog, towers: usize) -> Q {
        let effect = Q::one()
            + whole(self.prod) * decimal(db.modules[self.modules.productivity_id()]["speed"])
            + whole(self.speed) * decimal(self.modules.speed_bonus(db))
            + self.transmitted(db, towers) * decimal(self.modules.beacon_bonus(db));
        effect.max(frac(1, 5))
            * multiplier(db, self.quality.machines)
            * decimal(db.machines[&self.machine].speed)
            / decimal(db.recipes[&self.recipe].time)
    }
    pub fn cost(&self, job: &Job, objective: &str) -> Q {
        let db = job.rules();
        let m = &db.machines[&self.machine];
        match objective {
            "cost" => {
                price(job, &self.machine, self.quality.machines)
                    + whole(self.prod)
                        * price(
                            job,
                            self.modules.productivity_id(),
                            self.modules.productivity.quality,
                        )
                    + whole(self.speed)
                        * price(job, self.modules.speed_id(), self.modules.speed.quality)
            }
            "area" => whole(m.size * (m.size + 7)),
            "ups" => {
                let r = &db.recipes[&self.recipe];
                let hands = r.inputs.iter().chain(&r.outputs).filter(|(item, _)| !db.is_fluid(item)).count();
                whole(1 + hands)
            }
            "arms" => whole(1 + db.recipes[&self.recipe].inputs.len()),
            _ => Q::one(),
        }
    }
}

pub(crate) struct Variant {
    pub setup: Setup,
    pub speed: Q,
    pub price: Q,
}

pub(crate) struct Scope<'a> {
    pub db: &'static Catalog,
    pub job: &'a Job,
    pub raw: BTreeSet<String>,
    pub(super) nodes: super::nodes::System,
    pub choices: Map<Setup>,
    pub options: Map<Vec<&'static str>>,
    pub excluded: Map<Vec<String>>,
}

impl<'a> Scope<'a> {
    pub fn new(job: &'a Job, site: &str) -> Answer<Self> {
        Self::at(job, site, false)
    }

    pub(super) fn at(job: &'a Job, site: &str, layout: bool) -> Answer<Self> {
        let db = job.rules();
        let mut options = Map::new();
        let mut choices = Map::new();
        let mut excluded = Map::new();
        let recovery = crate::salvage::recovery_paths(job, db, site);
        for (name, r) in &db.recipes {
            let mut machines = db.options(r, Some(site));
            let domain = job.equipment.get(name);
            if let Some(allowed) = domain {
                machines.retain(|&m| allowed.contains_key(m));
                let physical = |&m: &&str| {
                    let machine = &db.machines[m];
                    !machine.planning_only
                        && machine.burner.as_ref().is_none_or(|fuel| {
                            machine.automatic
                                || job.raw.as_ref().is_none_or(|raw| raw.contains(&fuel.item))
                        })
                };
                if layout && machines.iter().any(physical) {
                    machines.retain(physical);
                }
            }
            let requested = job.productivity_modules.get(name).copied().unwrap_or(0);
            let fits = |&m: &&str| job.max_prod(name, m).is_some_and(|max| requested <= max);
            if let Some(m) = job
                .buildings
                .get(name)
                .filter(|m| machines.contains(&m.as_str()))
            {
                if !fits(&m.as_str()) {
                    return Err(format!(
                        "{m} 执行 {name} 时无法安装指定的产能和速度插件，共有 {} 个插槽",
                        db.machines[m].slots
                    ));
                }
            }
            if !machines.is_empty() && !machines.iter().any(fits) {
                return Err(format!("{name} 没有能安装指定产能和速度插件的设备"));
            }
            machines.retain(fits);
            let reasons = db.exclusion_with_recovery(
                r,
                Some(site),
                job.expected,
                &machines,
                recovery.contains(name),
            );
            if !reasons.is_empty() {
                excluded.insert(name.clone(), reasons);
                continue;
            }
            let machine = match job.buildings.get(name) {
                Some(m) if machines.contains(&m.as_str()) => m.as_str(),
                Some(m) => return Err(format!("{m} cannot craft {name} on {site}")),
                None => db.preferred(&machines).unwrap(),
            };
            let max = job.max_prod(name, machine).unwrap();
            let prod = domain
                .and_then(|m| m[machine].last().copied())
                .or_else(|| job.productivity_modules.get(name).copied())
                .unwrap_or(if job.fill_machine_slots { max } else { 0 });
            if prod > max {
                return Err(format!(
                    "{machine} 执行 {name} 时最多可安装 {max} 个产能插件"
                ));
            }
            let setup = Setup::new(job, db, name, machine, prod);
            options.insert(name.clone(), machines);
            choices.insert(name.clone(), setup);
        }
        for name in job
            .recipes
            .values()
            .chain(job.buildings.keys())
            .chain(job.productivity_modules.keys())
            .chain(job.speed_modules.keys())
            .chain(job.equipment.keys())
        {
            if let Some(reasons) = excluded.get(name) {
                return Err(format!("{name}: {}", reasons.join(", ")));
            }
            if !choices.contains_key(name) {
                return Err(format!("未知配方 {name}"));
            }
        }
        for (item, r) in &job.recipes {
            if !choices[r].net.get(item).is_some_and(Signed::is_positive) {
                return Err(format!("{r} 无法净产出 {item}"));
            }
        }
        choices.retain(|r, step| {
            !step
                .net
                .iter()
                .any(|(k, q)| q.is_positive() && job.recipes.get(k).is_some_and(|v| v != r))
        });
        let nodes = super::nodes::System::compile(job, site)?;
        let mut raw = job.external();
        raw.extend(nodes.supplied.iter().cloned());
        Ok(Self {
            db,
            job,
            raw,
            nodes,
            choices,
            options,
            excluded,
        })
    }

    pub fn variants(&self, recipe: &str, automatic: bool, objective: &str) -> Vec<Variant> {
        let db = self.db;
        let base = &self.choices[recipe];
        let domain = self.job.equipment.get(recipe);
        let options = if domain.is_some() || (automatic && !self.job.buildings.contains_key(recipe))
        {
            self.options[recipe].clone()
        } else {
            vec![base.machine.as_str()]
        };
        let mut all = Vec::new();
        for &machine in &options {
            let max = self.job.max_prod(recipe, machine).unwrap();
            let pinned = !automatic || !self.job.fill_machine_slots || self.job.productivity_modules.contains_key(recipe);
            for prod in 0..=max {
                let legal =
                    domain.map_or(!pinned || prod == base.prod, |m| m[machine].contains(&prod));
                if !legal {
                    continue;
                }
                let setup = if machine == base.machine && prod == base.prod {
                    base.clone()
                } else {
                    Setup::new(self.job, db, recipe, machine, prod)
                };
                let price = setup.cost(self.job, objective);
                let speed = setup.capacity(db, self.job.towers);
                all.push(Variant {
                    setup,
                    speed,
                    price,
                });
            }
        }
        all.sort_by(|a, b| a.price.cmp(&b.price).then(b.speed.cmp(&a.speed)));
        let mut kept: Vec<Variant> = Vec::new();
        for variant in all {
            if !kept
                .iter()
                .any(|x| x.setup.net == variant.setup.net && x.speed >= variant.speed)
            {
                kept.push(variant);
            }
        }
        kept
    }

    /// A burner and an electric machine can execute the same recipe with
    /// different ingredient sets. Keep their routes separate until reachability
    /// is known. Identical material columns need only one reachability check.
    pub(super) fn routes(&self, recipe: &str) -> Vec<Amounts> {
        let mut routes = vec![self.choices[recipe].net.clone()];
        if self.job.equipment.contains_key(recipe) {
            for v in self.variants(recipe, false, "inputs") {
                if !routes.contains(&v.setup.net) {
                    routes.push(v.setup.net);
                }
            }
        }
        routes
    }

    pub fn explain(&self, item: &str) -> String {
        let active = self
            .choices
            .iter()
            .filter(|(_, op)| op.outputs.contains_key(item))
            .map(|(r, op)| {
                let inputs = op.inputs.keys().cloned().collect::<Vec<_>>().join(", ");
                format!("{r} ({}) needs {inputs}", op.machine)
            });
        let blocked = self
            .db
            .recipes
            .iter()
            .filter(|(_, r)| r.outputs.iter().any(|(k, _)| k == item))
            .filter_map(|(r, _)| {
                self.excluded
                    .get(r)
                    .map(|why| format!("{r}: {}", why.join(", ")))
            });
        let routes = active.chain(blocked).take(7).collect::<Vec<_>>();
        format!(
            "{} 无可用生产路径（{item}） {}",
            crate::catalog::label(item),
            routes.join(" / ")
        )
    }

    /// A generated single-stage request may leave its external sources unspecified.
    /// Explicit raw lists and the planning API preserve closed material boundaries.
    pub fn infer_inputs(&mut self) {
        let mut available = self.raw.clone();
        loop {
            let count = available.len();
            for p in self.choices.values() {
                if p.inputs.keys().all(|k| available.contains(k)) {
                    available.extend(p.outputs.keys().cloned());
                }
            }
            if available.len() == count {
                break;
            }
        }
        for item in self.job.per_min.keys() {
            self.raw.remove(item);
            if available.contains(item) && !self.job.external().contains(item) {
                continue;
            }
            if let Some(p) = self
                .choices
                .values()
                .filter(|p| p.net.get(item).is_some_and(Signed::is_positive))
                .min_by_key(|p| (&p.recipe != item, p.inputs.len(), &p.recipe))
            {
                self.raw.extend(
                    p.inputs
                        .keys()
                        .filter(|k| !available.contains(*k) && !self.job.per_min.contains_key(*k))
                        .cloned(),
                );
            }
        }
    }
}
