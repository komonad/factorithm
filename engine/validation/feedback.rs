//! Use a failed game trace to choose another feasible layout. A prefix can
//! reject a candidate, but only the requested full experiment can certify it.

use super::{digest, rows, text, validate, Options, Result};
use crate::search;
use serde_json::{json, Value};
use std::collections::BTreeSet;

struct Policy {
    limit: u64,
    repair: bool,
    sample: u64,
    options: Value,
}

impl Policy {
    fn parse(config: &Value, overrides: &Value) -> Result<Self> {
        let mut settings = serde_json::to_value(Options::default()).map_err(|e| e.to_string())?;
        for (k, v) in settings.as_object_mut().unwrap() {
            if let Some(value) = overrides.get(k).or_else(|| config.get(k)) {
                *v = value.clone();
            }
        }
        for key in overrides.as_object().ok_or("验收参数应为对象")?.keys() {
            if !matches!(key.as_str(), "candidates" | "repair") && settings.get(key).is_none() {
                return Err(format!("未知验收参数 {key}"));
            }
        }
        if settings["period"].is_null()
            && overrides.get("strict").is_none()
            && config.get("strict").is_none()
        {
            settings["period"] = json!("auto");
        }
        let cfg = Options::parse(&settings)?;
        let limit = match overrides.get("candidates").or_else(|| config.get("keep")) {
            Some(v) => v
                .as_u64()
                .filter(|&n| n > 0)
                .ok_or("实测候选数量应为正整数")?,
            None => 4,
        };
        let sample = match config.get("sample") {
            Some(v) => v.as_u64().filter(|&n| n > 0).ok_or("初筛秒数应为正整数")?,
            None => 15,
        };
        let repair = match overrides.get("repair") {
            Some(v) => v.as_bool().ok_or("repair 应为布尔值")?,
            None => true,
        };
        Ok(Self {
            limit,
            repair,
            sample: if cfg.period.is_null() && cfg.strict && sample < cfg.seconds {
                sample
            } else {
                0
            },
            options: settings,
        })
    }

    fn probe(&self, index: usize) -> Option<Value> {
        if index == 0 || self.sample == 0 {
            return None;
        }
        let mut probe = self.options.clone();
        probe["seconds"] = json!(self.sample);
        probe["copies"] = json!(1);
        Some(probe)
    }
}

/// Select the first candidate meeting all requested game checks. The returned
/// measurement is always a full run, also when the candidate budget runs out.
pub fn generate_verified(config: &Value, options: &Value) -> Result<Value> {
    generate_verified_parallel(config, options, 1)
}

/// Only placement runs in parallel. Every simulation uses the same isolated
/// game lab and completes before the next candidate can be measured.
pub fn generate_verified_parallel(
    config: &Value,
    options: &Value,
    threads: usize,
) -> Result<Value> {
    generate_verified_with_progress(config, options, threads, None)
}

/// Report the layout search before entering the serial simulation phase.
pub fn generate_verified_with_progress(
    config: &Value,
    options: &Value,
    threads: usize,
    progress: Option<&mut dyn FnMut(Value)>,
) -> Result<Value> {
    generate_verified_controlled(
        config,
        options,
        threads,
        crate::SearchControl {
            worker: None,
            progress,
            stop: None,
        },
    )
}

/// A stop signal closes placement and starts verification of the retained pool.
pub fn generate_verified_controlled(
    config: &Value,
    options: &Value,
    threads: usize,
    control: crate::SearchControl<'_>,
) -> Result<Value> {
    let policy = Policy::parse(config, options)?;
    let source = config.to_string();
    let mut search = search::Search::new(&source)?;
    search.run(threads, control)?;
    select(
        policy,
        || search.take_best(),
        |layout, feedback| search::repair(&source, layout, feedback),
        validate,
    )
}

fn diagnosis(report: &Value) -> Result<Value> {
    let case = &report["cases"][0];
    let mut outputs = Vec::new();
    for (index, out) in rows(&case["outputs"])?.iter().enumerate() {
        if out["passed"] == false {
            outputs.push(json!({"index":index,"name":out["name"],"target":out["target"],"minimum":out["minimum"],
                "rate":out["rate"],"criterion":out["criterion"],"strict_failures":out["strict_failures"]}));
        }
    }
    let errors = rows(&case["errors"])?;
    let replicas = &report["replicas"]["validation"];
    let reason = if report["passed"] == true {
        "passed"
    } else if !errors.is_empty() {
        "runtime"
    } else if !outputs.is_empty() {
        "output"
    } else if replicas["passed"] == false {
        "replicas"
    } else {
        return Err("实测缺少失败记录".into());
    };
    Ok(json!({"reason":reason,"errors":errors,"outputs":outputs,"replicas":replicas}))
}

// Compare the overlapping game seconds. A prefix can show a regression
// against the same prefix of a full run without estimating the omitted tail.
fn improving(parent: &Value, current: &Value) -> Option<bool> {
    if parent["warmup"] != current["warmup"] || current["strict"] != true {
        return None;
    }
    let start = current["warmup"].as_u64()? as usize;
    let n = current["seconds"]
        .as_u64()?
        .min(parent["seconds"].as_u64()?) as usize;
    let end = start.checked_add(n)?;
    let cost = |report: &Value| -> Option<(f64, u64, u64)> {
        let mut unmet = 0.;
        let mut misses = 0;
        for out in report["cases"][0]["outputs"].as_array()? {
            let target = out["target"].as_f64()?;
            for sample in out["series"].as_array()?.get(start..end)? {
                let missing = target - sample.as_f64()?;
                if missing > 1e-6 {
                    unmet += missing / target;
                    misses += 1;
                }
            }
        }
        let copies = report["replicas"]["validation"]["failures"]
            .as_u64()
            .unwrap_or(0);
        Some((unmet, misses, copies))
    };
    let (old, misses, copies) = cost(parent)?;
    let (new, short, other) = cost(current)?;
    Some(new + 1e-8 < old || (new - old).abs() <= 1e-8 && (short, other) < (misses, copies))
}

fn select(
    policy: Policy,
    mut next: impl FnMut() -> Result<Option<Value>>,
    mut repair: impl FnMut(&Value, &Value) -> Result<Option<Value>>,
    mut measure: impl FnMut(&Value, &Value) -> Result<Value>,
) -> Result<Value> {
    let mut seen = BTreeSet::new();
    let mut attempts = Vec::<Value>::new();
    let mut pending: Option<(Value, usize)> = None;
    let mut duplicates = 0;
    let mut selected = 0;
    let mut stop = "budget";
    while (attempts.len() as u64) < policy.limit {
        let (mut layout, parent) = match pending.take() {
            Some((layout, parent)) => (layout, Some(parent)),
            None => match next()? {
                Some(layout) => (layout, None),
                None => {
                    stop = "exhausted";
                    break;
                }
            },
        };
        let checksum = digest(text(&layout["blueprint"])?.as_bytes());
        if !seen.insert(checksum.clone()) {
            duplicates += 1;
            if let Some(i) = parent {
                attempts[i]["repair"] = json!("duplicate");
            }
            continue;
        }
        let index = attempts.len();
        let mut record = json!({"blueprint_sha256":checksum,"trial":layout["search"]["trial"],
            "origin":if parent.is_some() {"repair"}else{"search"},"parent":parent});
        let mut rejected = None;
        if let Some(probe) = policy.probe(index) {
            let sample = measure(&layout, &probe)?;
            if sample["passed"] == false {
                rejected = Some((probe, sample));
            } else {
                record["screen"] = json!({"options":probe,"measurement":sample});
            }
        }
        let (phase, settings, report) = match rejected {
            Some((probe, sample)) => ("screen", probe, sample),
            None => (
                "full",
                policy.options.clone(),
                measure(&layout, &policy.options)?,
            ),
        };
        let passed = phase == "full" && report["passed"] == true;
        layout["verified"] = json!(passed);
        record["phase"] = json!(phase);
        record["diagnosis"] = diagnosis(&report)?;
        if !passed && policy.repair && ((index + 1) as u64) < policy.limit {
            record["repair"] = if parent
                .is_some_and(|i| improving(&attempts[i]["measurement"], &report) == Some(false))
            {
                json!("no-progress")
            } else {
                match repair(&layout, &report) {
                    Ok(Some(next)) => {
                        pending = Some((next, index));
                        json!("scheduled")
                    }
                    Ok(None) => json!("unavailable"),
                    Err(e) => json!({"error":e}),
                }
            };
        }
        record["layout"] = layout;
        record["measurement"] = report;
        record["options"] = settings;
        attempts.push(record);
        if passed {
            selected = index;
            stop = "passed";
            break;
        }
    }
    let chosen = attempts
        .get_mut(selected)
        .ok_or("未找到满足约束的布局")?
        .as_object_mut()
        .unwrap();
    let mut out = json!({"verified":stop=="passed","selected":selected,"stop":stop,"duplicates":duplicates,
        "limit":policy.limit,"repair":policy.repair,"sample":policy.sample});
    for key in ["layout", "measurement", "options"] {
        out[key] = chosen.remove(key).unwrap();
    }
    out["attempts"] = Value::Array(attempts);
    Ok(out)
}

#[cfg(test)]
mod tests;
