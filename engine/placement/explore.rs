//! Deterministic sampling of large shared-strip layouts. Each trial owns its
//! random stream, so revisiting a retained trial does not replay earlier draws.

use super::jitter::Twister;
use super::{layout, strips, Answer, Graph, Job, Placement, Plan};
use crate::catalog::data;
use crate::plan::EPS;
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub(crate) mod clearance;
pub(super) mod compaction;
mod envelope;
pub(crate) mod exchange;
pub(super) mod manifolds;
mod rewrite;
mod routes;
mod sample;
mod screen;
mod shape;
#[cfg(test)]
mod tests;
pub(crate) mod transport;
pub(crate) mod transfers;

pub(crate) fn large(job: &Job, plan: &Plan) -> bool {
    job.design.is_empty()
        && job.floor.keys().all(|k| k == "route_focus")
        && job.allocation.is_empty()
        && !data().heating.contains(&plan.surface)
        && plan.processes.len() >= 3
        && plan
            .processes
            .iter()
            .map(|p| (p.runs_s / p.capacity(job.towers) - EPS).ceil())
            .sum::<f64>()
            >= 48.
}

struct Stream(u64);

impl Stream {
    fn new(seed: u32, trial: usize) -> Self {
        Self((u64::from(seed) << 32) ^ trial as u64)
    }

    fn word(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut n = self.0;
        n = (n ^ (n >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        n = (n ^ (n >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((n ^ (n >> 31)) >> 32) as u32
    }

    fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * (f64::from(self.word()) / 4294967296.)
    }

    fn choose<T: Copy>(&mut self, values: &[T]) -> T {
        values[((u64::from(self.word()) * values.len() as u64) >> 32) as usize]
    }
}

// A distant pair on one inlet can force a run around several entire rows.
// Retry its commodity with the span of a closer, capacity-compatible tap.
pub(crate) fn local_supply(
    job: &Job,
    plan: &Plan,
    b: &crate::board::Board,
    links: &[crate::fabric::Link],
) -> Option<Job> {
    if job.floor.get("spatial_inputs")?.as_bool() != Some(true)
        || job.floor.contains_key("source_span")
        || !crate::fabric::lanes::flexible_feeds(job)
    {
        return None;
    }
    let mut best = None;
    crate::report::detour::runs(b, |first, _, extra| {
        if extra < 24 {
            return;
        }
        let Some(l) = links.iter().find(|l| {
            l.from.next() == first
                && plan.inputs_s.contains_key(&l.item)
                && b.get(l.from.p)
                    .is_some_and(|e| e.name.ends_with("splitter"))
        }) else {
            return;
        };
        let room = job.belts.input.rate(data(), &l.item) * 0.93 - l.rate;
        let span = links
            .iter()
            .filter(|other| {
                other.item == l.item
                    && other.to.p != l.to.p
                    && other.rate <= room + EPS
                    && b.get(other.to.p)
                        .is_some_and(|e| e.name.ends_with("transport-belt"))
            })
            .map(|other| (l.to.p.1 - other.to.p.1).abs())
            .min();
        if let Some(n) = span.filter(|&n| n < (l.to.p.1 - l.from.p.1).abs()) {
            let next = (extra, std::cmp::Reverse(n), l.item.as_str());
            if best.is_none_or(|v| next > v) {
                best = Some(next);
            }
        }
    });
    let (_, std::cmp::Reverse(span), item) = best?;
    let mut cfg = job.clone();
    cfg.floor.insert("source_span".into(), json!({(item):span}));
    Some(cfg)
}

fn area_only(job: &Job) -> bool {
    match job.optimize.as_slice() {
        [] => matches!(
            job.objective.as_str(),
            "area" | "machine_occupancy" | "non_routing_occupancy" | "manhattan_hull"
        ),
        [key] => [
            "area",
            "machine_occupancy",
            "non_routing_occupancy",
            "manhattan_hull",
        ]
        .iter()
        .any(|k| key == k || key.get(*k).and_then(Value::as_f64) == Some(0.)),
        _ => false,
    }
}

fn prefers(job: &Job, key: &str) -> bool {
    let selected =
        |k: &str| job.objective == k || job.optimize.iter().any(|o| o == k || o.get(k).is_some());
    selected(key)
        || (key == "area"
            && (job.objective == "compact" || selected("machine_occupancy") || job.envelope()))
}

mod refine;
pub(crate) use refine::Refinement;

fn policy(job: &Job, trial: usize, r: &mut Stream) -> Job {
    let mut candidate = job.clone();
    let focus = prefers(job, "area") || prefers(job, "occupancy");
    let conservative = trial % 3 != 2;
    let station = if sample::aligned(job) {
        sample::pole(job) as usize
    } else {
        0
    };
    let towers = if job.update_priority() {
        job.towers.min([8, 10, 7, 12][trial % 4])
    } else {
        job.towers.min((if conservative { 7 } else { 8 }) - station)
    };
    let single = !job.beacons
        && !crate::inserters::allowed(crate::board::STACK)
        && crate::inserters::allowed(crate::inserters::LONG);
    let objective = match job.objective.as_str() {
        _ if job.update_priority() => "ups",
        _ if single && trial % 5 != 4 => "cost",
        "balanced" if focus => "area",
        "arms" | "cost" | "inputs" => job.objective.as_str(),
        _ if focus => "area",
        _ => "arms",
    };
    let design = json!({
        "shared":true,"objective":objective,
        "fold":true,"star":true,
        "pair":true,"pair_bus":trial%5!=4,"independent_feeds":trial%7!=6,
        "individual":true,"pool_capacity":true,
        "reserve":r.choose(&[0.06,0.06,0.08,0.10]), "towers":towers,
        "feed_mode":r.choose(&["counter","counter","forward"]),
        "bridge":if trial%5==3{8}else{0},
        "casters":usize::from(trial%6==5),
        "islands":trial%5==2,
        "opposed":r.choose(&[1,1,1,2]),
        "outlets":r.choose(&[4,5,5,6]),
        "bulk_outlets":r.choose(&[5,5,6]),
    });
    candidate.design.extend(design.as_object().unwrap().clone());
    if single {
        if !job
            .constraints
            .get("minimum_input_belts")
            .is_some_and(|v| v == true)
        {
            candidate.floor.insert("spatial_inputs".into(), json!(true));
        }
        candidate.design.insert("hand_use".into(), json!(0.72));
        if area_only(job) && job.per_min.len() >= 3 && matches!(trial % 4, 1 | 2) {
            candidate
                .design
                .insert("facing_suppliers".into(), json!(true));
            if trial % 4 == 1 && !job.design.contains_key("choices") {
                let choices: Vec<_> = job
                    .per_min
                    .keys()
                    .map(|item| json!([item, "reserve", 0.]))
                    .collect();
                candidate.design.insert("choices".into(), json!(choices));
            }
        }
        candidate
            .design
            .insert("reserve".into(), json!(r.choose(&[0.04, 0.06, 0.06, 0.08])));
    }
    candidate
}

/// A row near its nominal speed limit can lose a whole beacon to a bend or
/// substation. Measure the effect on its operation before adding more cores.
fn protect(job: &mut Job, plan: &Plan, graph: &Graph, trial: usize) -> bool {
    let nominal = job.design["towers"].as_u64().unwrap() as usize;
    if job.update_priority() || nominal < 3 || trial % 4 == 3 {
        return false;
    }
    let budget = nominal.saturating_sub([2, 1, 2, 0][trial % 4]);
    let mut exposure = BTreeMap::<&str, (f64, usize)>::new();
    for block in &graph.blocks {
        if block.kind != "row" {
            continue;
        }
        let Some(item) = block.details["item"].as_str() else {
            continue;
        };
        if data().is_fluid(item) {
            continue;
        }
        let s = &block.cell;
        let op = &plan.processes[s.step];
        let Some(line) = s.services.iter().find(|v| v.step == s.step) else {
            continue;
        };
        let count = line.centers.len();
        let ratio = line.required / (op.capacity(budget) * count as f64);
        if ratio <= 0.985 || count == 0 {
            continue;
        }
        let v = exposure.entry(item).or_insert((0., s.step));
        v.0 += (ratio - 0.985) * count as f64;
    }
    let mut by_pressure = exposure.into_iter().collect::<Vec<_>>();
    by_pressure.sort_by(|(_, a), (_, b)| b.0.total_cmp(&a.0));
    let choices = by_pressure
        .into_iter()
        .take(4)
        .map(|(item, (_, step))| {
            let p = &plan.processes[step];
            let buffer = (p.capacity(nominal) / p.capacity(budget) * 1.015 - 1.).min(0.32);
            json!([item, "reserve", buffer])
        })
        .collect::<Vec<_>>();
    if choices.is_empty() {
        return false;
    }
    job.design.insert("choices".into(), Value::Array(choices));
    true
}

fn fit(job: &mut Job, g: &Graph, trial: usize, r: &mut Stream) -> bool {
    let narrow = prefers(job, "interface_width");
    let area = prefers(job, "area") || prefers(job, "occupancy");
    let gap = r.choose(if area { &[3, 3, 3, 4] } else { &[3, 4, 4, 5] });
    let (border, aisle) = if sample::aligned(job) {
        (4 + sample::pole(job), 4)
    } else {
        (3, 5)
    };
    let aspect = if let Some(cap) = job
        .constraints
        .get("max_aspect_ratio")
        .and_then(Value::as_f64)
    {
        r.range((0.8 * cap).max(1.), cap)
    } else if !job.beacons && !narrow && !crate::inserters::allowed(crate::board::STACK) {
        r.range(1.12, 1.82)
    } else if narrow {
        r.range(2.65, 3.45)
    } else {
        r.range(2., 3.35)
    };
    let shape = shape::Shape::measure(g, gap, aisle);
    let anneal = (g.blocks.len() * if area { 430 } else { 690 }).clamp(24000, 120000);
    let broad = !sample::aligned(job)
        && job
            .constraints
            .get("minimum_input_belts")
            .is_some_and(|v| v == true)
        && super::banks::crowded(g, border);
    let (rows, gap, anneal) = if broad {
        // Split the approach traffic between the two strip faces, leaving
        // space for a shared beacon alongside those transport lanes.
        let rows = shape.outline(job, border, aspect, true);
        let gap = gap.max(3 + g.external.len().div_ceil(2 * rows) as i32);
        // Each block can trade positions with any other block. Spend one
        // block-pair sweep on the first placement, then price the real routes.
        let sweep = g.blocks.len().saturating_pow(2).div_ceil(1000) * 1000;
        (rows, gap, anneal.min(sweep.max(24000)))
    } else {
        (shape.ranked(job, border, aspect, trial), gap, anneal)
    };
    let floor = json!({
        "rows":rows, "gap":gap, "aisle":aisle, "border":border,
        "aspect":aspect, "seed":r.word() >> 1,
        "anneal":anneal,"restarts":2,"rounds":175,
        "align":false,"squeeze":false,"stitch":!sample::aligned(job),"interlock":false,"contour":false,
        "reverse":true,"regional":true,"supply_order":false,
        "inventory":false,"escape":2,"trim":r.choose(&[2,4,6]),
        "intake":r.range(0.48,0.83),"inset":r.range(0.30,0.56),
        "crop":[0,0,border,0],
        "exchange":r.choose(&[0.80,0.85,0.92,1.0]),
        "spines":r.choose(&[0.,0.5,0.85]),
        "trunk":r.choose(&[14,17,22]),"through":"full",
        "source_capacity":r.choose(&[204,210,222]),
        "source_saving":r.choose(&[4,9,14]),
        "balance_ports":true,"inlet_reserve":r.choose(&[0.015,0.025,0.05]),
        "residual":if trial%4==1{"all"}else{"tight"},"collect":true
    });
    job.floor.extend(floor.as_object().unwrap().clone());
    if !job.beacons && !crate::inserters::allowed(crate::board::STACK) && !sample::aligned(job) {
        let dense = trial % 5 != 4;
        let packing = if g.blocks.iter().filter(|b| b.kind == "goal").count() >= 3 {
            "front"
        } else {
            match trial % 4 {
                1 => "slicing",
                2 => "bands",
                _ => "pair",
            }
        };
        let compact = packing == "front" && area_only(job) && !trial.is_multiple_of(4);
        job.floor.insert(
            "packing".into(),
            json!(if compact { "dense_front" } else { packing }),
        );
        if packing == "front" {
            let crop = if compact {
                [1, 1, border, 1]
            } else if trial.is_multiple_of(3) {
                [0, 1, border, 1]
            } else {
                [0, 0, border, 0]
            };
            job.floor.insert("crop".into(), json!(crop));
        }
        job.allocation.extend(json!({"bend_price":r.choose(&[3,6,9,12]),"early_bend":5,"polish":100,"pipe_passes":3,"archive":4}).as_object().unwrap().clone());
        let floor = json!({"contour":dense, "align":dense && trial.is_multiple_of(2),"gap":r.choose(&[3,3,4,5]),"aisle":r.choose(&[4,5,5]),"spines":r.choose(&[0.5,1.,1.65]),"inset":0.15,"locality":0.94,
        "trunk":r.choose(&[6.,10.,14.]),"residual":"tight","inlet_reserve":0.07,"source_capacity":r.choose(&[22.,60.,240.]),"source_saving":r.choose(&[2.,6.]),"bundle":0.});
        job.floor.extend(floor.as_object().unwrap().clone());
    }
    if broad {
        job.floor.insert("frontage".into(), json!(true));
        job.floor.insert("restarts".into(), json!(1));
        job.floor.insert("residual".into(), json!("all"));
    }
    broad
}

type Draft = (Job, Graph, Placement);

/// Bound the work before the first full routing trial. A candidate may
/// generate one local revision; revisions never branch recursively.
fn opening(job: &Job, demand: &Plan) -> Option<Draft> {
    let mut rng = Twister::new(job.seed);
    let mut revisions = Vec::<Job>::new();
    let mut seen = std::collections::BTreeSet::new();
    let aligned = sample::aligned(job);
    let mut draw = 0;
    for _ in 0..if job.first_route.is_some() { 5 } else if aligned { 48 } else { 24 } {
        let fresh = revisions.is_empty() || rng.draw() >= 0.5;
        let attempt = if fresh {
            let i = draw;
            draw += 1;
            sample::fresh(job, demand, i, 0, &mut rng)
        } else {
            let cfg = revisions.remove(rng.index(revisions.len()));
            sample::graph(&cfg, demand, 0).map(|g| (cfg, g))
        };
        let Ok((cfg, mut g)) = attempt else { continue };
        if !seen.insert(serde_json::to_vec(&(&cfg.design, &cfg.floor)).ok()?) {
            continue;
        }
        let Ok(p) = layout(&cfg, demand, &mut g, 0) else {
            continue;
        };
        if !screen::feasible(job, &p) {
            continue;
        }
        let (id, ratio) = screen::headroom(&cfg, demand, &g, &p);
        if ratio < 0.99999 {
            if fresh && !aligned {
                if let Some(revised) = rewrite::revise(&cfg, demand, &g.blocks[id], &mut rng) {
                    revisions.push(revised);
                }
                if matches!(
                    job.objective.as_str(),
                    "area"
                        | "compact"
                        | "machine_occupancy"
                        | "non_routing_occupancy"
                        | "manhattan_hull"
                ) {
                    let mut local = cfg;
                    local.floor.insert("repair".into(), json!([id]));
                    revisions.push(local);
                }
            }
            continue;
        }
        if screen::routable(&cfg, &p) {
            return Some((cfg, g, p));
        }
    }
    None
}

fn unrestricted(job: &Job) -> bool {
    job.max_interface.is_none()
        && job.max_depth.is_none()
        && !job.constraints.contains_key("max_interface_width")
        && !job.constraints.contains_key("max_depth")
}

/// Use one dimension to sample the row count and both dimensions to
/// screen the resulting placement. The routing job retains all limits.
pub(crate) fn projected(job: &Job, demand: &Plan, trial: usize) -> Answer<Draft> {
    let mut axis = job.clone();
    if trial.is_multiple_of(2) {
        axis.max_interface = None;
        axis.constraints.remove("max_interface_width");
    } else {
        axis.max_depth = None;
        axis.constraints.remove("max_depth");
    }
    let (mut settings, graph, placed) = draft(&axis, demand, trial)?;
    if !screen::feasible(job, &placed) {
        return Err("按单边上限生成的排布超出可用空间".into());
    }
    settings.max_depth = job.max_depth;
    settings.max_interface = job.max_interface;
    settings.constraints = job.constraints.clone();
    Ok((settings, graph, placed))
}

pub(crate) fn draft(job: &Job, demand: &Plan, trial: usize) -> Answer<Draft> {
    // Wire length breaks area ties. Draw both levels of routing pressure
    // and record the choice with the floor so a replay is self-contained.
    let mut variant;
    let job = if prefers(job, "area")
        && trial % 2 == 1
        && !job.route_targets().contains(&true)
        && !job.floor.contains_key("route_focus")
    {
        variant = job.clone();
        variant.floor.insert("route_focus".into(), json!(true));
        &variant
    } else {
        job
    };
    if job.first_route.is_some() {
        return starter(job, demand, trial);
    }
    let env = envelope::draft(job, demand, trial);
    let base = alternate(job, demand, trial).and_then(|draft| {
        if job.placement == crate::plan::PlacementMode::Adaptive
            && job.max_depth.is_some() != job.max_interface.is_some()
            && !screen::feasible(job, &draft.2)
        {
            return Err("本轮排布的设备占地或数量已超出约束".into());
        }
        Ok(draft)
    });
    match (env, base) {
        (Some(a), Ok(b)) => {
            let key = |(cfg, graph, p): &Draft| {
                let score = screen::score(cfg, demand, graph, p, trial).unwrap_or(f64::INFINITY);
                (
                    !screen::feasible(cfg, p),
                    !envelope::fits(cfg, p.size),
                    score,
                )
            };
            if key(&a) <= key(&b) {
                Ok(a)
            } else {
                Ok(b)
            }
        }
        (Some(a), Err(_)) => Ok(a),
        (None, b) => b,
    }
}

/// The graph and the floor are drawn from one stream. Apply the public
/// overrides after the draw so an edit keeps the graph and seed comparable.
pub(crate) fn guided(job: &Job, plan: &Plan, trial: usize) -> Answer<Draft> {
    let mut rng = Twister::new(job.seed.wrapping_add(trial as u32));
    let (mut cfg, mut graph) = sample::fresh(job, plan, trial, trial, &mut rng)?;
    // Retries operate on the resolved floor and can disable load redistribution.
    cfg.layout_search.clear();
    let reserve = cfg
        .design
        .get("reserve")
        .and_then(Value::as_f64)
        .unwrap_or(0.);
    cfg.allocation
        .insert("reserve_margin".into(), json!(reserve * 2. / 3.));
    for (k, v) in &job.layout_search {
        let settings = if k == "bend_price" {
            &mut cfg.allocation
        } else {
            &mut cfg.floor
        };
        settings.insert(k.clone(), v.clone());
    }
    let p = layout(&cfg, plan, &mut graph, trial)?;
    Ok((cfg, graph, p))
}

fn process_graph(job: &Job, demand: &Plan, trial: usize) -> Answer<(Job, Graph, Stream)> {
    let mut rng = Stream::new(job.seed, trial);
    let mut candidate = policy(job, trial, &mut rng);
    let mut graph = crate::synthesis::lower(&candidate, demand, trial)?;
    if protect(&mut candidate, demand, &graph, trial) {
        graph = crate::synthesis::lower(&candidate, demand, trial)?;
    }
    crate::discharge::stage(&mut graph, &candidate, demand)?;
    Ok((candidate, graph, rng))
}

pub(super) fn seed_floor(job: &Job, demand: &Plan, trial: usize) -> Answer<(Job, Graph)> {
    let (mut cfg, g, mut rng) = process_graph(job, demand, trial)?;
    fit(&mut cfg, &g, trial, &mut rng);
    Ok((cfg, g))
}

/// Spatial inlets allow a production row to consume the nearest branch.
/// Keep clearance for underground terminals until placement is resolved.
pub(crate) fn front(job: &Job, plan: &Plan, round: usize) -> Option<Job> {
    if !large(job, plan) || data().lightning.contains_key(&plan.surface) {
        return None;
    }
    let solve = || -> Answer<Job> {
        let demand = crate::search::design_plan(job, plan);
        let (mut cfg, _) = seed_floor(job, &demand, round)?;
        let gap = cfg.floor["gap"].as_u64().unwrap_or(3).max(3);
        cfg.design.insert("facing_suppliers".into(), json!(false));
        cfg.floor.extend(json!({
            "variant":round, "gap":gap, "aisle":5, "border":4, "trim":2,
            "crop":[0, 0, 1, 0], "spatial_inputs":true, "residual":"optimize_all",
            "restarts":1, "anneal":20000, "route_focus":true
        }).as_object().unwrap().clone());
        Ok(cfg)
    };
    job.inserters.scope(|| job.quality.build(job.modules, || {
        crate::inserters::dispatch(job, plan, solve)
    })).ok()
}

fn starter(job: &Job, demand: &Plan, trial: usize) -> Answer<Draft> {
    if !job.beacons && trial == 0 {
        if let Some(draft) = opening(job, demand) {
            return Ok(draft);
        }
    }
    let (mut cfg, mut g) = seed_floor(job, demand, trial)?;
    let boxed = job.max_interface.is_some() && job.max_depth.is_some();
    let reserve = (trial + usize::from(job.beacons)) % 3;
    let gap = cfg.floor["gap"].as_u64().unwrap_or(3);
    cfg.floor.insert("gap".into(), json!(gap + reserve as u64));
    // When both dimensions are capped, spend the extra clearance only
    // between units and release perimeter strips before the first mount.
    let (aisle, crop) = if boxed && job.beacons {
        let border = cfg.floor["border"].as_u64().unwrap_or(3);
        (5, [0, 1, border, 1])
    } else {
        (5 + reserve, [0, 0, 1, 0])
    };
    cfg.floor.insert("aisle".into(), json!(aisle));
    cfg.floor.insert("crop".into(), json!(crop));
    cfg.floor.insert("restarts".into(), json!(1));
    cfg.floor.insert("anneal".into(), json!((g.blocks.len() * 240).clamp(4000, 32000)));
    let p = layout(&cfg, demand, &mut g, trial)?;
    Ok((cfg, g, p))
}

fn alternate(job: &Job, demand: &Plan, trial: usize) -> Answer<Draft> {
    if trial == 0 && (unrestricted(job) || sample::aligned(job)) {
        if let Some(revised) = opening(job, demand) {
            return Ok(revised);
        }
    }
    let (candidate, graph, mut rng) = process_graph(job, demand, trial)?;
    let mut winner = None;
    let mut last = String::new();
    let mut pressure = BTreeMap::new();
    let mut retry = false;
    for variant in 0..3 {
        let mut proposal = candidate.clone();
        let mut g = graph.clone();
        let broad = fit(&mut proposal, &g, trial.wrapping_add(variant), &mut rng);
        if !pressure.is_empty() {
            proposal
                .floor
                .insert("route_pressure".into(), json!(pressure));
        }
        let attempt = layout(&proposal, demand, &mut g, trial).and_then(|p| {
            if broad
                && (!screen::feasible(&proposal, &p)
                    || screen::headroom(&proposal, demand, &g, &p).1 + EPS < 1.)
            {
                return Err("分带后的生产单元没有足够的插件塔空间".into());
            }
            let (score, loads) = screen::assess(&proposal, demand, &g, &p, trial)?;
            retry = loads.values().any(|&q| q >= 28);
            pressure = loads;
            Ok((score, (proposal, g, p)))
        });
        match attempt {
            Ok((score, draft)) => {
                if broad {
                    return Ok(draft);
                }
                if winner.as_ref().is_none_or(|(old, _)| score < *old) {
                    winner = Some((score, draft));
                }
            }
            Err(e) => last = e,
        }
        if variant >= 1 && winner.is_some() && !retry {
            break;
        }
    }
    let (_, result) = winner.ok_or(last)?;
    Ok(refine::repack(demand, &graph, &result, trial).unwrap_or(result))
}
