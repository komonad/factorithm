//! Factorio emits one CSV row per update, with integer nanoseconds.
//! Only ticks entirely after the observation window enter the timing sample.

use super::{num, Result};
use serde_json::{json, Value};

pub(super) fn median(mut sorted: Vec<f64>) -> f64 {
    sorted.sort_unstable_by(f64::total_cmp);
    let m = sorted.len() / 2;
    (sorted[m] + sorted[(sorted.len() - 1) / 2]) * 0.5
}

pub(super) fn windows(
    log: &str,
    first: u64,
    count: usize,
    length: usize,
    profile: bool,
) -> Result<(Value, Value)> {
    let mut names = vec!["wholeUpdate", "entityUpdate", "transportLinesUpdate"];
    if profile {
        names.extend(["Inserter", "AssemblingMachine"]);
        if let Some(header) = log.lines().find(|line| line.starts_with("tick,")) {
            for key in ["Furnace", "Loader", "electricNetworkUpdate", "fluidFlowUpdate", "scriptUpdate"] {
                if header.split(',').any(|field| field == key) {
                    names.push(key);
                }
            }
        }
    }
    let mut columns = Vec::new();
    let mut rows = vec![Vec::<f64>::new(); names.len()];
    let mut windows = Vec::new();
    let mut expected = first;
    if count == 0 || length == 0 {
        return Err("计时窗口不能为空".into());
    }
    for line in log.lines() {
        if line.starts_with("tick,") {
            let fields = line.split(',').collect::<Vec<_>>();
            columns = names
                .iter()
                .map(|k| {
                    fields
                        .iter()
                        .position(|v| v == k)
                        .ok_or_else(|| format!("计时日志缺少 {k}"))
                })
                .collect::<Result<Vec<_>>>()?;
            continue;
        }
        let Some(tick) = line
            .strip_prefix('t')
            .and_then(|s| s.split_once(','))
            .and_then(|p| p.0.parse::<u64>().ok())
        else {
            continue;
        };
        if tick < first {
            continue;
        }
        if tick != expected || columns.is_empty() {
            return Err(format!("计时窗口缺少 tick {expected}"));
        }
        let values = line.split(',').collect::<Vec<_>>();
        for (sample, &i) in rows.iter_mut().zip(&columns) {
            let ns = values
                .get(i)
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or("计时日志采样无效")?;
            sample.push(ns as f64 / 1000.);
        }
        expected += 1;
        if rows[0].len() == length {
            let mut window = json!({});
            for (key, sample) in names.iter().zip(&mut rows) {
                sample.sort_unstable_by(f64::total_cmp);
                let mid = (sample[(length - 1) / 2] + sample[length / 2]) * 0.5;
                let mean = sample.iter().sum::<f64>() / length as f64;
                window[*key] =
                    json!({"mean_us":mean,"median_us":mid,"p95_us":sample[length*95/100]});
                sample.clear();
            }
            windows.push(window);
            if windows.len() == count {
                break;
            }
        }
    }
    if windows.len() != count {
        return Err(format!(
            "计时日志仅有 {} 个完整窗口，预期 {count}",
            windows.len()
        ));
    }
    let timing = summary(&windows, &names)?;
    Ok((json!(windows), timing))
}

pub(crate) fn summary(windows: &[Value], names: &[&str]) -> Result<Value> {
    let count = windows.len();
    if count == 0 {
        return Err("计时窗口为空".into());
    }
    let mut timing = json!({});
    for &key in names {
        let values = |k: &str| {
            windows
                .iter()
                .map(|row| num(&row[key][k]))
                .collect::<Result<Vec<_>>>()
        };
        let means = values("mean_us")?;
        for sample in windows {
            let row = &sample[key];
            if num(&row["mean_us"])? < 0.
                || num(&row["median_us"])? < 0.
                || num(&row["p95_us"])? < num(&row["median_us"])?
            {
                return Err("计时窗口数值错误".into());
            }
        }
        timing[key] = json!({"mean_us":means.iter().sum::<f64>()/count as f64,
            "min_us":means.iter().copied().fold(f64::INFINITY,f64::min),
            "max_us":means.iter().copied().fold(0.,f64::max),
            "median_us":median(means),"p95_us":median(values("p95_us")?)});
    }
    Ok(timing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detailed_updates_follow_the_game_header() {
        let rows = "tick,Furnace,Inserter,entityUpdate,wholeUpdate,AssemblingMachine,transportLinesUpdate,fluidFlowUpdate,\nt1,2000,3000,7000,11000,1000,2000,800,";
        let (_, summary) = windows(rows,1,1,1,true).unwrap();
        assert_eq!(summary["Furnace"]["mean_us"], 2.);
        assert_eq!(summary["fluidFlowUpdate"]["mean_us"], 0.8);
        assert!(summary.get("Loader").is_none());
    }

    #[test]
    fn timing_extracts_complete_windows_and_respects_header_order() {
        let rows="tick,entityUpdate,wholeUpdate,transportLinesUpdate,\nt1,1,9,5,\nt2,800,20200,400,\nt3,2000,1800,200,\nt4,2,2,2,";
        let (windows, summary) = windows(rows, 2, 1, 2, false).unwrap();
        assert_eq!(summary["wholeUpdate"]["mean_us"], 11.0);
        assert_eq!(windows[0]["entityUpdate"]["p95_us"], 2.0);
        assert!(super::windows(rows, 2, 2, 2, false).is_err());
        assert!(super::windows(&rows.replace("t3,", "t5,"), 2, 1, 2, false).is_err());
    }
}
