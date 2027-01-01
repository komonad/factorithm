//! Re-derive acceptance from archived measurements without installing or
//! starting Factorio. The exchange string, declared ports and measurement
//! settings come from the caller so an archive cannot relax its own limits.

use super::{
    checks, digest, equivalent, lab, near, num,
    replicas::{self, Settings},
    rows, text, timing, Options, Result, Spec, Window, TRANSFERS,
};
use crate::catalog::data;
use serde_json::{json, Value};

pub(crate) fn consistent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() || y.is_f64() => {
            x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| near(x, y))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(l, r)| consistent(l, r))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|z| consistent(v, z)))
        }
        _ => a == b,
    }
}

fn check_replica(
    proof: &Value,
    spec: &Spec,
    copies: usize,
    w: Window,
    period: &Value,
) -> Result<(Value, Value)> {
    let mut cfg = Settings::for_spec(copies, &spec.raw, w)?;
    cfg.period = period.clone();
    if (proof.get("control_sha256").is_some() || spec.raw["liquid_controls"].is_array())
        && proof["control_sha256"]
            != digest(super::delivery::instrument([&spec.raw], period).as_bytes())
    {
        return Err("副本测量探针摘要不匹配".into());
    }
    if proof["blueprint_sha256"] != spec.checksum
        || proof["surface"] != spec.raw["surface"]
        || !equivalent(&proof["settings"], &json!(cfg))
    {
        return Err("副本验证的蓝图、地表或布局参数不同".into());
    }
    let benchmark = &proof["benchmark"];
    let times = rows(&benchmark["windows"])?;
    if benchmark["warmup"] != w.warmup || times.len() != cfg.rounds {
        return Err("副本计时时窗不符".into());
    }
    let timing = timing::summary(
        times,
        &["wholeUpdate", "entityUpdate", "transportLinesUpdate"],
    )?;
    if !consistent(&timing, &benchmark["timing"]) || num(&timing["wholeUpdate"]["mean_us"])? <= 0. {
        return Err("副本计时汇总不符".into());
    }
    let computed = replicas::evaluate(proof, &cfg, Some(spec), w.warmup)?;
    let strict = replicas::evaluate(
        proof,
        &Settings {
            strict: true,
            period: Value::Null,
            ..cfg
        },
        Some(spec),
        w.warmup,
    )?;
    if !consistent(&computed, &proof["validation"])
        || !consistent(&strict, &proof["strict_validation"])
    {
        return Err("副本吞吐量与验收结论不符".into());
    }
    Ok((computed, strict))
}

fn conditions(
    cfg: &Options,
    w: Window,
    levels: &Value,
    report: &Value,
    control: &str,
) -> Result<()> {
    if report["period"] != cfg.period {
        return Err("归档交付周期与请求不符".into());
    }
    let expected = json!({"strict":cfg.strict,"warmup":w.warmup,"seconds":w.seconds,"warmup_policy":cfg.warmup,
        "levels":levels,"activity":cfg.activity,"arm_activity":cfg.arm_activity,"surface_activity":cfg.surface_activity,
        "stall":cfg.stall,"copies":cfg.copies,"control_sha256":digest(control.as_bytes())});
    for (key, v) in expected.as_object().unwrap() {
        if !equivalent(v, &report[key]) {
            return Err(format!("归档测量条件不一致 · {key}"));
        }
    }
    if report["version"]["base"] != data().version {
        return Err("游戏版本不一致".into());
    }
    lab::verify_dependencies(report)?;
    if !cfg.shipments.is_null() {
        if report["transfers_sha256"] != digest(TRANSFERS.as_bytes())
            || report["shipments"] != cfg.shipments
            || !report["cargo"].is_object()
        {
            return Err("联运参数、探针或货量证据不符".into());
        }
    } else if report.get("transfers_sha256").is_some() || report.get("cargo").is_some() {
        return Err("测量包含未声明的联运".into());
    }
    Ok(())
}

/// Verify that an accepted native measurement still matches the layouts,
/// declared options, game data and probe code. No local game files are read.
pub fn audit(layouts: &[Value], report: &Value, options: &Value) -> Result<Value> {
    let summary = review(layouts, report, options)?;
    if summary["passed"] != true {
        return Err("实测未通过验收".into());
    }
    Ok(summary)
}

/// Replay the decision for complete measurements, including shortfalls.
/// A failed throughput criterion is distinct from inconsistent evidence.
pub fn review(layouts: &[Value], report: &Value, options: &Value) -> Result<Value> {
    if super::loads::requested(options) {
        return super::loads::run(layouts, options, Some(report));
    }
    review_at(layouts, report, options, None)
}

pub(super) fn review_at(
    layouts: &[Value],
    report: &Value,
    options: &Value,
    load: Option<f64>,
) -> Result<Value> {
    if report["demand_fraction"] != json!(load) {
        return Err("归档取货负载比例不符".into());
    }
    let mut cfg = Options::parse(options)?;
    cfg.load = load;
    let (specs, levels) = cfg.inputs(layouts)?;
    let w = cfg.window(&specs)?;
    let control = super::delivery::instrument(specs.iter().map(|s| &s.raw), &cfg.period);
    let control = super::loads::instrument(control, load);
    // Archives with the original hand counter script contain no pickup samples.
    let legacy = cfg.arm_activity && report["control_sha256"] == digest(control.as_bytes());
    let control = super::observations::pickups(control, cfg.arm_activity && !legacy);
    let pressure =
        cfg.arm_activity && !legacy && report["control_sha256"] != digest(control.as_bytes());
    let control = super::loads::shortages(control, pressure, load);
    let control = super::lane_gaps::instrument(control, cfg.lane_gaps);
    let control = super::transport::instrument(control, cfg.transport_load);
    let control = super::transport::suspension(control, !cfg.stall.is_empty());
    conditions(&cfg, w, &levels, report, &control)?;
    let cases = rows(&report["cases"])?;
    if cases.len() != specs.len() {
        return Err("归档蓝图数量不符".into());
    }
    let mut verified = Vec::new();
    for (s, c) in specs.iter().zip(cases) {
        let id = text(&s.raw["id"])?;
        if pressure != (c["shortage_probe"] == true)
            || (!pressure
                && (c.get("pipe_segments").is_some()
                    || c.get("shortfalls").is_some()
                    || rows(&c["machines"])?
                        .iter()
                        .any(|r| r.get("shortages").is_some())))
        {
            return Err(format!("{id} · 供料观察记录与脚本不符"));
        }
        if legacy
            && rows(&c["hands"])?
                .iter()
                .any(|h| h.get("pickup_wait").is_some())
        {
            return Err(format!("{id} · 测量脚本不支持取料观察记录"));
        }
        if c["blueprint_sha256"] != s.checksum || !rows(&c["errors"])?.is_empty() {
            return Err(format!("{id} · 蓝图摘要不同或检测到运行错误"));
        }
        let proof = if specs.len() == 1 {
            &report["replicas"]
        } else {
            &c["replicas"]
        };
        let mut observed = c.clone();
        observed
            .as_object_mut()
            .ok_or("测量样本格式错误")?
            .remove("single_passed");
        checks::inspect(&mut observed, s, w, &cfg, &levels).map_err(|e| format!("{id} · {e}"))?;
        let strict = if cfg.copies > 1 && observed["passed"] == true {
            let (computed, strict) = check_replica(proof, s, cfg.copies, w, &cfg.period)
                .map_err(|e| format!("{id} · {e}"))?;
            if computed["passed"] != true {
                observed["single_passed"] = json!(true);
                observed["passed"] = json!(false);
            }
            Some(strict)
        } else {
            if !proof.is_null() {
                return Err(format!("{id} · 有未声明的副本测量"));
            }
            None
        };
        if strict.as_ref().is_some_and(|s| s["passed"] != true) {
            observed["strict_passed"] = json!(false);
        }
        if !consistent(&observed, c) {
            return Err(format!("{id} · 测量汇总与原始记录不一致"));
        }
        let outputs = rows(&observed["outputs"])?;
        verified.push(json!({"id":id,"blueprint_sha256":s.checksum,"surface":s.raw["surface"],
            "outputs":outputs.len(),"samples":outputs.len()as u64*w.seconds,"replica_validation":strict,
            "strict_passed":observed["strict_passed"],"passed":observed["passed"]}));
    }
    let passed = verified.iter().all(|v| v["passed"] == true);
    if report["passed"] != passed {
        return Err("归档验收汇总不一致".into());
    }
    let strict = verified.iter().all(|v| v["strict_passed"] == true);
    if report["strict_passed"] != strict {
        return Err("归档逐秒验收汇总不一致".into());
    }
    Ok(
        json!({"passed":passed,"strict_passed":strict,"strict":cfg.strict,"warmup":w.warmup,
        "seconds":w.seconds,"copies":cfg.copies,"cases":verified}),
    )
}
