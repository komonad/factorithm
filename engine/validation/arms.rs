//! Native inserter measurements and matched discharge experiments.
use super::{integer, near, num, rows, text, Result};
use serde::Deserialize;
use serde_json::{json, Value};

mod phase;
mod probe;
mod relay;
mod transfer;
pub use transfer::transfer_csv;
pub use relay::relay_csv;
pub use probe::probe_csv;

#[derive(Deserialize)]
struct Options {
    #[serde(default)]
    job: Option<String>,
    #[serde(default)]
    warmup: Option<u64>,
    #[serde(default)]
    seconds: Option<u64>,
    #[serde(default)]
    fresh: bool,
}

struct Window<'a> {
    job: &'a str,
    warmup: u64,
    seconds: u64,
    fresh: bool,
}

impl Options {
    fn window<'a>(&'a self, kind: &'a str, default_warmup: u64) -> Result<Window<'a>> {
        let seconds = self.seconds.unwrap_or(120);
        let warmup = self.warmup.unwrap_or(default_warmup);
        if warmup == 0
            || seconds == 0
            || warmup.saturating_add(seconds) > (u32::MAX as u64 - 2) / 60
        {
            return Err("预热和测量时长须为正整数，并在游戏计时范围内".into());
        }
        Ok(Window {
            job: self.job.as_deref().unwrap_or(kind),
            warmup,
            seconds,
            fresh: self.fresh,
        })
    }
}

/// The probe measures individual arm deliveries. The phase experiment
/// measures the combined throughput of two rows on one two-lane belt.
pub fn arm_experiment(kind: &str, options: &Value) -> Result<Value> {
    let cfg: Options =
        serde_json::from_value(options.clone()).map_err(|e| format!("机械臂实验参数无效 · {e}"))?;
    match kind {
        "probe" => probe::run(cfg.window(kind, 10)?),
        "relay"=>relay::run(cfg.window(kind,10)?),
        "belt-transfer"=>transfer::run(cfg.window(kind,10)?),
        "phase" => phase::run(cfg.window(kind, 100)?),
        _ => Err(format!("未知的机械臂实验 {kind}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_experiments_fail_before_lab_setup() {
        for opt in [
            json!({"warmup":0}),
            json!({"seconds":0}),
            json!({"seconds":u64::MAX}),
            json!({"seconds":-1}),
        ] {
            for kind in ["probe","phase","relay","belt-transfer"] {
                assert!(arm_experiment(kind, &opt).is_err());
            }
        }
        assert!(arm_experiment("unknown", &json!({})).is_err());
    }
}
