//! Matched experiments. Every block contains exactly one replay of each
//! layout, including the optional empty map. Reversed block pairs balance order.

use super::{
    digest, integer, num,
    replicas::{self, Settings},
    rows, text,
    timing::median,
    Lab, Options, Result, Spec,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Experiment {
    cols: Option<usize>,
    rows: Option<usize>,
    copies: Option<usize>,
    dx: Option<u64>,
    dy: Option<u64>,
    rounds: Option<usize>,
    timed: Option<usize>,
    consecutive_s: Option<u64>,
    repeats: Option<usize>,
    profile: bool,
    diagnose: Option<bool>,
    baseline: Option<bool>,
    seed: Option<u64>,
}

impl Experiment {
    fn settings(&self, specs: &[Spec], opts: &Options) -> Result<Settings> {
        let w = opts.window(specs)?;
        let copies = match (self.cols, self.rows, self.copies) {
            (Some(x), Some(y), c)
                if x.checked_mul(y)
                    .is_some_and(|n| n > 0 && c.is_none_or(|k| k == n)) =>
            {
                x * y
            }
            (None, None, n) => n.unwrap_or(32),
            _ => return Err("cols 与 rows 应成对指定，乘积应与 copies 一致".into()),
        };
        let mut out = Settings::for_spec(copies, &specs[0].raw, w)?;
        for s in specs.iter().skip(1) {
            let other = Settings::for_spec(copies, &s.raw, w)?;
            out.dx = out.dx.max(other.dx);
            out.dy = out.dy.max(other.dy);
        }
        for (field, requested) in [(&mut out.dx, self.dx), (&mut out.dy, self.dy)] {
            if let Some(n) = requested {
                if n < *field || n % 2 != 0 {
                    return Err(format!("阵列间距须为偶数且至少为 {field}"));
                }
                *field = n;
            }
        }
        out.cols = self.cols.unwrap_or(out.cols);
        out.rows = self.rows.unwrap_or(out.rows);
        out.rounds = self.rounds.unwrap_or(out.rounds);
        out.timed = self.timed.unwrap_or(out.timed);
        out.consecutive_s = self.consecutive_s.unwrap_or(out.consecutive_s);
        out.check = out.consecutive_s.saturating_mul(60);
        out.diagnose = self.diagnose.unwrap_or(true);
        out.period = opts.period.clone();
        super::delivery::validate_period(&out.period, out.consecutive_s)?;
        out.schedule(w.warmup)?;
        Ok(out)
    }
}

// Fisher–Yates with SplitMix64 makes schedules independent of hash ordering
// and the standard library's choice of random generator.
pub(crate) fn permute(order: &mut [usize], seed: &mut u64) {
    for i in (1..order.len()).rev() {
        *seed = seed.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = *seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        order.swap(i, ((z ^ (z >> 31)) % (i as u64 + 1)) as usize);
    }
}

fn targets(spec: &Spec) -> Result<Vec<(String, f64)>> {
    let mut items = rows(&spec.raw["sinks"])?
        .iter()
        .map(|o| Ok((text(&o["name"])?.to_string(), num(&o["rate"])?)))
        .collect::<Result<Vec<_>>>()?;
    items.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    Ok(items)
}

pub(crate) fn summarize(
    group: &[&Value],
    empty: &[f64],
    copies: usize,
    profile: bool,
) -> Result<Value> {
    let column = |key: &str, stat: &str| {
        group
            .iter()
            .map(|r| num(&r["timing"][key][stat]))
            .collect::<Result<Vec<_>>>()
    };
    let ticks = column("wholeUpdate", "mean_us")?;
    let time = median(ticks.clone());
    let mut failed_copies = 0;
    let mut failures = 0;
    let mut samples = 0;
    let mut strict = 0;
    let mut passed = true;
    for r in group {
        let test = &r["validation"];
        samples += integer(&test["samples"])?;
        failures += integer(&test["failures"])?;
        strict += integer(&r["strict_validation"]["failures"])?;
        passed &= test["passed"] == true;
        let mut rejected = BTreeSet::new();
        for k in ["defects", "buffer_defects", "meter_defects"] {
            for defect in rows(&test[k])? {
                rejected.insert(integer(&defect["plot"])?);
            }
        }
        failed_copies += rejected.len();
    }
    let mut result = json!({"passed":passed,"strict_passed":group.iter().all(|r|r["strict_validation"]["passed"]==true),
        "samples":samples,"failures":failures,"strict_failures":strict,"failed_copies":failed_copies,"tick_us":time,
        "minimum_us":ticks.iter().copied().fold(f64::INFINITY,f64::min),"maximum_us":ticks.iter().copied().fold(0.,f64::max),
        "p95_us":median(column("wholeUpdate","p95_us")?),"entity_us":median(column("entityUpdate","mean_us")?),
        "transport_us":median(column("transportLinesUpdate","mean_us")?)});
    result["tick_blocks_us"] = json!(ticks);
    if ticks.len() > 1 && time > 0. {
        let mean=ticks.iter().sum::<f64>() / ticks.len() as f64;
        let variance=ticks.iter().map(|v| (v-mean).powi(2)).sum::<f64>() / (ticks.len()-1) as f64;
        result["tick_cv"] = json!(variance.sqrt()/mean);
    }
    if copies > 0 {
        result["gross_per_copy_us"] = json!(time / copies as f64);
        if !empty.is_empty() {
            let net = ticks
                .iter()
                .zip(empty)
                .map(|(gross, idle)| (gross - idle) / copies as f64)
                .collect::<Vec<_>>();
            result["net_per_copy_us"] = json!(median(net.clone()));
            result["net_blocks_us"] = json!(net);
        }
    }
    if profile {
        for key in ["Inserter", "AssemblingMachine", "Furnace", "Loader", "electricNetworkUpdate", "fluidFlowUpdate", "scriptUpdate"] {
            if group.iter().any(|r| r["timing"][key].is_null()) {
                continue;
            }
            result[format!("{key}_us")] = json!(median(column(key, "mean_us")?));
        }
    }
    Ok(result)
}

/// Compare equal targets on one surface. Each replay measures per-copy delivery
/// first, followed by disjoint timing windows with the observers disabled.
pub fn benchmark(layouts: &[Value], options: &Value) -> Result<Value> {
    let mut opts = Options::parse(options)?;
    if options.get("job").is_none() {
        opts.job = "benchmark".into();
    }
    if !opts.stall.is_empty() || !opts.shipments.is_null() {
        return Err("阵列计时要求各副本独立连续生产".into());
    }
    let exp: Experiment =
        serde_json::from_value(options.clone()).map_err(|e| format!("计时配置错误 · {e}"))?;
    let repeats = exp.repeats.unwrap_or(4);
    if repeats == 0 {
        return Err("区组数必须为正整数".into());
    }
    let baseline = exp.baseline.unwrap_or(true);
    let (specs, levels) = opts.inputs_with(layouts, Spec::benchmark)?;
    let cfg = exp.settings(&specs, &opts)?;
    let first = &specs[0];
    let expected = targets(first)?;
    let warmup = opts.window(&specs)?.warmup;
    let mut ids = Vec::new();
    let mut hashes = json!({});
    let mut survey = json!({});
    for s in &specs {
        let id = text(&s.raw["id"])?;
        if id == "empty"
            || targets(s)? != expected
            || ["surface", "orbit", "clear_asteroids"]
                .iter()
                .any(|&k| s.raw[k] != first.raw[k])
            || super::native(&s.raw) != super::native(&first.raw)
        {
            return Err(format!("样本 {id} 使用保留名 empty 或地表、出口目标不同"));
        }
        ids.push(id);
        hashes[id] = json!(s.checksum);
        survey[id] = s.raw["transport_survey"].clone();
    }
    if baseline {
        ids.push("empty");
    }
    let lab = Lab::new(&opts.job)?;
    let seed = exp.seed.unwrap_or(1907);
    let mut rng = seed;
    let mut order = (0..ids.len()).collect::<Vec<_>>();
    let mut runs = Vec::new();
    let mut blocks = Vec::new();
    for block in 0..repeats {
        if block % 2 == 0 {
            permute(&mut order, &mut rng);
        } else {
            order.reverse();
        }
        blocks.push(order.iter().map(|&i| ids[i]).collect::<Vec<_>>());
        for (position, &i) in order.iter().enumerate() {
            let s = specs
                .get(i)
                .map_or(replicas::Subject::Empty(first), replicas::Subject::Layout);
            let mut trial = replicas::sample(
                &lab,
                s,
                &cfg,
                warmup,
                &levels,
                exp.profile,
                opts.fresh && runs.is_empty(),
            )?;
            trial["id"] = json!(ids[i]);
            trial["block"] = json!(block + 1);
            trial["order"] = json!(position + 1);
            trial["sequence"] = json!(runs.len() + 1);
            runs.push(trial);
        }
    }
    let mut grouped = BTreeMap::<&str, Vec<&Value>>::new();
    for r in &runs {
        grouped.entry(text(&r["id"])?).or_default().push(r);
    }
    let empty = grouped
        .get("empty")
        .into_iter()
        .flatten()
        .map(|r| num(&r["timing"]["wholeUpdate"]["mean_us"]))
        .collect::<Result<Vec<_>>>()?;
    let mut summary = json!({});
    let mut ranked = Vec::new();
    for (id, group) in grouped {
        let n = if id == "empty" {
            0
        } else {
            cfg.cols * cfg.rows
        };
        let stats = summarize(&group, &empty, n, exp.profile)?;
        if n > 0 && stats["passed"] == true {
            ranked.push((id, num(&stats["tick_us"])?));
        }
        summary[id] = stats;
    }
    ranked.sort_by(|a, b| a.1.total_cmp(&b.1));
    Ok(
        json!({"blueprints":hashes,"transport_survey":survey,"array":cfg,"levels":levels,"surface":first.raw["surface"],"targets":expected,
        "warmup":warmup,"control_sha256":digest(super::supply::control(specs.iter().map(|s|&s.raw)).as_bytes()),"dependencies":lab.dependencies,
        "profile":exp.profile,"seed":seed,"blocks":blocks,"baseline":baseline,"repeats":repeats,
        "units":{"time":"us/update","copy":"us/update/copy","window":"ticks","throughput":"items/s","replicate":"complete block"},
        "statistic":"median of block means","net_statistic":"median paired difference per copy",
        "passed":ranked.len()==specs.len(),"ranked":ranked.iter().map(|p|p.0).collect::<Vec<_>>(),
        "strict_passed":specs.iter().all(|s|summary[s.raw["id"].as_str().unwrap_or_default()]["strict_passed"]==true),
        "runs":runs,"summary":summary}),
    )
}
