//! Native Factorio measurements for generated layouts. Browser builds share
//! the layout format and leave game execution to the native runner.

use crate::catalog::data;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

mod arms;
pub use arms::{arm_experiment, probe_csv, relay_csv, transfer_csv};
pub(crate) mod audit;
pub use audit::{audit, review};
pub(crate) mod benchmark;
pub use benchmark::benchmark;
mod book;
pub use book::book;
mod checks;
mod counters;
mod coverage;
pub(crate) mod delivery;
pub use coverage::{coverage, coverage_csv};
mod feedback;
pub use feedback::{
    generate_verified, generate_verified_controlled, generate_verified_parallel,
    generate_verified_with_progress,
};
mod fixtures;
pub use fixtures::microbenchmark;
mod lab;
mod lane_gaps;
mod transport;
mod nodes;
mod liquids;
mod loads;
mod observations;
mod prototypes;
pub use prototypes::export_prototypes;
mod recovery;
pub(crate) mod replicas;
mod shortages;
mod spec;
pub(crate) mod supply;
mod thermal;
pub(crate) mod timing;
mod transfers;
pub(crate) use lab::digest;
use lab::Lab;
pub use lab::{locate, Installation};
pub(crate) use spec::Spec;
pub use transfers::verify_network;
type Result<T> = std::result::Result<T, String>;
const CONTROL: &str = include_str!("validation/lua/simulation.lua");
const TRANSFERS: &str = include_str!("validation/lua/transfers.lua");

fn num(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "缺少有限数值".into())
}
fn integer(v: &Value) -> Result<u64> {
    v.as_u64().ok_or_else(|| "缺少非负整数".into())
}
fn sum_counts<'a>(values: impl Iterator<Item = &'a Value>) -> Result<u64> {
    values.map(integer).try_fold(0u64, |n, q| {
        n.checked_add(q?).ok_or_else(|| "计数超出范围".into())
    })
}
fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少文本字段".into())
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-8 + 1e-9 * a.abs().max(b.abs())
}

fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|x| equivalent(x, v)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| equivalent(x, y))
        }
        _ => a == b,
    }
}

/// Factorio encodes an empty Lua sequence as an empty JSON object.
fn rows(v: &Value) -> Result<&[Value]> {
    match v {
        Value::Array(a) => Ok(a),
        Value::Object(o) if o.is_empty() => Ok(&[]),
        Value::Null => Ok(&[]),
        _ => Err("探针结果应为列表".into()),
    }
}

fn array(v: &mut Value) -> Result<&mut Vec<Value>> {
    if v.as_object().is_some_and(|o| o.is_empty()) {
        *v = json!([]);
    }
    v.as_array_mut().ok_or_else(|| "缺少探针结果列表".into())
}

#[derive(Deserialize, serde::Serialize)]
#[serde(default)]
struct Options {
    warmup: Value,
    seconds: u64,
    strict: bool,
    period: Value,
    #[serde(skip)]
    load: Option<f64>,
    copies: usize,
    job: String,
    native: bool,
    fresh: bool,
    orbit: Option<String>,
    clear_asteroids: bool,
    activity: bool,
    arm_activity: bool,
    surface_activity: bool,
    lane_gaps: bool,
    transport_load: bool,
    stall: Vec<u64>,
    levels: Value,
    shipments: Value,
    id: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            warmup: json!("auto"),
            seconds: 105,
            strict: true,
            period: Value::Null,
            load: None,
            copies: 1,
            job: "verify".into(),
            native: false,
            fresh: false,
            orbit: None,
            clear_asteroids: false,
            activity: true,
            arm_activity: true,
            surface_activity: true,
            lane_gaps: false,
            transport_load: false,
            stall: vec![],
            levels: Value::Null,
            shipments: Value::Null,
            id: None,
        }
    }
}

impl Options {
    fn parse(v: &Value) -> Result<Self> {
        let mut options: Self =
            serde_json::from_value(v.clone()).map_err(|e| format!("验证参数错误 · {e}"))?;
        if v.get("period").is_none() && v.get("strict").is_none() && options.shipments.is_null() {
            options.period = json!("auto");
        }
        if !options.period.is_null() && !options.shipments.is_null() {
            return Err("联运收货端由货运计划控制".into());
        }
        delivery::validate_period(&options.period, options.seconds)?;
        if options.seconds == 0 || options.copies == 0 {
            return Err("测试时长和副本数必须为正整数".into());
        }
        if options.warmup != "auto" && options.warmup.as_u64().is_none_or(|t| t == 0) {
            return Err("预热应为 auto 或正整数秒数".into());
        }
        if options
            .orbit
            .as_ref()
            .is_some_and(|k| k == "space-platform" || !data().surfaces.contains_key(k))
        {
            return Err("平台轨道必须是已知行星".into());
        }
        Ok(options)
    }

    fn window(&self, specs: &[Spec]) -> Result<Window> {
        let thaw = specs.iter().map(|s| s.startup).max().unwrap_or(0);
        let seconds=specs.iter().map(|s|nodes::window(&s.raw)).max().unwrap_or(0).max(self.seconds);
        let warmup = self
            .warmup
            .as_u64()
            .unwrap_or_else(|| 340.max(thaw.saturating_mul(6).div_ceil(5).saturating_add(30)));
        if warmup.saturating_add(seconds) > (u32::MAX as u64 - 2) / 60 {
            return Err("测试时长超出游戏 tick 范围".into());
        }
        if !self.stall.is_empty() && !matches!(self.stall.as_slice(),[a,z] if *a>0&&a<z&&*z<warmup)
        {
            return Err("停机测试必须位于预热期内部".into());
        }
        Ok(Window {
            warmup,
            seconds,
            strict: self.strict,
        })
    }

    fn inputs(&self, layouts: &[Value]) -> Result<(Vec<Spec>, Value)> {
        self.inputs_with(layouts, Spec::build)
    }

    fn inputs_with(
        &self,
        layouts: &[Value],
        build: fn(&Value, &str) -> Result<Spec>,
    ) -> Result<(Vec<Spec>, Value)> {
        let first = layouts.first().ok_or("至少需要一个待测布局")?;
        let default = json!(crate::plan::Job::parse("{}")?.levels);
        let measured = first.get("levels").unwrap_or(&default);
        let levels = if self.levels.is_null() {
            measured.clone()
        } else {
            let mut levels = measured.clone();
            for (k, v) in self.levels.as_object().ok_or("科技配置应为对象")? {
                levels[k] = v.clone();
            }
            levels
        };
        if !levels.is_object() {
            return Err("缺少科技配置".into());
        }
        if (self.orbit.is_some() || self.clear_asteroids)
            && !layouts.iter().any(|v| v["surface"] == "space-platform")
        {
            return Err("轨道参数适用于太空平台".into());
        }
        crate::plan::Job::parse(&json!({"levels": levels}).to_string())?;
        let mut ids = BTreeSet::new();
        let mut result = Vec::new();
        for (i, layout) in layouts.iter().enumerate() {
            let fallback = if layouts.len() == 1 {
                self.id.clone().unwrap_or_else(|| "layout".into())
            } else {
                format!("layout-{}", i + 1)
            };
            let id = layout["id"].as_str().unwrap_or(&fallback);
            if !ids.insert(id.to_owned()) {
                return Err(format!("样本编号重复 · {id}"));
            }
            if let Some(applied) = layout.get("levels") {
                if !equivalent(applied, &levels) {
                    return Err(format!("蓝图科技等级与验证配置不一致 · {id}"));
                }
            }
            let mut spec = build(layout, id).map_err(|e| format!("{id} · {e}"))?;
            if !spec.raw["nodes"].is_null() && (self.copies>1 || !self.shipments.is_null()){
                return Err("图内设施在单一独立地表上测量".into());
            }
            if self.native || self.orbit.is_some() || self.clear_asteroids {
                spec.raw["native"] = json!(true);
            }
            if spec.raw["surface"] == "space-platform"
                && (self.orbit.is_some() || self.clear_asteroids)
            {
                spec.raw["orbit"] = json!(self.orbit.as_deref().unwrap_or("nauvis"));
                spec.raw["clear_asteroids"] = json!(self.clear_asteroids);
            }
            if self.load.is_some() {
                spec.raw["load_inputs"] = json!(layout["inputs_s"]
                    .as_object()
                    .into_iter()
                    .flat_map(|r| r.keys())
                    .collect::<Vec<_>>());
            }
            result.push(spec);
        }
        Ok((result, levels))
    }
}

#[derive(Clone, Copy)]
struct Window {
    warmup: u64,
    seconds: u64,
    strict: bool,
}

fn native(spec: &Value) -> bool {
    spec["native"] == true || !spec["heating"].is_null() || !spec["lightning"].is_null()
}

/// Rebuild a test specification from the exchange string and its declared ports.
pub fn specimen(layout: &Value, id: &str) -> Result<Value> {
    Ok(Spec::build(layout, id)?.raw)
}

fn batches(specs: &[Spec]) -> Vec<Vec<usize>> {
    // Native planets have one set of production counters. A second plot on
    // the same planet must run in a separate save replay.
    let mut groups = Vec::<Vec<usize>>::new();
    for (i, spec) in specs.iter().enumerate() {
        let single = native(&spec.raw) && spec.raw["surface"] != "space-platform";
        if let Some(group) = groups.iter_mut().find(|group| {
            if !spec.raw["nodes"].is_null() || !specs[group[0]].raw["nodes"].is_null() {
                return false;
            }
            if specs[group[0]].raw["hand_limits"] != spec.raw["hand_limits"] {
                return false;
            }
            !single
                || !group.iter().any(|&j| {
                    native(&specs[j].raw) && specs[j].raw["surface"] == spec.raw["surface"]
                })
        }) {
            group.push(i);
        } else {
            groups.push(vec![i]);
        }
    }
    groups
}

/// Validate one generated layout in an isolated game instance.
pub fn validate(layout: &Value, options: &Value) -> Result<Value> {
    measure(std::slice::from_ref(layout), options)
}

/// Measure layouts together on independent surfaces or in separate native runs.
pub fn measure(layouts: &[Value], options: &Value) -> Result<Value> {
    if loads::requested(options) {
        return loads::run(layouts, options, None);
    }
    measure_at(layouts, options, None)
}

fn measure_at(layouts: &[Value], options: &Value, load: Option<f64>) -> Result<Value> {
    let mut cfg = Options::parse(options)?;
    cfg.load = load;
    let (specs, levels) = cfg.inputs(layouts)?;
    let window = cfg.window(&specs)?;
    if cfg.copies > 1 {
        for spec in &specs {
            replicas::Settings::for_spec(cfg.copies, &spec.raw, window)?.schedule(window.warmup)?;
        }
    }
    let control = delivery::instrument(specs.iter().map(|s| &s.raw), &cfg.period);
    let control = loads::instrument(control, load);
    let control = observations::pickups(control, cfg.arm_activity);
    let control = loads::shortages(control, cfg.arm_activity, load);
    let control = lane_gaps::instrument(control, cfg.lane_gaps);
    let control = transport::instrument(control, cfg.transport_load);
    let control = transport::suspension(control, !cfg.stall.is_empty());
    let groups = batches(&specs);
    if !cfg.shipments.is_null() && groups.len() != 1 {
        return Err("联运实验需要互相独立的地表".into());
    }
    let lab = Lab::new(&cfg.job)?;
    let mut result = Value::Null;
    let mut cases = vec![Value::Null; specs.len()];
    for (i, indices) in groups.iter().enumerate() {
        let raw = indices
            .iter()
            .map(|&index| &specs[index].raw)
            .collect::<Vec<_>>();
        let mut args = json!({"cases":raw,"warmup":window.warmup,"seconds":window.seconds,"levels":levels,
            "activity":cfg.activity,"arm_activity":cfg.arm_activity,"surface_activity":cfg.surface_activity,
            "materials":data().materials()});
        if !cfg.stall.is_empty() {
            args["stall"] = json!(cfg.stall);
        }
        if !cfg.shipments.is_null() {
            args["shipments"] = cfg.shipments.clone();
            std::fs::write(lab.script.join("transfers.lua"), TRANSFERS)
                .map_err(|e| e.to_string())?;
        }
        let mut report = lab.benchmark(
            &control,
            &args,
            60 * (window.warmup + window.seconds) + 2,
            i == 0 && cfg.fresh,
        )?;
        if report["seconds"] != window.seconds
            || report["warmup"] != window.warmup
            || !equivalent(&report["levels"], &levels)
        {
            return Err("实测时窗或科技配置与请求不一致".into());
        }
        if report["version"]["base"] != data().version {
            return Err("游戏版本与原型数据不一致".into());
        }
        let actual = std::mem::take(&mut report["cases"]);
        let rows = rows(&actual)?;
        if rows.len() != indices.len() {
            return Err("样本数与验证任务不符".into());
        }
        for (&index, c) in indices.iter().zip(rows) {
            let mut c = c.clone();
            let s = &specs[index];
            checks::inspect(&mut c, s, window, &cfg, &levels)
                .map_err(|e| format!("{} · {e}", s.raw["id"]))?;
            cases[index] = c;
        }
        if i == 0 {
            result = report;
        } else if report["version"] != result["version"] {
            return Err("测量期间游戏版本改变".into());
        }
    }
    if cfg.copies > 1 {
        for (s, c) in specs.iter().zip(&mut cases) {
            if c["passed"] != true {
                continue;
            }
            let proof = replicas::qualify(&lab, s, cfg.copies, window, &levels, &cfg.period)?;
            if proof["strict_validation"]["passed"] != true {
                c["strict_passed"] = json!(false);
            }
            if proof["validation"]["passed"] != true {
                c["single_passed"] = json!(true);
                c["passed"] = json!(false);
            }
            if specs.len() == 1 {
                result["replicas"] = proof;
            } else {
                c["replicas"] = proof;
            }
        }
    }
    let passed = cases.iter().all(|c| c["passed"] == true);
    if let Some(factor) = load {
        result["demand_fraction"] = json!(factor);
    }
    result["strict_passed"] = json!(cases.iter().all(|c| c["strict_passed"] == true));
    result["copies"] = json!(cfg.copies);
    result["cases"] = json!(cases);
    result["passed"] = json!(passed);
    result["dependencies"] = lab.dependencies.clone();
    result["control_sha256"] = json!(digest(control.as_bytes()));
    if !cfg.shipments.is_null() {
        result["shipments"] = cfg.shipments.clone();
        result["transfers_sha256"] = json!(digest(TRANSFERS.as_bytes()));
    }
    result["activity"] = json!(cfg.activity);
    result["arm_activity"] = json!(cfg.arm_activity);
    result["surface_activity"] = json!(cfg.surface_activity);
    result["strict"] = json!(cfg.strict);
    if !cfg.period.is_null() {
        result["period"] = cfg.period;
    }
    result["stall"] = json!(cfg.stall);
    result["warmup_policy"] = cfg.warmup;
    Ok(result)
}

#[cfg(test)]
mod tests;
