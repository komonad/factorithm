//! Probe every replica on a continuous game-time window before the uninstrumented
//! timing windows. Counters from different locations are never pooled for acceptance.

use super::{
    array, checks, integer,
    lab::{config_path, Lab},
    num, rows, text, thermal, timing, Result, Spec, Window,
};
use crate::catalog::{data, Rates};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Settings {
    pub cols: usize,
    pub rows: usize,
    pub dx: u64,
    pub dy: u64,
    pub rounds: usize,
    pub timed: usize,
    pub check: u64,
    pub diagnose: bool,
    pub strict: bool,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub period: Value,
    pub consecutive_s: u64,
}

impl Settings {
    pub(super) fn for_spec(copies: usize, spec: &Value, window: Window) -> Result<Self> {
        let cols = (1..=copies.min(4))
            .rev()
            .find(|k| copies.is_multiple_of(*k))
            .ok_or("副本数量应为正数")?;
        let spacing = |length: &str, minimum: u64| -> Result<u64> {
            Ok(minimum.max(32 * (integer(&spec[length])? + 112).div_ceil(32)))
        };
        Ok(Self {
            cols,
            rows: copies / cols,
            dx: spacing("width", 384)?,
            dy: spacing("height", 224)?,
            rounds: 8,
            timed: 900,
            check: 166.max(window.seconds) * 60,
            diagnose: true,
            strict: window.strict,
            period: Value::Null,
            consecutive_s: 166.max(window.seconds),
        })
    }

    pub(crate) fn schedule(&self, warmup: u64) -> Result<(Value, u64, u64)> {
        let start = warmup
            .saturating_add(self.consecutive_s)
            .saturating_add(1)
            .saturating_mul(60);
        let total = start
            .saturating_add(self.rounds.saturating_mul(self.timed) as u64)
            .saturating_add(1);
        if total > u32::MAX as u64
            || self.rounds == 0
            || self.consecutive_s == 0
            || self.timed == 0
            || self.cols == 0
            || self.rows == 0
            || self.dy.saturating_mul(self.rows as u64) > 2_000_000
            || self.dx.saturating_mul(self.cols as u64) > 2_000_000
        {
            return Err("副本时窗或地图范围无效".into());
        }
        let mut actual = json!(self);
        actual["rounds"] = json!(0);
        actual["check"] = json!(self.consecutive_s * 60);
        actual["timed"] = json!(total);
        Ok((actual, total, start))
    }
}

// A stand-alone tunnel mouth can act as a lane filter. During an as-built
// benchmark every observed free end must match the decoded entity and position.
// Acceptance specs have no transport survey and require an empty error list.
fn matches_transport_survey(raw: &Value, errors: &Value) -> Result<bool> {
    let expected = rows(&raw["transport_survey"]["unpaired_belts"])?;
    let actual = rows(errors)?;
    if expected.len() != actual.len() {
        return Ok(false);
    }
    let entries = |items: &[Value]| {
        items
            .iter()
            .map(|v| text(v).map(str::to_owned))
            .collect::<Result<BTreeSet<_>>>()
    };
    Ok(entries(expected)? == entries(actual)?)
}

pub(crate) fn evaluate(
    report: &Value,
    cfg: &Settings,
    spec: Option<&Spec>,
    warmup: u64,
) -> Result<Value> {
    let count = if spec.is_some() {
        cfg.cols * cfg.rows
    } else {
        0
    };
    let plots = rows(&report["plots"])?;
    if plots.len() != count || report["elapsed"] != cfg.consecutive_s * 60 {
        return Err("副本数量或连续观测时长不符".into());
    }
    let raw = spec.map_or(&Value::Null, |s| &s.raw);
    let targets = rows(&raw["sinks"])?;
    let mut positions = BTreeSet::new();
    let mut defects = Vec::new();
    let mut guards = Vec::new();
    let mut meters = Vec::new();
    let mut minimum = Rates::new();
    let mut maximum = Rates::new();
    let mut cycles = Vec::new();
    let mut missing = 0;
    let mut observed = 0;
    for (index, plot) in plots.iter().enumerate() {
        let i = index + 1;
        if !matches_transport_survey(raw, &plot["errors"])?
            || plot["entities"] != raw["entities"]
            || plot["modules"] != raw["modules"]
        {
            return Err(format!("副本 {i} 复建失败 · {}", plot["errors"]));
        }
        checks::environment(raw, plot)?;
        super::liquids::verify(raw, plot, cfg.consecutive_s)?;
        thermal::verify(
            text(&raw["surface"])?,
            &raw["heating"],
            &plot["heating"],
            warmup,
            cfg.consecutive_s,
        )?;
        let coords = (num(&plot["x"])?.to_bits(), num(&plot["y"])?.to_bits());
        if !positions.insert(coords) {
            return Err("副本位置重复".into());
        }
        for mut fault in checks::buffers(raw, plot, cfg.consecutive_s)? {
            fault["plot"] = json!(i);
            guards.push(fault);
        }
        for mut fault in checks::meters(raw, plot, cfg.consecutive_s, 1)? {
            fault["plot"] = json!(i);
            meters.push(fault);
        }
        let outputs = rows(&plot["outputs"])?;
        if outputs.len() != targets.len() {
            return Err(format!("副本 {i} 出口数量不符"));
        }
        if !cfg.period.is_null() {
            let (cycle, ports) =
                super::delivery::evaluate(outputs, &cfg.period, cfg.consecutive_s)?;
            if cycle["passed"] != true {
                missing += 1;
                defects.push(json!({"plot":i,"cycle":cycle,"ports":ports}));
            }
            cycles.push(cycle);
        }
        for (o, t) in outputs.iter().zip(targets) {
            let k = text(&o["item"])?;
            let rate = num(&o["target"])?;
            let series = checks::values(&o["samples"], data().is_fluid(k))?;
            if t["name"] != k
                || !super::near(rate, num(&t["rate"])?)
                || series.len() as u64 != cfg.consecutive_s
            {
                return Err(format!("副本 {i} 出口目标或样本不符 · {k}"));
            }
            let low = series.iter().copied().fold(f64::INFINITY, f64::min);
            let high = series.iter().copied().fold(0., f64::max);
            minimum
                .entry(k.into())
                .and_modify(|v| *v = v.min(low))
                .or_insert(low);
            maximum
                .entry(k.into())
                .and_modify(|v| *v = v.max(high))
                .or_insert(high);
            let n = checks::failures(k, rate, &series, None, cfg.strict)?;
            if cfg.period.is_null() && n > 0 {
                missing += n;
                defects.push(json!({"plot":i,"item":k,"minimum":low,"mean":series.iter().sum::<f64>()/series.len()as f64,"failures":n}));
            }
            observed += series.len();
        }
    }
    let mut summary = json!({"copies":count,"outputs":count*targets.len(),"samples":observed,"failures":missing,
        "minimum":minimum,"maximum":maximum,"defects":defects,"passed":missing==0&&guards.is_empty()&&meters.is_empty()});
    if !cycles.is_empty() {
        summary["delivery"] = json!(cycles);
    }
    if !rows(&raw["guards"])?.is_empty() {
        summary["guarded_consumers"] = json!(count * rows(&raw["guards"])?.len());
        summary["buffer_defects"] = json!(guards);
    }
    if !rows(&raw["regulators"])?.is_empty() {
        summary["metered_branches"] = json!(count * rows(&raw["regulators"])?.len());
        summary["meter_defects"] = json!(meters);
    }
    Ok(summary)
}

pub(super) enum Subject<'a> {
    Layout(&'a Spec),
    Empty(&'a Spec),
}

pub(super) fn sample(
    lab: &Lab,
    subject: Subject<'_>,
    cfg: &Settings,
    warmup: u64,
    levels: &Value,
    profile: bool,
    fresh: bool,
) -> Result<Value> {
    let (schedule, ticks, first) = cfg.schedule(warmup)?;
    let (spec, reference) = match subject {
        Subject::Layout(s) => (Some(s), None),
        Subject::Empty(s) => (None, Some(&s.raw)),
    };
    let mut cases = Vec::new();
    let mut materials = BTreeSet::new();
    if let Some(s) = spec {
        cases.push(&s.raw);
        for outlet in rows(&s.raw["sinks"])? {
            materials.insert(text(&outlet["name"])?);
        }
    }
    let input = json!({"cases":cases,"reference":reference,"array":schedule,"levels":levels,"warmup":warmup,"materials":materials});
    let control = super::delivery::instrument(spec.map(|s| &s.raw).or(reference), &cfg.period);
    lab.configure(&control, &input)?;
    let save = lab.create(fresh)?;
    lab.clear("array.json")?;
    let mode = if profile {
        "all"
    } else {
        "wholeUpdate,entityUpdate,transportLinesUpdate"
    };
    let log = lab.command(
        "array",
        &[
            "--benchmark",
            &config_path(&save)?,
            "--benchmark-ticks",
            &ticks.to_string(),
            "--benchmark-verbose",
            mode,
        ],
        5400,
    )?;
    let mut report = lab.read("array.json")?;
    if report["version"]["base"] != data().version {
        return Err("阵列测试的游戏版本不一致".into());
    }
    if report["warmup"] != warmup || !super::equivalent(&report["levels"], levels) {
        return Err("阵列测试科技等级或预热时间不一致".into());
    }
    let validation = evaluate(&report, cfg, spec, warmup)?;
    let (windows, timing) = timing::windows(&log, first, cfg.rounds, cfg.timed, profile)?;
    let strict_validation = if cfg.strict && cfg.period.is_null() {
        validation.clone()
    } else {
        let strict_cfg = Settings {
            strict: true,
            period: Value::Null,
            ..cfg.clone()
        };
        evaluate(&report, &strict_cfg, spec, warmup)?
    };
    if strict_validation["passed"] == true {
        for plot in array(&mut report["plots"])? {
            if let Some(object) = plot.as_object_mut() {
                object.remove("machines");
            }
        }
    }
    Ok(
        json!({"control_sha256":super::digest(control.as_bytes()),"validation":validation,"strict_validation":strict_validation,"timing":timing,"windows":windows,"produced_s":report["flows"],
        "version":report["version"],"environment":report["environment"],"plots":report["plots"],"elapsed":report["elapsed"]}),
    )
}

pub(super) fn qualify(
    lab: &Lab,
    s: &Spec,
    copies: usize,
    w: Window,
    levels: &Value,
    period: &Value,
) -> Result<Value> {
    let mut settings = Settings::for_spec(copies, &s.raw, w)?;
    settings.period = period.clone();
    let raw = sample(
        lab,
        Subject::Layout(s),
        &settings,
        w.warmup,
        levels,
        false,
        false,
    )?;
    Ok(
        json!({"blueprint_sha256":s.checksum,"surface":s.raw["surface"],"settings":settings,"control_sha256":raw["control_sha256"],
        "validation":raw["validation"],"strict_validation":raw["strict_validation"],"elapsed":raw["elapsed"],"plots":raw["plots"],
        "benchmark":{"warmup":w.warmup,"timing":raw["timing"],"windows":raw["windows"]}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observations_match_both_the_kind_and_location_of_each_free_end() {
        let one = "underground express-underground-belt (1.5,2.5)";
        let two = "underground turbo-underground-belt (2.5,5.5)";
        let raw = json!({"transport_survey":{"unpaired_belts":[one,two]}});
        assert!(matches_transport_survey(&raw, &json!([two, one])).unwrap());
        for errors in [
            json!([]),
            json!([one]),
            json!([one, one]),
            json!([one, "power"]),
            json!([one, two, "power"]),
        ] {
            assert!(!matches_transport_survey(&raw, &errors).unwrap());
        }
        assert!(!matches_transport_survey(&json!({}), &json!([one])).unwrap());
    }
}
