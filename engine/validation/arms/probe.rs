use super::*;
use crate::validation::{data, digest, Lab};
use std::collections::BTreeMap;
use std::fmt::Write;

const CONTROL: &str = include_str!("probe.lua");
const ARMS: [&str; 6] = [
    "burner-inserter",
    "inserter",
    "long-handed-inserter",
    "fast-inserter",
    "bulk-inserter",
    "stack-inserter",
];
pub(super) const GRADES: [&str; 5] = ["normal", "uncommon", "rare", "epic", "legendary"];
const MODES: [&str; 13] = [
    "direct",
    "extract",
    "extract-express",
    "feed",
    "feed-running",
    "feed-near",
    "feed-far",
    "feed-mixed",
    "feed-filtered",
    "feed-ug-in",
    "feed-ug-out",
    "feed-single-stack",
    "feed-running-single",
];
const PAYLOADS: [u64; 3] = [4, 8, 12];

pub(super) fn run(w: Window<'_>) -> Result<Value> {
    let levels = crate::plan::Job::parse("{}")?.levels;
    let lab = Lab::new(w.job)?;
    let cfg = json!({"arms":ARMS,"qualities":GRADES,"modes":MODES,"payloads":PAYLOADS,
        "seconds":w.seconds,"warmup":w.warmup,"levels":levels});
    let mut report = lab.benchmark(CONTROL, &cfg, (w.seconds + w.warmup) * 60 + 2, w.fresh)?;
    if report["seconds"] != w.seconds
        || report["warmup"] != w.warmup
        || report["version"]["base"] != data().version
    {
        return Err("机械臂样本的时窗或游戏版本不符".into());
    }
    for (name, level) in &levels {
        if report["tech"][name][0] != u64::from(*level) + 1 {
            return Err(format!("机械臂样本的科技等级不符 {name}"));
        }
    }
    report["control_sha256"] = json!(digest(CONTROL.as_bytes()));
    report["dependencies"] = lab.dependencies;
    probe_csv(&report)?;
    Ok(report)
}

fn rounded(rate: f64) -> String {
    if rate.fract() == 0. {
        return format!("{rate:.0}");
    }
    let mut s = format!("{rate:.4}");
    while s.ends_with('0') && !s.ends_with(".0") {
        s.pop();
    }
    s
}

/// One row per quality and inserter. Only stack inserters are tested at
/// reduced payloads. Empty columns on other rows indicate an absent trial.
pub fn probe_csv(report: &Value) -> Result<String> {
    let count = GRADES.len() * (ARMS.len() * MODES.len() + PAYLOADS.len());
    let records = rows(&report["trials"])?;
    let seconds = integer(&report["seconds"])?;
    if records.len() != count || seconds == 0 {
        return Err(format!("机械臂样本应含 {count} 项非空测量"));
    }
    let mut rates = BTreeMap::new();
    for row in records {
        let quality = text(&row["quality"])?;
        let arm = text(&row["arm"])?;
        let mode = text(&row["mode"])?;
        let payload = row.get("payload").map(integer).transpose()?;
        let rate = num(&row["rate"])?;
        let delivered = row["delivered"].as_object().ok_or("缺少机械臂交货记录")?;
        let total = crate::validation::sum_counts(delivered.values())?;
        if rate <= 0. || !near(total as f64, rate * seconds as f64) {
            return Err(format!("机械臂交货计数不符 {quality}/{arm}/{mode}"));
        }
        if let Some(n) = payload {
            if arm != "stack-inserter"
                || mode != "extract"
                || !PAYLOADS.contains(&n)
                || integer(&row["max_hand"])? != n
            {
                return Err(format!(
                    "机械臂的抓取上限与实测手持量不符 {quality}/{arm}/{n}"
                ));
            }
        }
        if rates.insert((quality, arm, mode, payload), rate).is_some() {
            return Err(format!("机械臂测量重复 {quality}/{arm}/{mode}"));
        }
    }
    let mut csv = format!("quality,arm,{}", MODES.join(","));
    for n in PAYLOADS {
        write!(csv, ",extract-{n}").unwrap();
    }
    csv.push('\n');
    for quality in GRADES {
        for arm in ARMS {
            let required = |mode, payload| {
                rates
                    .get(&(quality, arm, mode, payload))
                    .copied()
                    .ok_or_else(|| format!("机械臂样本不完整 {quality}/{arm}/{mode}"))
            };
            write!(csv, "{quality},{arm}").unwrap();
            for mode in MODES {
                write!(csv, ",{}", rounded(required(mode, None)?)).unwrap();
            }
            for n in PAYLOADS {
                csv.push(',');
                if arm == "stack-inserter" {
                    let rate = required("extract", Some(n))?;
                    let proportional = required("extract", None)? * (n as f64 / 16.);
                    if rate < proportional && !near(rate, proportional) {
                        return Err(format!("限量卸货速率低于满手线性估算 {quality}/{n}"));
                    }
                    csv.push_str(&rounded(rate));
                }
            }
            csv.push('\n');
        }
    }
    Ok(csv)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn matrix() -> Value {
        let mut records = Vec::new();
        for quality in GRADES {
            for arm in ARMS {
                for mode in MODES {
                    records.push(json!({"quality":quality,"arm":arm,"mode":mode,"rate":16,
                    "delivered":{"iron-plate":64}}));
                }
                if arm == "stack-inserter" {
                    for n in PAYLOADS {
                        records.push(
                            json!({"quality":quality,"arm":arm,"mode":"extract","payload":n,
                          "rate":n,"max_hand":n,"delivered":{"iron-plate":4*n}}),
                        );
                    }
                }
            }
        }
        json!({"trials":records,"seconds":4})
    }
    #[test]
    fn exports_every_condition_in_fixed_order() {
        let mut r = matrix();
        let s = probe_csv(&r).unwrap();
        assert_eq!(s.lines().count(), 31);
        assert!(s.lines().nth(1).unwrap().ends_with(",,,"));
        assert!(s.lines().last().unwrap().ends_with(",4,8,12"));
        assert!(s
            .lines()
            .all(|line| line.split(',').count() == 2 + MODES.len() + PAYLOADS.len()));
        r["trials"].as_array_mut().unwrap().reverse();
        assert_eq!(s, probe_csv(&r).unwrap());
        assert_eq!(rounded(17. / 3.), "5.6667");
    }
    #[test]
    fn rejects_missing_duplicate_and_unrecorded_deliveries() {
        let mut m = matrix();
        m["trials"].as_array_mut().unwrap().pop();
        assert!(probe_csv(&m).is_err());
        let mut d = matrix();
        d["trials"][0] = d["trials"][1].clone();
        assert!(probe_csv(&d).is_err());
        let mut empty = matrix();
        empty["trials"][0]["delivered"] = json!({});
        assert!(probe_csv(&empty).is_err());
        let mut h = matrix();
        h["trials"].as_array_mut().unwrap().last_mut().unwrap()["max_hand"] = json!(11);
        assert!(probe_csv(&h).is_err());
    }
}
