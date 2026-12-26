//! Replay every sampled plot and timing window before comparing block means.
use super::{inputs, name, num, rows, Entry};
use crate::{
    catalog::Rates,
    plan::Answer,
    validation::{self, audit::consistent, benchmark, replicas, timing, Spec},
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
// Rebuild all per-plot decisions before calculating the median of block means.
// Timing and throughput windows are disjoint and have different sample units.
fn verify_run(
    run: &Value,
    spec: Option<&Spec>,
    first: &Spec,
    cfg: &replicas::Settings,
    warmup: u64,
    profile: bool,
    version: &Value,
) -> Answer<()> {
    let s = spec.unwrap_or(first);
    let control = validation::delivery::instrument([&s.raw], &cfg.period);
    if run["version"] != *version || run["control_sha256"] != validation::digest(control.as_bytes())
    {
        return Err("计时所用游戏版本或探针不同".into());
    }
    let windows = rows(&run["windows"])?;
    let mut counters = vec!["wholeUpdate", "entityUpdate", "transportLinesUpdate"];
    if profile {
        counters.extend(["Inserter", "AssemblingMachine"]);
    }
    let timing = timing::summary(windows, &counters)?;
    if windows.len() != cfg.rounds
        || !consistent(&timing, &run["timing"])
        || num(&timing["wholeUpdate"]["mean_us"])? <= 0.
    {
        return Err("计时汇总与窗口不符".into());
    }
    let actual = replicas::evaluate(run, cfg, spec, warmup)?;
    let strict = if cfg.strict && cfg.period.is_null() {
        actual.clone()
    } else {
        replicas::evaluate(
            run,
            &replicas::Settings {
                strict: true,
                period: Value::Null,
                ..cfg.clone()
            },
            spec,
            warmup,
        )?
    };
    if !consistent(&actual, &run["validation"]) || !consistent(&strict, &run["strict_validation"]) {
        return Err("副本验收与原始记录不符".into());
    }
    Ok(())
}

type Runs<'a> = BTreeMap<String, Vec<&'a Value>>;

pub(super) fn blocks<'a>(
    entries: &[Entry],
    a: &'a Value,
    env: &Value,
    cfg: &replicas::Settings,
    profile: bool,
) -> Answer<Runs<'a>> {
    let hashes = a["blueprints"].as_object().ok_or("缺少计时样本标识")?;
    let mut subjects = BTreeMap::new();
    let mut labels = BTreeSet::new();
    for e in entries {
        let id = name(&e.row["name"])?;
        let mut keys = hashes
            .iter()
            .filter(|(_, v)| **v == e.spec.checksum)
            .map(|(k, _)| k);
        let k = if hashes.get(id).is_some_and(|v| *v == e.spec.checksum) {
            id
        } else {
            let k = keys
                .next()
                .ok_or_else(|| format!("{id} 没有匹配的计时记录"))?;
            if keys.next().is_some() {
                return Err(format!("{id} 的计时记录无法唯一识别"));
            }
            k.as_str()
        };
        if id == "empty" || k == "empty" || !labels.insert(k) {
            return Err("计时样本重复或占用保留名".into());
        }
        if let Some(survey) = a.get("transport_survey") {
            let expected = &e.spec.raw["transport_survey"];
            if expected.is_object() && !consistent(expected, &survey[k]) {
                return Err(format!("{k} 的地下连接记录与布局不符"));
            }
        }
        subjects.insert(k, (&e.spec, id));
    }
    if hashes.len() != subjects.len() {
        return Err("计时区组与候选集合不同".into());
    }
    let mut totals = Rates::new();
    for p in rows(&a["targets"])? {
        *totals.entry(name(&p[0])?.into()).or_default() += num(&p[1])?;
    }
    if !consistent(&json!(totals), &env["targets_s"])
        || ["levels", "surface", "dependencies"]
            .into_iter()
            .any(|k| !consistent(&a[k], &env[k]))
    {
        return Err("计时目标、科研、地表或依赖不符".into());
    }
    let warmup = a["warmup"].as_u64().ok_or("缺少计时预热秒数")?;
    cfg.schedule(warmup)?;
    if cfg.check != cfg.consecutive_s * 60
        || cfg.cols.checked_mul(cfg.rows).is_none()
        || !cfg.dx.is_multiple_of(2)
        || !cfg.dy.is_multiple_of(2)
    {
        return Err("计时阵列范围无效".into());
    }
    for e in entries {
        for (dim, step, min) in [("width", cfg.dx, 384), ("height", cfg.dy, 224)] {
            let span = e.spec.raw[dim].as_u64().ok_or("缺少布局边长")?;
            if step < min.max((span + 112).div_ceil(32) * 32) {
                return Err("计时副本间距不足".into());
            }
        }
    }
    let control = validation::supply::control(entries.iter().map(|e| &e.spec.raw));
    if a["control_sha256"] != validation::digest(control.as_bytes()) {
        return Err("阵列探针摘要不同".into());
    }
    let baseline = a["baseline"].as_bool().ok_or("未声明计时基准")?;
    let mut sample_ids = hashes.keys().map(String::as_str).collect::<Vec<_>>();
    if baseline {
        labels.insert("empty");
        sample_ids.push("empty");
    }
    let blocks = rows(&a["blocks"])?;
    let runs = rows(&a["runs"])?;
    if blocks.is_empty()
        || a["repeats"] != blocks.len()
        || blocks.len().checked_mul(labels.len()) != Some(runs.len())
    {
        return Err("缺少完整计时区组".into());
    }
    let mut groups = Runs::new();
    let mut rng = a["seed"].as_u64().ok_or("缺少计时随机种子")?;
    let mut sequence = (0..sample_ids.len()).collect::<Vec<_>>();
    for (i, block) in blocks.iter().enumerate() {
        if i % 2 == 0 {
            benchmark::permute(&mut sequence, &mut rng);
        } else {
            sequence.reverse();
        }
        let order = rows(block)?;
        if order.len() != labels.len()
            || sequence
                .iter()
                .zip(order)
                .any(|(&k, id)| *id != sample_ids[k])
        {
            return Err("计时样本顺序与区组种子不符".into());
        }
        for (j, id) in order.iter().enumerate() {
            let pos = i * labels.len() + j;
            let r = &runs[pos];
            if r["block"] != i + 1
                || r["order"] != j + 1
                || r["sequence"] != pos + 1
                || r["id"] != *id
            {
                return Err("计时顺序与区组不符".into());
            }
            let k = name(id)?;
            let subject = subjects.get(k).map(|(s, _)| *s);
            verify_run(
                r,
                subject,
                subjects[sample_ids[0]].0,
                cfg,
                warmup,
                profile,
                &env["version"],
            )?;
            groups.entry(k.into()).or_default().push(r);
        }
    }
    let empty = baseline_times(&groups)?;
    let mut by_id = Runs::new();
    let mut passed = true;
    let mut strict = true;
    let mut ranking = Vec::new();
    for (k, runs) in groups {
        let (id, count) = subjects
            .get(k.as_str())
            .map_or(("empty", 0), |(_, id)| (*id, cfg.cols * cfg.rows));
        let stats = benchmark::summarize(&runs, &empty, count, profile)?;
        if !consistent(&stats, &a["summary"][&k]) {
            return Err(format!("计时统计与原始窗口不符 · {k}"));
        }
        if count > 0 {
            passed &= stats["passed"] == true;
            strict &= stats["strict_passed"] == true;
            if stats["passed"] == true {
                ranking.push((k, num(&stats["tick_us"])?));
            }
        }
        by_id.insert(id.into(), runs);
    }
    ranking.sort_by(|a, b| a.1.total_cmp(&b.1));
    if a["summary"].as_object().map(|m| m.len()) != Some(labels.len())
        || a["passed"] != passed
        || a["strict_passed"] != strict
        || a["ranked"] != json!(ranking.into_iter().map(|p| p.0).collect::<Vec<_>>())
    {
        return Err("计时样本汇总与区组验收不符".into());
    }
    Ok(by_id)
}

fn baseline_times(groups: &Runs<'_>) -> Answer<Vec<f64>> {
    groups
        .get("empty")
        .into_iter()
        .flatten()
        .map(|r| num(&r["timing"]["wholeUpdate"]["mean_us"]))
        .collect()
}

pub(super) fn timed(entries: &mut [Entry], settings: &Value, env: &Value) -> Answer<Value> {
    let Some(base) = settings.get("timing").filter(|v| !v.is_null()) else {
        if !settings["repetitions"].is_null() {
            return Err("追加区组需要匹配的阵列计时".into());
        }
        return Ok(Value::Null);
    };
    let base = base.get("report").unwrap_or(base);
    let cfg: replicas::Settings = serde_json::from_value(base["array"].clone())
        .map_err(|e| format!("计时阵列配置有误 · {e}"))?;
    let profile = base["profile"].as_bool().ok_or("缺少计时模式")?;
    let mut groups = blocks(entries, base, env, &cfg, profile)?;
    if !settings["repetitions"].is_null() {
        let mut seen = vec![base];
        for trial in rows(&settings["repetitions"])? {
            let a = trial.get("report").unwrap_or(trial);
            if seen.iter().any(|r| r["runs"] == a["runs"]) {
                return Err("重复提交同一计时实验".into());
            }
            seen.push(a);
            if ["array", "profile", "baseline", "warmup"]
                .iter()
                .any(|&k| a[k] != base[k])
            {
                return Err("追加实验配置与主实验不同".into());
            }
            for (k, runs) in blocks(entries, a, env, &cfg, profile)? {
                groups.entry(k).or_default().extend(runs);
            }
        }
    }
    let empty = baseline_times(&groups)?;
    let mut array = json!(cfg);
    array["warmup"] = base["warmup"].clone();
    array["profile"] = json!(profile);
    array["baseline_us"] = if let Some(runs) = groups.get("empty") {
        benchmark::summarize(runs, &[], 0, profile)?["tick_us"].clone()
    } else {
        Value::Null
    };
    for e in entries.iter_mut() {
        let id = name(&e.row["name"])?;
        let runs = &groups[id];
        array["repeats"] = json!(runs.len());
        let mut stats = benchmark::summarize(runs, &empty, cfg.cols * cfg.rows, profile)?;
        let mut lows = Rates::new();
        let mut windows = Vec::new();
        let mut deficits = Vec::new();
        for run in runs {
            windows.extend(
                rows(&run["windows"])?
                    .iter()
                    .map(|w| &w["wholeUpdate"]["mean_us"]),
            );
            deficits.extend(rows(&run["validation"]["defects"])?.iter());
            for (k, v) in inputs(&run["validation"]["minimum"])? {
                lows.entry(k)
                    .and_modify(|low| *low = low.min(v))
                    .or_insert(v);
            }
        }
        stats["minimum"] = json!(lows);
        stats["means_us"] = json!(runs
            .iter()
            .map(|run| &run["timing"]["wholeUpdate"]["mean_us"])
            .collect::<Vec<_>>());
        stats["windows"] = json!(windows);
        stats["deficits"] = json!(deficits);
        if stats["passed"] == true {
            for (key, v) in stats.as_object().unwrap() {
                if key.ends_with("_us") && v.is_number() {
                    e.row["metrics"][key] = v.clone();
                }
            }
        }
        e.row["array"] = stats;
    }
    Ok(array)
}
