//! Calibrate a terminal lane feeding a second conveyor through one arm.
use super::{integer, probe::GRADES, rows, Result, Window};
use crate::board::BeltTier;
use crate::validation::{data, digest, Lab};
use serde_json::{json, Value};
use std::fmt::Write;

const CONTROL: &str = include_str!("../lua/belt_transfer.lua");

fn cases() -> Vec<Value> {
    let mut list = Vec::new();
    let mut arms = data().inserters.iter().collect::<Vec<_>>();
    arms.sort_by_key(|v| v.0);
    for (name, proto) in arms {
        let Some(reach) = proto.reach() else {
            continue;
        };
        for grade in GRADES {
            for tier in BeltTier::ALL.into_iter().rev() {
                for lane in [1, 2] {
                    for forward in [1, 2, 3] {
                        list.push(
                            json!({"arm":name,"quality":grade,"reach":reach,"belt":tier.ground,
                            "lane":lane,"direction":forward}),
                        );
                    }
                }
            }
        }
    }
    list
}

pub(super) fn run(w: Window<'_>) -> Result<Value> {
    let lab = Lab::new(w.job)?;
    let cfg = json!({"cases":cases(),"warmup":w.warmup,"seconds":w.seconds});
    let mut v = lab.benchmark(CONTROL, &cfg, (w.warmup + w.seconds) * 60 + 1, w.fresh)?;
    if v["version"]["base"] != data().version {
        return Err("带间搬运实验与原型版本不符".into());
    }
    v["seconds"] = json!(w.seconds);
    v["warmup"] = json!(w.warmup);
    v["cases"] = cfg["cases"].clone();
    v["control_sha256"] = json!(digest(CONTROL.as_bytes()));
    v["dependencies"] = lab.dependencies;
    transfer_csv(&v)?;
    Ok(v)
}

pub fn transfer_csv(report: &Value) -> Result<String> {
    let spec = cases();
    let obs = rows(&report["observations"])?;
    let seconds = integer(&report["seconds"])?;
    if seconds == 0 || obs.len() != spec.len() || rows(&report["cases"])? != spec {
        return Err("带间搬运实验的时窗或样本不完整".into());
    }
    let mut s =
        "quality,arm,transfer-basic,transfer-fast,transfer-express,transfer-turbo\n".to_owned();
    let stride = 6 * BeltTier::ALL.len();
    for (i, group) in obs.chunks_exact(stride).enumerate() {
        let head = &spec[i * stride];
        write!(
            s,
            "{},{}",
            head["quality"].as_str().unwrap(),
            head["arm"].as_str().unwrap()
        )
        .unwrap();
        for trials in group.chunks_exact(6) {
            let mut least = u64::MAX;
            for row in trials {
                let n = integer(&row["received"])?;
                if n == 0 {
                    return Err("带间搬运没有收到物品".into());
                }
                least = least.min(n);
            }
            write!(s, ",{:.4}", least as f64 / seconds as f64).unwrap();
        }
        s.push('\n');
    }
    Ok(s)
}

#[test]
#[ignore = "checks every lane and receiving direction in a fresh native run"]
fn measured_transfer_curves() -> Result<()> {
    let v = run(Window {
        job: "belt-transfer-contacts",
        warmup: 10,
        seconds: 60,
        fresh: true,
    })?;
    let table = transfer_csv(&v)?;
    assert_eq!(
        table.lines().collect::<Vec<_>>(),
        include_str!("../../../resources/belt-transfers.csv")
            .lines()
            .collect::<Vec<_>>()
    );
    Ok(())
}
