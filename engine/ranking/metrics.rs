//! Derive layout metrics from the blueprint and audited Factorio counters.
use super::{inputs, name, num, rows, Entry};
use crate::{
    board::{Board, BEACON, P},
    catalog::{data, Rates},
    exchange, normalize,
    plan::{self, Answer, Job},
    report,
    validation::{self, audit::consistent, Spec},
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn index(job: &Job, rates: &Rates) -> f64 {
    rates
        .iter()
        .map(|(k, v)| plan::input_price(job, k) * v)
        .sum()
}

fn histogram(ns: impl Iterator<Item = usize>) -> Value {
    let mut h = BTreeMap::new();
    for n in ns {
        *h.entry(n).or_insert(0usize) += 1;
    }
    json!(h)
}

fn hands(samples: &[Value]) -> Answer<Value> {
    let mut counts = BTreeMap::new();
    let mut rates = BTreeMap::new();
    let mut idle = 0;
    let mut low = 0;
    for h in samples {
        let a = h["source_name"].as_str().unwrap_or_default();
        let b = h["destination_name"].as_str().unwrap_or_default();
        let machine = |k: &str| data().machines.contains_key(k);
        let mode = if machine(a) && machine(b) {
            "direct"
        } else if machine(a) && b.ends_with("belt") {
            "extract"
        } else if a.ends_with("belt") && machine(b) {
            "feed"
        } else {
            "buffer"
        };
        let rate = num(&h["rate"])?;
        idle += i32::from(h["moved"] == 0);
        low += i32::from(rate < 5.);
        *counts.entry(mode).or_insert(0usize) += 1;
        *rates.entry(mode).or_insert(0.) += rate;
    }
    Ok(
        json!({"arms":counts,"total_per_second":rates.values().sum::<f64>(),
        "by_mode":rates,"unobserved":idle,"below_five":low}),
    )
}

pub(super) fn observed(
    b: &Board,
    m: &mut Value,
    c: &Value,
    seconds: f64,
    job: &Job,
    raw: &Rates,
) -> Answer<Value> {
    let machines = rows(&c["machines"])?;
    let mut groups = json!({});
    let mut counts = Vec::new();
    let mut usage = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| (e.pos, 0usize))
        .collect::<BTreeMap<_, _>>();
    let mut switches = 0;
    for machine in machines {
        let n = machine["beacons"].as_u64().ok_or("机器缺少插件塔记录")? as usize;
        counts.push(n);
        let x = num(&machine["position"]["x"])?;
        let y = num(&machine["position"]["y"])?;
        let receiver = b
            .get(P(x.floor() as i32, y.floor() as i32))
            .ok_or("找不到插件接收设备")?;
        let mut unique = BTreeSet::new();
        for point in machine["towers"].as_array().into_iter().flatten() {
            let p = P(
                num(&point[0])?.floor() as i32,
                num(&point[1])?.floor() as i32,
            );
            if !unique.insert(p)
                || (x - p.0 as f64 - 0.5).abs() > receiver.size.0 as f64 / 2. + 4.
                || (y - p.1 as f64 - 0.5).abs() > receiver.size.1 as f64 / 2. + 4.
            {
                return Err("机器受塔位置重复或超出范围".into());
            }
            *usage.get_mut(&p).ok_or("实测插件塔坐标与蓝图不符")? += 1;
        }
        if machine.get("towers").is_some() && unique.len() != n {
            return Err("机器受塔数量不符".into());
        }
        let mut key = machine["recipe"].as_str().unwrap_or_default().to_owned();
        if machine["set_recipe"] == true {
            switches += 1;
            key = machine["run_ticks"]
                .as_object()
                .into_iter()
                .flat_map(|g| g.keys().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" / ");
        }
        if key.is_empty() {
            key = name(&machine["name"])?.into();
        }
        let g = &mut groups[&key];
        g["machines"] = json!(g["machines"].as_u64().unwrap_or(0) + 1);
        g["contacts"] = json!(g["contacts"].as_u64().unwrap_or(0) + n as u64);
        if let Some(v) = machine["utilization"].as_f64() {
            let count = g["samples"].as_u64().unwrap_or(0);
            let previous = g["mean_load"].as_f64().unwrap_or(0.);
            g["samples"] = json!(count + 1);
            g["mean_load"] = json!((previous * count as f64 + v) / (count + 1) as f64);
            g["minimum_load"] = json!(g["minimum_load"].as_f64().unwrap_or(v).min(v));
            g["maximum_load"] = json!(g["maximum_load"].as_f64().unwrap_or(v).max(v));
        }
    }
    let contacts = counts.iter().sum::<usize>();
    m["contacts"] = json!(contacts);
    m["coverage_per_beacon"] = json!(contacts as f64 / usage.len().max(1) as f64);
    m["towers_per_machine"] = json!(contacts as f64 / machines.len().max(1) as f64);
    m["machine_usage"] = histogram(counts.into_iter());
    if usage.values().sum::<usize>() == contacts {
        m["tower_usage"] = histogram(usage.values().copied());
        m["shared"] = json!(usage.values().filter(|&&n| n >= 2).count());
    }
    m["switches"] = json!(switches);
    let mut measured = Rates::new();
    for k in raw.keys() {
        let flow = &c["flows"][k];
        let at = |which: &str| -> Answer<f64> {
            Ok(num(&flow[which])? + c["flow_adjustments"][k][which].as_f64().unwrap_or(0.))
        };
        let fuel = c["fuel_s"][k].as_f64().unwrap_or_default();
        // A burner withdrawal is already in the surface's item statistics.
        let net = if flow.is_null() && fuel > 0. {
            fuel
        } else {
            (at("used")? - at("produced")?) / seconds
        };
        measured.insert(k.clone(), net);
    }
    m["observed_inputs_s"] = json!(measured);
    m["observed_input_index"] = json!(index(job, &measured));
    for k in ["surface_usage", "lane_usage", "hand_activity", "direct"] {
        if !c[k].is_null() {
            m[k] = c[k].clone();
        }
    }
    if let Some(samples) = c["hands"].as_array().filter(|h| !h.is_empty()) {
        m["hand_activity"] = hands(samples)?;
    }
    Ok(groups)
}

fn hardware(b: &Board, m: &mut Value, platform: bool) {
    let (lo, hi) = b.bounds();
    let P(width, height) = hi - lo;
    let mut counts = BTreeMap::new();
    let mut inlets = BTreeMap::new();
    for e in &b.entities {
        *counts.entry(&e.name).or_insert(0usize) += 1;
        if e.name == crate::board::LOAD && !crate::import::is_output(e) {
            if let Some(item) = e.attrs["filters"][0]["name"].as_str() {
                *inlets.entry(item).or_insert(0usize) += 1;
            }
        }
    }
    m["ports"] = json!(b.ports.iter().filter(|(_, _, out)| !*out).count());
    m["inlets"] = json!(inlets);
    m["frame"] = json!({"width":width,"height":height,"area":width*height,"used":b.occ.len(),
        "entities":b.entities.len(),"counts":counts});
    m["construction_area"] = json!(width * height);
    m["surface_pipes"] = json!(m["counts"]["pipe"].as_u64().unwrap_or_default());
    m["pipe_ends"] = json!(m["counts"]["pipe-to-ground"].as_u64().unwrap_or_default());
    let mut empty = 0;
    let mut under = 0;
    for t in b.tunnels.iter().filter(|t| t.layer != 3) {
        if !b.filters_lanes(t) && t.inside().all(|p| !b.occ.contains_key(&p)) {
            empty += 1;
        }
        if t.d % 2 == 1
            && t.inside().any(|p| {
                b.get(p)
                    .is_some_and(|e| e.name.ends_with("inserter") && e.d % 2 == 0)
            })
        {
            under += 1;
        }
    }
    m["empty_underground"] = json!(empty);
    m["hand_tunnels"] = json!(under);
    let wires = b.wires.iter().filter(|w| w[1] == 5).count();
    let straight = wires - m["diagonal_wires"].as_u64().unwrap_or(0) as usize;
    m["straight_wires"] = json!(straight);
    m["straight_fraction"] = json!(straight as f64 / wires.max(1) as f64);

    m["perimeter_missing"] = json!(if platform {
        0
    } else {
        (width - 106).max(0) * (height - 106).max(0)
    });
    let mut ports = b
        .entities
        .iter()
        .filter(|e| e.name == "roboport")
        .map(|e| e.pos)
        .collect::<Vec<_>>();
    let distances = b
        .entities
        .iter()
        .filter(|e| e.attrs["control_behavior"]["set_recipe"] == true)
        .filter_map(|e| {
            let (x, y) = e.center();
            ports
                .iter()
                .map(|p| (p.0 as f64 - x).abs().max((p.1 as f64 - y).abs()))
                .reduce(f64::min)
        })
        .collect::<Vec<_>>();
    m["switches_in_network"] = json!(distances.iter().filter(|&&d| d <= 25.).count());
    m["switch_distances"] = json!(distances);
    let mut networks = 0;
    while let Some(p) = ports.pop() {
        networks += 1;
        let mut stack = vec![p];
        while let Some(p) = stack.pop() {
            ports.retain(|&q| {
                let P(x, y) = p - q;
                let linked = x.abs().max(y.abs()) <= 50;
                if linked {
                    stack.push(q);
                }
                !linked
            });
        }
    }
    m["robot_networks"] = json!(networks);
}

fn layout_data(layout: &Value, spec: &Spec) -> Answer<(Board, Rates, Rates)> {
    let mut goals = Rates::new();
    for sink in rows(&spec.raw["sinks"])? {
        *goals.entry(name(&sink["name"])?.into()).or_default() += num(&sink["rate"])?;
    }
    if layout.get("outputs_s").is_some() && !consistent(&json!(goals), &layout["outputs_s"]) {
        return Err("出口速率和目标不符".into());
    }
    let b = normalize::board(&exchange::decode(name(&layout["blueprint"])?)?)?;
    let mut inputs_s = Rates::new();
    for e in b
        .entities
        .iter()
        .filter(|e| e.external() && !crate::import::is_output(e))
    {
        if e.name == crate::board::FLUID {
            inputs_s.insert(name(&e.attrs["infinity_settings"]["name"])?.into(), 0.);
        } else {
            for f in rows(&e.attrs["filters"])? {
                inputs_s.insert(name(&f["name"])?.into(), 0.);
            }
        }
    }
    if let Some(raw) = layout.get("inputs_s") {
        let rates = inputs(raw)?;
        if rates.keys().ne(inputs_s.keys()) {
            return Err("原料清单与实际输入端口不符".into());
        }
        inputs_s = rates;
    }
    Ok((b, goals, inputs_s))
}

/// The measurement fixture may extend an imported factory to the test ports.
/// Only verified transport extensions outside the factory columns are removable.
fn factory_body(full: &Board, encoded: &str) -> Answer<Board> {
    let mut body = normalize::board(&exchange::decode(encoded)?)?;
    let (lo, hi) = body.bounds();
    let mut remap = BTreeMap::new();
    for (i, e) in body.entities.iter().enumerate() {
        let original = full.occ.get(&e.pos).ok_or("本体设备在测量蓝图中不存在")?;
        if full.entities[*original].attrs != e.attrs {
            return Err(format!("本体与实测设备不一致 {:?}", e.pos));
        }
        remap.insert(original + 1, i + 1);
    }
    for (i, e) in full.entities.iter().enumerate() {
        if remap.contains_key(&(i + 1)) || e.external() || e.name == crate::board::POWER {
            continue;
        }
        let adapter = matches!(e.name.as_str(), "pipe" | "pipe-to-ground")
            || e.name.ends_with("transport-belt")
            || e.name.ends_with("underground-belt");
        if !adapter || e.tiles().any(|p| (lo.0..hi.0).contains(&p.0)) {
            return Err(format!("本体缺少实测设备 {:?}", e.pos));
        }
    }
    body.wires = full
        .wires
        .iter()
        .filter_map(|[a, u, b, v]| Some([*remap.get(a)?, *u, *remap.get(b)?, *v]))
        .collect();
    Ok(body)
}

fn physical_metrics(layout: &Value, b: &Board, job: &Job) -> Answer<Value> {
    let platform = layout["surface"] == "space-platform";
    let Some(encoded) = layout.get("body_blueprint") else {
        let mut m = report::body(b, &job.build_prices, platform);
        report::proximity::archived(b,layout,&mut m);
        hardware(b, &mut m, platform);
        return Ok(m);
    };
    let body = factory_body(b, name(encoded)?)?;
    let mut m = report::body(&body, &job.build_prices, platform);
    report::proximity::archived(&body,layout,&mut m);
    hardware(&body, &mut m, platform);
    let mut fixture = report::body(b, &job.build_prices, platform);
    hardware(b, &mut fixture, platform);
    for key in [
        "frame",
        "ports",
        "inlets",
        "input_belts",
        "construction_area",
    ] {
        m[key] = fixture[key].take();
    }
    m["fixture"] = json!({"area":fixture["area"],"cost_index":fixture["cost_index"],
        "belt_entities":fixture["belt_entities"],"pipe_entities":fixture["pipe_entities"]});
    Ok(m)
}

fn coverage(board: &Board, metrics: &mut Value) -> Answer<()> {
    let sites = board
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    let mut contacts = 0;
    for e in board
        .entities
        .iter()
        .filter(|e| data().machines.contains_key(&e.name))
    {
        let lo = e.pos - P(e.size.0 / 2, e.size.1 / 2);
        contacts += crate::board::rect(lo - P(4, 4), lo + e.size + P(4, 4))
            .filter(|p| sites.contains(p))
            .count();
    }
    metrics["contacts"] = json!(contacts);
    metrics["coverage_per_beacon"] = json!(contacts as f64 / sites.len().max(1) as f64);
    metrics["towers_per_machine"] = json!(contacts as f64 / num(&metrics["machines"])?.max(1.));
    Ok(())
}

/// An array records per-port delivery and update time. Material consumption
/// requires a separate production plan or single-factory flow counters.
pub(super) fn array_entry(a: &Value, timing: &Value, environment: &mut Value) -> Answer<Entry> {
    let report = timing.get("report").unwrap_or(timing);
    let run = rows(&report["runs"])?
        .iter()
        .find(|r| r["id"] != "empty")
        .ok_or("缺少匹配的阵列计时")?;
    if run["version"]["base"] != data().version {
        return Err("计时游戏版本与物理模型不符".into());
    }
    let layout = &a["layout"];
    let id = name(&a["name"])?;
    let job = Job::parse(
        &a.get("job")
            .cloned()
            .unwrap_or_else(|| json!({}))
            .to_string(),
    )?;
    let mut spec = Spec::benchmark(layout, id)?;
    if layout.get("levels").is_some() && !consistent(&layout["levels"], &report["levels"]) {
        return Err("布局与计时的科研等级不同".into());
    }
    let native = matches!(
        run["environment"]["kind"].as_str(),
        Some("planet" | "platform")
    );
    if native {
        spec.raw["native"] = json!(true);
    }
    let (b, goals, inputs_s) = layout_data(layout, &spec)?;
    let cfg = &report["array"];
    let copies = cfg["cols"]
        .as_u64()
        .and_then(|cols| cols.checked_mul(cfg["rows"].as_u64()?))
        .ok_or("阵列规模无效")?;
    let ctx = json!({"game":job.game,"surface":spec.raw["surface"],"targets_s":goals,
        "levels":report["levels"],"external":inputs_s.keys().collect::<Vec<_>>(),
        "build_prices":job.build_prices,"input_prices":job.input_prices,"native":native,
        "strict":cfg["strict"],"period":cfg["period"],"copies":copies,"seconds":cfg["consecutive_s"],
        "version":run["version"],"dependencies":report["dependencies"],"evidence":"array"});
    if !environment.is_null() && !consistent(&ctx, environment) {
        return Err("目标、原料、价格或地表不同".into());
    }
    *environment = ctx;
    let mut m = physical_metrics(layout, &b, &job)?;
    coverage(&b, &mut m)?;
    if layout.get("inputs_s").is_some() {
        m["input_index"] = json!(index(&job, &inputs_s));
    }
    let row = json!({"name":id,"sha256":spec.checksum,"metrics":m,
        "seconds":cfg["consecutive_s"],"warmup":report["warmup"],"inputs_s":inputs_s,
        "transport_survey":spec.raw["transport_survey"]});
    Ok(Entry { row, spec })
}

pub(super) fn archive(a: &Value, environment: &mut Value) -> Answer<Entry> {
    let id = name(&a["name"])?;
    let layout = &a["layout"];
    let report = &a["measurement"];
    let mut options = a.get("options").cloned().unwrap_or_else(|| json!({}));
    // Earlier strict archives predate the delivery-period field.
    if options.is_object()
        && options.get("strict").is_none()
        && options.get("period").is_none()
        && report.get("period").is_none()
    {
        options["strict"] = json!(true);
    }
    let proof = validation::audit(std::slice::from_ref(layout), report, &options)?;
    let job = Job::parse(
        &a.get("job")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}))
            .to_string(),
    )?;
    let mut spec = Spec::build(layout, id)?;
    if options["native"] == true
        || !options["orbit"].is_null()
        || options["clear_asteroids"] == true
    {
        spec.raw["native"] = json!(true);
    }
    if !options["orbit"].is_null() {
        spec.raw["orbit"] = options["orbit"].clone();
    }
    if options["clear_asteroids"] == true {
        spec.raw["clear_asteroids"] = json!(true);
    }
    let (b, goals, inputs_s) = layout_data(layout, &spec)?;
    let ext = job
        .raw
        .clone()
        .unwrap_or_else(|| inputs_s.keys().cloned().collect())
        .into_iter()
        .collect::<BTreeSet<_>>();
    let native = spec.raw["native"] == true
        || !spec.raw["heating"].is_null()
        || !spec.raw["lightning"].is_null();
    let ctx = json!({"game":job.game,"surface":layout["surface"],"targets_s":goals,
        "levels":report["levels"],"external":ext,"build_prices":job.build_prices,"input_prices":job.input_prices,
        "strict":report["strict"],"period":report["period"],"copies":proof["copies"],"seconds":proof["seconds"],
        "warmup_policy":report["warmup_policy"],"stall":report["stall"],"native":native,
        "orbit":spec.raw["orbit"],"clear_asteroids":spec.raw["clear_asteroids"]==true,
        "version":report["version"],"dependencies":report["dependencies"]});
    if !environment.is_null() && !consistent(&ctx, environment) {
        return Err("目标、原料、价格、科研、地表、验收窗口或游戏环境不同".into());
    }
    *environment = ctx;
    let c = &report["cases"][0];
    let mut m = physical_metrics(layout, &b, &job)?;
    m["input_index"] = json!(index(&job, &inputs_s));
    m["passed"] = proof["passed"].clone();
    m["strict_passed"] = proof["strict_passed"].clone();
    if let Some(fuel) = spec.raw["heating"]["fuel"]
        .as_str()
        .filter(|_| spec.raw["heating"]["self_fueled"] != true)
    {
        m["heating_fuel"] = json!(fuel);
        m["heating_fuel_s"] = spec.raw["heating"]["fuel_per_s"].clone();
    }
    let mut buildings = BTreeMap::new();
    for machine in rows(&c["machines"])? {
        *buildings.entry(name(&machine["name"])?).or_insert(0usize) += 1;
    }
    let groups = observed(&b, &mut m, c, num(&proof["seconds"])?, &job, &inputs_s)?;
    let row = json!({"name":id,"sha256":spec.checksum,"metrics":m,"seconds":proof["seconds"],
        "warmup":proof["warmup"],"groups":groups,"inputs_s":inputs_s,"buildings":buildings});
    Ok(Entry { row, spec })
}

pub(super) fn compare_reference(
    reference: &mut Value,
    rows: &mut [Value],
    env: &Value,
) -> Answer<()> {
    if reference.is_null() {
        return Ok(());
    }
    if let Some(blueprint) = reference
        .as_str()
        .or_else(|| reference["blueprint"].as_str())
    {
        let board = normalize::board(&exchange::decode(blueprint)?)?;
        let platform = env["surface"] == "space-platform";
        let mut metrics = report::body(&board, &inputs(&env["build_prices"])?, platform);
        hardware(&board, &mut metrics, platform);
        coverage(&board, &mut metrics)?;
        *reference = json!({"metrics":metrics,"sha256":validation::digest(blueprint.as_bytes())});
    }
    if !reference["metrics"].is_object() {
        return Err("参照记录缺少指标".into());
    }
    if let Some(bill) = reference
        .get("bill")
        .or_else(|| reference["metrics"].get("bill"))
    {
        let mut values: BTreeMap<String, usize> =
            serde_json::from_value(bill.clone()).map_err(|e| format!("参照账单无效 · {e}"))?;
        if values.keys().any(|k| !k.contains('@')) {
            return Err("参照账单必须包含品质".into());
        }
        values.retain(|k, _| {
            !matches!(
                k.split_once('@').map(|p| p.0),
                Some(
                    crate::board::LOAD
                        | crate::board::FLUID
                        | crate::board::POWER
                        | "infinity-chest"
                        | "infinity-pipe"
                )
            )
        });
        let (cost, detail) = report::cost(&values, &inputs(&env["build_prices"])?);
        reference["metrics"]["cost_index"] = json!(cost);
        reference["metrics"]["cost_breakdown"] = json!(detail);
    }
    // A geometric reference has no matched measurement in the candidate set.
    reference["scope"] = json!("geometry");
    for key in [
        "timing",
        "array",
        "measurement",
        "continuous",
        "verified",
        "passed",
        "strict_passed",
    ] {
        reference.as_object_mut().unwrap().remove(key);
    }
    reference["metrics"]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| {
            !k.ends_with("_us") && !matches!(k.as_str(), "verified" | "passed" | "strict_passed")
        });
    let before = &reference["metrics"];
    for row in rows {
        let b = &row["metrics"];
        let ratio = |key: &str| -> Option<f64> {
            let x = before[key].as_f64()?;
            let y = b[key].as_f64()?;
            (x > 0. && y > 0.).then_some((y / x).ln())
        };
        let delta=ratio("beacons").zip(ratio("contacts")).zip(ratio("machines")).map(|((beacons,contacts),machines)|{
            let x=before["beacons"].as_f64().unwrap();
            let y=b["beacons"].as_f64().unwrap();
            let scale=if x==y {x} else {(y-x)/beacons};
            json!({"machines":scale*machines,"towers_per_machine":scale*(contacts-machines),"coverage_per_beacon":scale*(beacons-contacts)})
        });
        row["beacon_delta"] = json!(delta);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factory_body_can_only_exclude_external_transport_extensions() {
        let a =
            json!({"entity_number":1,"name":"turbo-transport-belt","position":{"x":0.5,"y":1.5}});
        let b = json!({"entity_number":2,"name":"substation","position":{"x":3,"y":3}});
        let extra =
            json!({"entity_number":3,"name":"turbo-transport-belt","position":{"x":3.5,"y":0.5}});
        let doc = |entities: Vec<Value>| json!({"blueprint":{"entities":entities}});
        let full = normalize::board(&doc(vec![a.clone(), b.clone(), extra.clone()])).unwrap();
        let encoded = |items| exchange::encode(&doc(items));
        assert!(factory_body(&full, &encoded(vec![extra.clone(), b.clone()])).is_ok());
        assert!(factory_body(&full, &encoded(vec![a.clone(), b.clone()])).is_err());
        assert!(factory_body(&full, &encoded(vec![a.clone()])).is_err());
        let mut changed = b;
        changed["quality"] = json!("legendary");
        assert!(factory_body(&full, &encoded(vec![a, changed, extra])).is_err());
    }
}
