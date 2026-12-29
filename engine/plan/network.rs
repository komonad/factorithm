//! Coupled surface balances. Shipping columns consume at their origin and
//! supply the same material at their destination. Limits are rocket rates.

use super::balance::{select, Columns, Ledger};
use super::equipment::{input_price, Scope, Setup};
use super::job::amount;
use super::report::floats;
use super::{Amounts, Answer, Job};
use crate::catalog::{data, Map, Rates};
use crate::linear::{decimal, frac, rounded_up, scalar, whole, Program, Terms, Q};
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

type Node = (String, String);
type Lane = (String, String);

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Shipment {
    origin: String,
    destination: String,
    item: String,
}
impl Shipment {
    fn lane(&self) -> Lane {
        (self.origin.clone(), self.destination.clone())
    }
    fn column(&self) -> BTreeMap<Node, Q> {
        BTreeMap::from([
            ((self.origin.clone(), self.item.clone()), -Q::one()),
            ((self.destination.clone(), self.item.clone()), Q::one()),
        ])
    }
}
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Craft(Node),
    Ship(Shipment),
}

struct Route {
    duration: Q,
    limit: Option<Q>,
    eligible: usize,
}
#[derive(Default)]
struct Routes {
    cargo: BTreeMap<Shipment, Option<u64>>,
    lanes: BTreeMap<Lane, Route>,
}

fn fields<'a>(
    value: &'a Value,
    names: &[&str],
    kind: &str,
) -> Answer<&'a serde_json::Map<String, Value>> {
    let obj = value
        .as_object()
        .ok_or_else(|| format!("{kind} 应为对象"))?;
    if let Some(k) = obj.keys().find(|k| !names.contains(&k.as_str())) {
        return Err(format!("未知 {kind} 参数 {k}"));
    }
    Ok(obj)
}

fn sites(data: &Value) -> Answer<Map<Job>> {
    let root = fields(
        data,
        &[
            "levels",
            "expected",
            "byproducts",
            "build_prices",
            "machine_modules",
            "fill_machine_slots",
            "beacons",
            "inserters",
            "belts",
            "furnace_fuel",
            "sites",
            "routes",
            "objective",
        ],
        "network",
    )?;
    let sites = root
        .get("sites")
        .and_then(Value::as_object)
        .filter(|t| !t.is_empty())
        .ok_or("sites 需要至少一个地表")?;
    let mut jobs = Map::new();
    for (site, options) in sites {
        let requested = fields(
            options,
            &[
                "per_min",
                "raw",
                "recipes",
                "buildings",
                "productivity_modules",
                "speed_modules",
                "machine_modules",
                "fill_machine_slots",
                "beacons",
                "inserters",
                "belts",
                "furnace_fuel",
                "equipment",
                "quality",
                "modules",
                "input_limits_s",
                "input_prices",
            ],
            "site",
        )?;
        let mut local = json!({"surface":site,"per_min":{},"raw":[]});
        for k in [
            "levels",
            "expected",
            "byproducts",
            "build_prices",
            "machine_modules",
            "fill_machine_slots",
            "beacons",
            "inserters",
            "belts",
            "furnace_fuel",
        ] {
            if let Some(v) = root.get(k) {
                local[k] = v.clone();
            }
        }
        local.as_object_mut().unwrap().extend(requested.clone());
        jobs.insert(site.clone(), Job::from_value(local, true)?);
    }
    if jobs.values().all(|j| j.per_min.is_empty()) {
        return Err("至少一个地表应有 per_min 目标".into());
    }
    Ok(jobs)
}

fn nonnegative(v: &Value) -> Answer<Q> {
    let q = amount(v)?;
    if q.is_negative() || !scalar(&q).is_finite() {
        return Err("运输时间和容量应为非负数".into());
    }
    Ok(q)
}

pub fn payload(item: &str) -> Answer<u64> {
    let db = data();
    let cargo = db
        .cargo
        .get(item)
        .ok_or_else(|| format!("不可运输的物品 {item}"))?;
    let by_mass = (whole(db.rocket.weight) / decimal(cargo.weight))
        .floor()
        .to_integer()
        .to_u64()
        .unwrap_or(u64::MAX);
    let capacity = by_mass.min(db.rocket.slots * cargo.stack);
    if capacity == 0 {
        return Err(format!("{item} exceeds the payload of a rocket"));
    }
    Ok(capacity)
}

impl Routes {
    fn parse(graph: &Value, jobs: &Map<Job>) -> Answer<Self> {
        let mut out = Routes::default();
        let Some(links) = graph.get("routes") else {
            return Ok(out);
        };
        let db = data();
        let materials = db.materials();
        for entry in links.as_array().ok_or("routes 必须为数组")? {
            let route = fields(
                entry,
                &["from", "to", "items", "travel_s", "launches_per_min"],
                "route",
            )?;
            let endpoint = |k: &str| -> Answer<String> {
                route
                    .get(k)
                    .and_then(Value::as_str)
                    .filter(|s| jobs.contains_key(*s))
                    .map(str::to_owned)
                    .ok_or_else(|| format!("航线 {k} 需要 sites 中的地表"))
            };
            let a = endpoint("from")?;
            let b = endpoint("to")?;
            if a == b {
                return Err("航线两端必须是不同地表".into());
            }
            let pair = (a.clone(), b.clone());
            if out.lanes.contains_key(&pair) {
                return Err(format!("重复航线 {a} → {b}"));
            }
            let orbital = a == "space-platform";
            let duration = route
                .get("travel_s")
                .map(nonnegative)
                .transpose()?
                .unwrap_or_default();
            let limit = route
                .get("launches_per_min")
                .map(nonnegative)
                .transpose()?
                .map(|n| n / whole(60));
            if orbital && limit.is_some() {
                return Err("rocket launch limits do not apply to orbital drops".into());
            }
            let automatic = route.get("items").is_none_or(|v| v == "auto");
            let items = if automatic {
                db.cargo
                    .keys()
                    .filter(|k| materials.contains(k.as_str()) && !db.is_fluid(k))
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                route["items"]
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or("航线 items 需要 auto 或非空物品列表")?
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned).ok_or("货物必须是物品名"))
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut eligible = 0;
            let ticks = rounded_up(&(&duration * whole(60)));
            for item in items {
                if db.is_fluid(&item) || !materials.contains(item.as_str()) {
                    return Err(format!("expected a shippable solid item, got {item}"));
                }
                if db
                    .spoil_ticks
                    .get(&item)
                    .is_some_and(|&life| life > 0 && ticks >= life)
                {
                    if automatic {
                        continue;
                    }
                    return Err(format!(
                        "{item} spoils before arrival on {b} even at full freshness"
                    ));
                }
                let capacity = if orbital {
                    None
                } else {
                    match payload(&item) {
                        Ok(n) => Some(n),
                        Err(_) if automatic => continue,
                        Err(e) => return Err(e),
                    }
                };
                let leg = Shipment {
                    origin: a.clone(),
                    destination: b.clone(),
                    item,
                };
                if out.cargo.insert(leg.clone(), capacity).is_some() {
                    return Err(format!("重复货物 {} 从 {a} 到 {b}", leg.item));
                }
                eligible += 1;
            }
            out.lanes.insert(
                pair,
                Route {
                    duration,
                    limit,
                    eligible,
                },
            );
        }
        Ok(out)
    }
}

fn active(
    scopes: &Map<Scope<'_>>,
    routes: &Routes,
    targets: &BTreeMap<Node, Q>,
) -> Answer<BTreeSet<Step>> {
    let mut columns = Columns::new();
    let mut raw = BTreeSet::new();
    let mut terminals = BTreeSet::new();
    for (site, scope) in scopes {
        for k in &scope.raw {
            let key = (site.clone(), k.clone());
            raw.insert(key.clone());
            if !scope.job.recipes.contains_key(k) {
                terminals.insert(key);
            }
        }
        for name in scope.choices.keys() {
            for (index, route) in scope.routes(name).into_iter().enumerate() {
                let net = route
                    .into_iter()
                    .map(|(k, q)| ((site.clone(), k), q))
                    .collect();
                columns.insert((Step::Craft((site.clone(), name.clone())), index), net);
            }
        }
    }
    for leg in routes.cargo.keys() {
        columns.insert((Step::Ship(leg.clone()), 0), leg.column());
    }
    select(
        columns,
        &raw,
        &terminals,
        &targets.keys().cloned().collect(),
        false,
        |_, _| None,
        |(c, _)| matches!(c, Step::Ship(_)),
    )
    .map(|active| active.into_iter().map(|(step, _)| step).collect())
    .map_err(|(site, k)| format!("no local or shipping route for {k} on {site}"))
}

#[derive(Default)]
struct Allocation {
    operations: Vec<(String, Setup, usize)>,
    purchased: BTreeMap<Node, usize>,
    transfers: BTreeMap<Shipment, usize>,
    exports: BTreeMap<Node, usize>,
}

fn allocate(
    scopes: &Map<Scope<'_>>,
    routes: &Routes,
    objective: &str,
) -> Answer<(Allocation, crate::linear::Solution)> {
    let mut targets = BTreeMap::new();
    for (site, scope) in scopes {
        for (item, q) in &scope.job.exact_rates {
            targets.insert((site.clone(), item.clone()), q.clone());
        }
    }
    let selected = active(scopes, routes, &targets)?;
    let mut program = Program::default();
    let mut cols = Allocation::default();
    let mut groups = Vec::new();
    let mut balances = BTreeMap::<Node, Terms>::new();
    let mut capacity = BTreeMap::<Lane, Terms>::new();
    let mut primary = Terms::new();
    let mut joint = BTreeSet::new();
    for key in selected {
        match key {
            Step::Ship(leg) => {
                let factor = routes.cargo[&leg].map_or_else(Q::zero, |n| Q::one() / whole(n));
                let i = program.variable(scalar(&factor) + 1e-6, None, false);
                if !factor.is_zero() {
                    capacity
                        .entry(leg.lane())
                        .or_default()
                        .insert(i, factor.clone());
                    if objective == "launches" {
                        primary.insert(i, factor);
                    }
                }
                for (k, q) in leg.column() {
                    balances.entry(k).or_default().insert(i, q);
                }
                cols.transfers.insert(leg, i);
            }
            Step::Craft((site, name)) => {
                let scope = &scopes[&site];
                let outputs = &scope.choices[&name].outputs;
                if scope.job.byproducts && outputs.len() > 1 {
                    joint.extend(outputs.keys().map(|k| (site.clone(), k.clone())));
                }
                let mut group = Vec::new();
                for v in scope.variants(&name, true, objective) {
                    let i = program.variable(1. / scalar(&v.speed) + 1e-6, None, false);
                    if matches!(objective, "cost" | "machines" | "area") {
                        primary.insert(i, v.price / v.speed);
                    }
                    for (k, q) in &v.setup.net {
                        balances
                            .entry((site.clone(), k.clone()))
                            .or_default()
                            .insert(i, q.clone());
                    }
                    group.push(i);
                    cols.operations.push((site.clone(), v.setup, i));
                }
                if group.len() > 1 {
                    groups.push(group);
                }
            }
        }
    }
    for (site, scope) in scopes {
        for item in scope.job.raw.iter().flatten() {
            let key = (site.clone(), item.clone());
            if !balances.contains_key(&key) && !targets.contains_key(&key) {
                continue;
            }
            let price = input_price(scope.job, item);
            let i = program.variable(
                scalar(&(&price + frac(1, 1_000_000))),
                scope.job.exact_caps.get(item).cloned(),
                false,
            );
            if objective == "inputs" {
                primary.insert(i, price);
            }
            balances.entry(key.clone()).or_default().insert(i, Q::one());
            cols.purchased.insert(key, i);
        }
    }
    for key in joint {
        if let Some(row) = balances.get_mut(&key) {
            let i = program.variable(1e-4, None, false);
            row.insert(i, -Q::one());
            cols.exports.insert(key, i);
        }
    }
    if let Some((site, item)) = targets.keys().find(|k| !balances.contains_key(*k)) {
        return Err(format!("no supplier for {item} on {site}"));
    }
    for (k, row) in balances {
        program.equal(row, targets.remove(&k).unwrap_or_default());
    }
    for (lane, row) in capacity {
        if let Some(limit) = &routes.lanes[&lane].limit {
            program.at_most(row, limit.clone());
        }
    }
    let solution = program.minimize(&groups, primary)?;
    Ok((cols, solution))
}

/// Freeze physical setup choices and replay each local job against the exact
/// joint rates. The caller can safely schedule only the reproducible jobs.
fn local_job(ledger: &Ledger, job: &Job, site: &str) -> (Option<Value>, Vec<String>) {
    let mut issues = ledger.issues(job, site);
    if ledger.operations.is_empty() {
        return (None, issues);
    }
    if ledger.targets.is_empty() {
        issues.push("site has no net product outlet".into());
    }
    if !issues.is_empty() {
        return (None, issues);
    }
    let mut providers = Map::<Vec<String>>::new();
    let mut buildings = Map::new();
    let mut modules = Map::new();
    let mut speed = Map::new();
    for (op, _) in ledger.operations.values() {
        for (k, q) in &op.net {
            if q.is_positive() {
                providers
                    .entry(k.clone())
                    .or_default()
                    .push(op.recipe.clone());
            }
        }
        buildings.insert(op.recipe.clone(), op.machine.clone());
        modules.insert(op.recipe.clone(), op.prod);
        if job.machine_modules && (op.prod + op.speed < job.rules().machines[&op.machine].slots
            || !job.fill_machine_slots && op.speed > 0) {
            speed.insert(op.recipe.clone(), op.speed);
        }
    }
    let mixed = providers.iter().any(|(k, recipes)| {
        !job.rules().is_fluid(k) && (recipes.len() > 1 || ledger.inputs.contains_key(k))
    });
    let recipes: Map<_> = providers
        .into_iter()
        .filter(|(_, v)| v.len() == 1)
        .map(|(k, v)| (k, v[0].clone()))
        .collect();
    let rates: Map<_> = ledger
        .targets
        .iter()
        .map(|(k, n)| (k.clone(), (n * whole(60)).to_string()))
        .collect();
    let mut spec = json!({"per_min":rates,"raw":ledger.inputs.keys().collect::<Vec<_>>(),
        "buildings":buildings,"productivity_modules":modules});
    if !job.beacons {
        spec["beacons"] = json!(false);
    }
    if !job.machine_modules {
        spec["machine_modules"] = json!(false);
    }
    if !job.fill_machine_slots {
        spec["fill_machine_slots"] = json!(false);
    }
    if !speed.is_empty() {
        spec["speed_modules"] = json!(speed);
    }
    if !recipes.is_empty() {
        spec["recipes"] = json!(recipes);
    }
    if site != "nauvis" {
        spec["surface"] = json!(site);
    }
    if let Some(kinds) = job.inserters.restriction() {
        spec["inserters"] = json!(kinds);
    }
    if let Some(level) = job.inserter_capacity_level {
        spec["inserter_capacity_level"] = json!(level);
        spec["belt_stack_size"] = json!(job.belt_stack_size);
    }
    if job.belts != crate::belts::Belts::default() {
        spec["belts"] = json!(job.belts);
    }
    if let Some(fuel) = &job.furnace_fuel {
        spec["furnace_fuel"] = json!(fuel);
    }
    if job.quality != crate::quality::Quality::default() {
        spec["quality"] = json!(job.quality);
    }
    if job.modules != crate::quality::Modules::uniform(job.quality.modules) {
        spec["modules"] = json!(job.modules);
    }
    if job.levels != job.default_levels() {
        spec["levels"] = json!(job.levels);
    }
    if !ledger.surplus.is_empty() {
        spec["byproducts"] = json!(true);
    }
    if mixed {
        spec["planner"] = json!("auto");
        spec["objective"] = json!("inputs");
        spec["input_limits_s"] = json!(ledger
            .inputs
            .iter()
            .map(|(k, q)| (k.clone(), q.to_string()))
            .collect::<Map<_>>());
    }
    let replay = || -> Answer<Ledger> {
        let job = Job::from_value(spec.clone(), false)?;
        let planned = Scope::new(&job, site)?.solve()?.ledger;
        planned.check_limits(&job)?;
        Ok(planned)
    };
    match replay() {
        Err(msg) => (None, vec![msg]),
        Ok(other) => {
            let same = other.operations.len() == ledger.operations.len()
                && other
                    .operations
                    .iter()
                    .all(|(r, (_, n))| ledger.operations.get(r).is_some_and(|(_, m)| m == n));
            if same && other.inputs == ledger.inputs && other.surplus == ledger.surplus {
                (Some(spec), issues)
            } else {
                (
                    None,
                    vec!["local planning did not reproduce the joint recipe rates".into()],
                )
            }
        }
    }
}

#[derive(Default)]
struct Site {
    ledger: Ledger,
    imports: Amounts,
    exports: Amounts,
    purchased: Amounts,
}

fn startup(sites: &Map<Site>, shipments: &[Shipment]) -> Map<Map<Rates>> {
    let mut have: Map<_> = sites
        .iter()
        .map(|(k, s)| {
            (
                k.clone(),
                s.ledger.available(s.purchased.keys().cloned().collect()),
            )
        })
        .collect();
    loop {
        let mut changed = BTreeSet::new();
        for leg in shipments {
            if have[&leg.origin].contains(&leg.item)
                && have
                    .get_mut(&leg.destination)
                    .unwrap()
                    .insert(leg.item.clone())
            {
                changed.insert(leg.destination.clone());
            }
        }
        if changed.is_empty() {
            break;
        }
        for site in changed {
            let goods = have.remove(&site).unwrap();
            have.insert(site.clone(), sites[&site].ledger.available(goods));
        }
    }
    have.into_iter()
        .filter_map(|(k, initial)| {
            let blocked = sites[&k].ledger.blocked(initial);
            (!blocked.is_empty()).then_some((k, blocked))
        })
        .collect()
}

fn report(
    jobs: &Map<Job>,
    objective: &str,
    routes: &Routes,
    columns: Allocation,
    solution: crate::linear::Solution,
    generate: bool,
) -> Answer<Value> {
    let values = solution.rates;
    let mut sites: Map<Site> = jobs.keys().map(|k| (k.clone(), Site::default())).collect();
    let mut launches = BTreeMap::<Lane, Q>::new();
    let mut legs = Vec::new();
    let mut shipments = Vec::new();
    for ((site, k), i) in columns.purchased {
        if !values[i].is_zero() {
            sites
                .get_mut(&site)
                .unwrap()
                .purchased
                .insert(k, values[i].clone());
        }
    }
    for ((site, k), i) in columns.exports {
        if !values[i].is_zero() {
            sites
                .get_mut(&site)
                .unwrap()
                .ledger
                .surplus
                .insert(k, values[i].clone());
        }
    }
    let variants = columns.operations.len();
    for (site, op, i) in columns.operations {
        if values[i].is_zero() {
            continue;
        }
        if sites
            .get_mut(&site)
            .unwrap()
            .ledger
            .operations
            .insert(op.recipe.clone(), (op, values[i].clone()))
            .is_some()
        {
            return Err("同一条路线使用多种互斥设备".into());
        }
    }
    for (leg, i) in columns.transfers {
        let q = &values[i];
        if q.is_zero() {
            continue;
        }
        let item = &leg.item;
        *sites
            .get_mut(&leg.destination)
            .unwrap()
            .imports
            .entry(item.clone())
            .or_default() += q;
        *sites
            .get_mut(&leg.origin)
            .unwrap()
            .exports
            .entry(item.clone())
            .or_default() += q;
        let lane = &routes.lanes[&leg.lane()];
        let per_launch = routes.cargo[&leg];
        let rate = per_launch.map_or_else(Q::zero, |n| q / whole(n));
        *launches.entry(leg.lane()).or_default() += &rate;
        let minutes = q * whole(60);
        let ticks = rounded_up(&(&lane.duration * whole(60)));
        let mut shipment = json!({"origin":leg.origin,"destination":leg.destination,"item":item,
            "travel_s":scalar(&lane.duration),"travel_ticks":ticks,"per_min":scalar(&minutes),"exact_per_min":minutes.to_string(),
            "per_launch":per_launch,"launches_per_min":scalar(&(rate*whole(60)))});
        if let Some(&life) = data().spoil_ticks.get(item).filter(|&&n| n > 0) {
            shipment["max_remaining_freshness"] = json!(1. - ticks as f64 / life as f64);
        }
        shipments.push(shipment);
        legs.push(leg);
    }
    let mut records = Map::new();
    for (name, site) in &mut sites {
        let job = &jobs[name];
        let ledger = &mut site.ledger;
        let mut net = job.exact_rates.clone();
        for (k, q) in &site.exports {
            *net.entry(k.clone()).or_default() += q;
        }
        for (k, q) in site.purchased.iter().chain(&site.imports) {
            *net.entry(k.clone()).or_default() -= q;
        }
        for (k, q) in net {
            if q.is_positive() {
                ledger.targets.insert(k, q);
            } else if q.is_negative() {
                ledger.inputs.insert(k, -q);
            }
        }
        ledger.check()?;
        let (spec, issues) = local_job(ledger, job, name);
        let mut record = json!({
            "demand_s":floats(&job.exact_rates),"purchased_s":floats(&site.purchased),
            "imports_s":floats(&site.imports),"exports_s":floats(&site.exports),
            "production":ledger.summary(job,name),"layout_limitations":issues,"job":spec,
        });
        if generate {
            if let Some(job) = spec {
                match crate::generate(&job.to_string()) {
                    Ok(text) => {
                        record["result"] = serde_json::from_str(&text)
                            .map_err(|e| format!("布局输出格式错误 {e}"))?
                    }
                    Err(e) => record["layout_error"] = json!(e),
                }
            }
        }
        records.insert(name.clone(), record);
    }
    let route_summary=routes.lanes.iter().map(|(lane,r)|{
        let launched=launches.get(lane).cloned().unwrap_or_default();
        json!({"origin":lane.0,"destination":lane.1,"eligible_items":r.eligible,
            "launches_per_min":scalar(&(launched*whole(60))),"limit_per_min":r.limit.as_ref().map(|v|scalar(&(v*whole(60))))})
    }).collect::<Vec<_>>();
    let total: Q = launches.values().cloned().sum();
    Ok(
        json!({"objective":objective,"value":scalar(&solution.value),"engine":"Rust LP",
        "version":data().version,"variants":variants,"launches_per_min":scalar(&(total*whole(60))),
        "shipments":shipments,"startup_blocked":startup(&sites,&legs),"routes":route_summary,"sites":records}),
    )
}

pub fn network(config: &str, generate: bool) -> Answer<String> {
    let graph: Value = serde_json::from_str(config.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("运输网络格式错误 {e}"))?;
    let jobs = sites(&graph)?;
    let objective = graph
        .get("objective")
        .map_or(Some("launches"), Value::as_str)
        .ok_or("运输网络目标应为字符串")?;
    if !matches!(
        objective,
        "launches" | "inputs" | "machines" | "cost" | "area"
    ) {
        return Err(format!("未知运输网络目标 {objective}"));
    }
    let routes = Routes::parse(&graph, &jobs)?;
    let scopes = jobs
        .iter()
        .map(|(k, j)| Ok((k.clone(), Scope::new(j, k)?)))
        .collect::<Answer<Map<_>>>()?;
    let (columns, solution) = allocate(&scopes, &routes, objective)?;
    Ok(report(&jobs, objective, &routes, columns, solution, generate)?.to_string())
}
