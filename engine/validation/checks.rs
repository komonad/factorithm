//! Evidence checks shared by single-layout and replica measurements.

use super::{
    array, counters, equivalent, integer, lab::digest, native, near, num, rows, text, thermal,
    Options, Result, Spec, Window,
};
use crate::catalog::data;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) fn environment(spec: &Value, case: &Value) -> Result<()> {
    if !equivalent(&case["properties"], &spec["properties"]) {
        return Err("实测地表属性与计划不一致".into());
    }
    let env = &case["environment"];
    if !equivalent(&spec["hand_limits"], &env["hand_limits"]) {
        return Err("机械臂运量或传送带堆叠等级与测量配置不符".into());
    }
    if !equivalent(&spec["power"]["external"], &env["external_power"]) {
        return Err("外部测试电源与测量配置不符".into());
    }
    if !native(spec) {
        return Ok(());
    }
    if spec["surface"] == "space-platform" {
        let orbit = spec["orbit"].as_str().unwrap_or("nauvis");
        if env["kind"] != "platform" || env["orbit"] != orbit {
            return Err("未在指定轨道测量".into());
        }
        if spec["clear_asteroids"] == true {
            integer(&env["clearance"]["removed"])?;
        } else if !env["clearance"].is_null() {
            return Err("平台测量包含未声明的星岩清理".into());
        }
    } else if env["kind"] != "planet" || env["name"] != spec["surface"] {
        return Err("未在指定行星测量".into());
    }
    Ok(())
}

pub(super) fn values(sequence: &Value, liquid: bool) -> Result<Vec<f64>> {
    rows(sequence)?
        .iter()
        .map(|v| {
            if liquid {
                let q = num(v)?;
                if q < 0. {
                    return Err("流体计数为负".into());
                }
                Ok(q)
            } else {
                Ok(integer(v)? as f64)
            }
        })
        .collect()
}

pub(super) fn failures(
    item: &str,
    target: f64,
    samples: &[f64],
    lanes: Option<&[f64]>,
    strict: bool,
) -> Result<usize> {
    let fluid = data().is_fluid(item);
    let capacity = data().belt_rate(item);
    if samples.is_empty() || target <= 0. || (!fluid && target > capacity + 1e-7) {
        return Err(format!("出口目标无效 · {item}"));
    }
    let total = samples.iter().sum::<f64>();
    let n = samples.len() as f64;
    let tolerance = if fluid { 1e-6 } else { 0. };
    if !fluid && near(target, capacity) {
        let misses = samples.iter().filter(|&&v| v != capacity).count();
        let balanced = lanes.is_none_or(|counts| counts == [n * capacity / 2.; 2]);
        return Ok(misses.max(usize::from(!balanced)));
    }
    Ok(if strict {
        samples.iter().filter(|&&v| v + tolerance < target).count()
    } else {
        usize::from(total + 1e-8 + n * tolerance < n * target)
    })
}

fn outlet(o: &mut Value, sink: &Value, w: Window) -> Result<bool> {
    let name = text(&o["name"])?.to_owned();
    let fluid = data().is_fluid(&name);
    let target = num(&o["target"])?;
    if sink["name"] != name || !near(target, num(&sink["rate"])?) {
        return Err(format!("出口目标与蓝图不符 · {name}"));
    }
    let series = values(&o["series"], fluid)?;
    if series.len() as u64 != w.warmup + w.seconds {
        return Err(format!("出口逐秒记录长度不符 · {name}"));
    }
    let samples = &series[w.warmup as usize..];
    let lanes = values(&o["lanes"], false)?;
    let total = num(&o["total"])?;
    if !near(total, samples.iter().sum()) || !near(total / w.seconds as f64, num(&o["rate"])?) {
        return Err(format!("出口总量或均值不符 · {name}"));
    }
    if fluid {
        let inventory = &o["inventory"];
        let a = num(&inventory["start"])?;
        let z = num(&inventory["end"])?;
        let made = num(&o["produced"])?;
        if !lanes.is_empty()
            || a < 0.
            || z < 0.
            || made < 0.
            || (made + a - z - total).abs() > 1e-5 + total * 1e-10
        {
            return Err(format!("流体产出与库存变化不符 · {name}"));
        }
        o["lanes"] = json!([]);
        o["lane_short"] = json!([]);
    } else if lanes.len() != 2 || lanes.iter().sum::<f64>() != total {
        return Err(format!("两车道计数不符 · {name}"));
    }
    let misses = failures(&name, target, samples, Some(&lanes), true)?;
    let passed = if w.strict {
        misses == 0
    } else {
        failures(&name, target, samples, Some(&lanes), false)? == 0
    };
    o["strict_failures"] = json!(misses);
    o["strict_passed"] = json!(misses == 0);
    let exact = w.strict || !fluid && near(target, data().belt_rate(&name));
    o["criterion"] = json!(if exact { "per-second" } else { "mean" });
    o["passed"] = json!(passed);
    let (minima, maxima) = samples.iter().enumerate().fold((0, 0), |(a, z), (i, &q)| {
        (
            if q < samples[a] { i } else { a },
            if q > samples[z] { i } else { z },
        )
    });
    o["minimum"] = o["series"][w.warmup as usize + minima].clone();
    o["maximum"] = o["series"][w.warmup as usize + maxima].clone();
    let tolerance = if fluid { 1e-6 } else { 0. };
    o["full_after_s"] = json!(series
        .iter()
        .rposition(|&v| v + tolerance < target)
        .map_or(0, |i| i + 1));
    Ok(passed)
}

/// The consumer can wait for ingredients supplied outside the switching cell.
/// Missing items at its input and stock in the buffer are separate observations.
pub(super) fn buffer_reason(c: &Value) -> String {
    let items = |key: &str| {
        let mut list = c[key]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, q)| {
                q.as_u64()
                    .filter(|n| *n > 0)
                    .map(|ticks| (std::cmp::Reverse(ticks), name))
            })
            .collect::<Vec<_>>();
        list.sort_unstable();
        list.into_iter()
            .map(|(n, k)| format!("{k} {} tick", n.0))
            .collect::<Vec<_>>()
            .join("、")
    };
    let mut parts = Vec::new();
    let empty = items("empty_ticks");
    if !empty.is_empty() {
        parts.push(format!("缓存空置 {empty}"));
    }
    let missing = items("missing");
    if !missing.is_empty() {
        parts.push(format!("机器缺料 {missing}"));
    }
    if parts.is_empty() {
        parts.push(format!("机器缺料 {} tick", c["shortage_ticks"]));
    }
    format!("{} · {}", parts.join("，"), c["consumer"])
}

pub(super) fn buffers(spec: &Value, case: &Value, seconds: u64) -> Result<Vec<Value>> {
    let assigned = rows(&spec["guards"])?;
    let checks = rows(&case["buffer_checks"])?;
    if checks.len() != assigned.len() {
        return Err("缓存观测记录不完整".into());
    }
    let mut failures = Vec::new();
    let ticks = seconds * 60;
    for (a, c) in assigned.iter().zip(checks) {
        let keys = rows(&a["items"])?;
        if keys.is_empty() || !equivalent(&c["consumer"], &a["consumer"]) || c["ticks"] != ticks {
            return Err("缓存探针与设备不符".into());
        }
        let mut peak = integer(&c["shortage_ticks"])?;
        for k in ["empty_ticks", "lack_ticks"] {
            let counts = c[k].as_object().ok_or("缓存计数缺失")?;
            if counts.len() != keys.len() {
                return Err("缓存物品种类不符".into());
            }
            for item in keys {
                peak = peak.max(integer(&c[k][text(item)?])?);
            }
        }
        if peak > ticks {
            return Err("缓存空置时间超过测量时长".into());
        }
        if peak > 0 {
            failures.push(c.clone());
        }
    }
    Ok(failures)
}

pub(super) fn meters(spec: &Value, case: &Value, seconds: u64, windows: u64) -> Result<Vec<Value>> {
    check_meters(spec, case, seconds, windows, 1.)
}

fn check_meters(
    spec: &Value,
    case: &Value,
    seconds: u64,
    windows: u64,
    load: f64,
) -> Result<Vec<Value>> {
    let gates = rows(&spec["regulators"])?;
    let checks = rows(&case["metered"])?;
    if gates.len() != checks.len() {
        return Err("供给调节器缺少计数".into());
    }
    let mut failures = Vec::new();
    for (gate, row) in gates.iter().zip(checks) {
        let item = text(&gate["item"])?;
        let lanes = values(&row["lanes"], false)?;
        if !equivalent(&row["tile"], &gate["tile"])
            || row["a"] != item
            || row["ticks"] != seconds * 60
            || row["windows"] != windows
            || lanes.len() != 2
        {
            return Err("供给调节器计量位置或时长不符".into());
        }
        let quantity = lanes.iter().sum::<f64>();
        let allowance = windows as f64 * 48.;
        let expected = num(&gate["step"])? * (seconds * 60) as f64 / num(&gate["cost"])?;
        let full = rows(&spec["sinks"])?
            .iter()
            .any(|p| p["name"] == item && p["rate"].as_f64() == Some(data().belt_rate(item)));
        if !expected.is_finite()
            || quantity > expected + allowance
            || full && quantity < load * expected - allowance
        {
            failures.push(json!({"item":item,"tile":gate["tile"],"expected":expected,"observed":quantity,"allowance":allowance}));
        }
    }
    Ok(failures)
}

fn equipment(c: &mut Value, s: &Spec, activity: bool, ticks: u64) -> Result<()> {
    let spec = &s.raw;
    let expected = integer(&spec["modules"])?;
    let modules = if let Some(grades) = spec.get("module_qualities") {
        grades.clone()
    } else if expected > 0 {
        json!({(spec["quality"]["modules"].as_str().unwrap_or("legendary")):expected})
    } else {
        json!({})
    };
    if c["revived"] != spec["entities"]
        || c["counts"] != s.counts
        || c["equipment"] != s.equipment
        || c["modules"] != expected
        || c["installed"] != expected
        || c["module_qualities"] != modules
    {
        return Err("复建设备或插件数量、品质与蓝图不符".into());
    }
    let mut counts = BTreeMap::new();
    for m in array(&mut c["machines"])? {
        let key = (
            text(&m["name"])?.to_owned(),
            integer(&m["productivity_modules"])?,
            integer(&m["speed_modules"])?,
        );
        *counts.entry(key).or_insert(0usize) += 1;
        array(&mut m["towers"])?;
        if activity {
            let states = m["states"].as_object().ok_or("缺少设备活动记录")?;
            if super::sum_counts(states.values())? != ticks {
                return Err("设备状态记录不完整".into());
            }
            m["busy_fraction"] =
                json!(m["states"]["working"].as_f64().unwrap_or_default() / ticks as f64);
        }
    }
    let measured = counts
        .into_iter()
        .map(|((k, p, s), n)| json!([k, p, s, n]))
        .collect::<Vec<_>>();
    if !equivalent(&json!(measured), &spec["loadouts"]) {
        return Err("机器实际插件与蓝图不符".into());
    }
    Ok(())
}

pub(super) fn pickup_wait(hand: &Value, seconds: u64) -> Result<()> {
    let Some(wait) = hand.get("pickup_wait") else {
        return Ok(());
    };
    let samples = wait
        .as_object()
        .filter(|m| !m.is_empty())
        .ok_or("缺少取料观察记录")?;
    let empty = seconds.saturating_sub(integer(&hand["occupied_ticks"])?.div_ceil(60));
    for (item, record) in samples {
        let first = integer(&record["first_s"])?;
        let last = integer(&record["last_s"])?;
        let count = integer(&record["samples"])?;
        if item.is_empty()
            || first == 0
            || first > last
            || last > seconds
            || count == 0
            || count > last - first + 1
            || (count == 1) != (first == last)
            || count > empty
            || integer(&record["peak_items"])? == 0
        {
            return Err(format!("取料观察记录与采样窗口不符 · {item}"));
        }
    }
    Ok(())
}

pub(super) fn inspect(
    c: &mut Value,
    s: &Spec,
    w: Window,
    cfg: &Options,
    levels: &Value,
) -> Result<()> {
    let spec = &s.raw;
    if c["id"] != spec["id"] || c["surface"] != spec["surface"] {
        return Err("测量对象不符".into());
    }
    environment(spec, c)?;
    super::observations::storage(spec, c, w, &cfg.stall)?;
    super::observations::positions(s, c, cfg.arm_activity)?;
    super::lane_gaps::check(c, cfg.lane_gaps, w)?;
    super::transport::check(c, cfg.transport_load, w)?;
    let mut errors = std::mem::take(&mut c["errors"]);
    let faults = array(&mut errors)?;
    if c["no_target"] != 0
        && !faults.iter().any(|v| {
            v.as_str()
                .is_some_and(|m| m.starts_with("unconnected arms "))
        })
    {
        faults.push(json!(format!("机械臂未接通 · {}", c["no_target"])));
    }
    if let Err(e) = super::liquids::verify(spec, c, w.seconds) {
        faults.push(json!(e));
    }
    if let Err(e) = thermal::verify(
        text(&spec["surface"])?,
        &spec["heating"],
        &c["heating"],
        w.warmup,
        w.seconds,
    ) {
        faults.push(json!(e));
    }
    if !spec["lightning"].is_null() {
        c["lightning"] = spec["lightning"].clone();
    }
    let ticks = 60 * w.seconds;
    if let Err(e) = equipment(c, s, cfg.activity, ticks) {
        faults.push(json!(e));
    }
    array(&mut c["inputs"])?;
    if cfg.arm_activity {
        let count = integer(&c["arms"])? as usize;
        let hands = array(&mut c["hands"])?;
        if count != hands.len() {
            return Err("机械臂统计数量不足".into());
        }
        for h in hands {
            let moved = integer(&h["moved"])?;
            let occupied = integer(&h["occupied_ticks"])?;
            if occupied > ticks
                || super::sum_counts(h["items"].as_object().ok_or("机械臂货物计数缺失")?.values())?
                    != moved
            {
                return Err("机械臂取放计数不符".into());
            }
            pickup_wait(h, w.seconds)?;
            h["rate"] = json!(moved as f64 / w.seconds as f64);
            h["holding_fraction"] = json!(occupied as f64 / ticks as f64);
        }
    }
    super::observations::lanes(c, s, w, cfg.activity, cfg.surface_activity, faults)?;
    if !spec["pipes"].is_null() {
        c["pipe_assignments"] = spec["pipes"].clone();
    }
    if !spec["guards"].is_null() {
        c["buffer_assignments"] = spec["guards"].clone();
    }
    array(&mut c["buffer_checks"])?;
    for fault in buffers(spec, c, w.seconds)? {
        faults.push(json!(buffer_reason(&fault)));
    }
    for fault in check_meters(spec, c, w.seconds, 1, cfg.load.unwrap_or(1.))? {
        faults.push(json!(format!("供给调节器偏差 · {fault}")));
    }
    let targets = rows(&spec["sinks"])?;
    let outputs = array(&mut c["outputs"])?;
    if outputs.len() != targets.len() {
        return Err("实测出口数量不符".into());
    }
    let mut passed = true;
    for (o, sink) in outputs.iter_mut().zip(targets) {
        passed &= outlet(o, sink, w)?;
    }
    if !cfg.period.is_null() && !outputs.is_empty() {
        let (summary, ports) =
            super::delivery::evaluate_at(outputs, &cfg.period, w.seconds, cfg.load.unwrap_or(1.))?;
        for (o, port) in outputs.iter_mut().zip(ports) {
            o["criterion"] = json!("demand");
            o["passed"] = port["passed"].clone();
            o["delivery"] = port;
        }
        passed = summary["passed"] == true;
        c["delivery"] = summary;
    } else if outputs.iter().any(|o| o.get("demand").is_some()) {
        return Err("未声明限速测量但出口含取货记录".into());
    }
    let quality: crate::quality::Quality =
        serde_json::from_value(spec.get("quality").cloned().unwrap_or_else(|| json!({})))
            .map_err(|e| format!("设备品质无效 · {e}"))?;
    let modules = crate::quality::Modules::parse(spec.get("module_settings"), quality.modules)?;
    counters::reconcile(c, levels, quality, modules, w.seconds, &spec["recovery"])?;
    super::nodes::review(spec,c,w,faults)?;
    if let Some(area) = spec["body_area"].as_u64() {
        c["measured_density"] = crate::report::density::measured(area, c);
    }
    if c["counter_residual"] != json!({}) {
        faults.push(json!(format!("生产统计残差 · {}", c["counter_residual"])));
    }
    debug_assert_eq!(s.checksum, digest(text(&spec["text"])?.as_bytes()));
    c["blueprint_sha256"] = json!(s.checksum);
    c["strict_passed"] = json!(
        faults.is_empty()
            && rows(&c["outputs"])?
                .iter()
                .all(|o| o["strict_passed"] == true)
    );
    c["passed"] = json!(passed && faults.is_empty());
    c["errors"] = errors;
    if c["shortage_probe"] == true {
        c["shortfalls"] = super::shortages::inspect(c, s, ticks)?;
    }
    Ok(())
}
