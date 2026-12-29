//! A field survey keeps all replayable results for one production task.
//! A bound affects discovery, but feasibility follows the routed dimensions.
use super::{limits, selection, Answer, Job, Search};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Axis {
    Depth,
    InterfaceWidth,
}

impl Axis {
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Self::Depth => ("max_depth", "interface_width"),
            Self::InterfaceWidth => ("max_interface_width", "depth"),
        }
    }

    fn setup(self, job: &mut Value) -> Answer<()> {
        let (bound, other) = self.keys();
        let cfg = job.as_object_mut().ok_or("job 需要生产配置")?;
        cfg.remove(bound);
        if matches!(self, Self::InterfaceWidth) {
            cfg.remove("max_interface");
        }
        cfg.entry("constraints")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("constraints 需要约束对象")?
            .remove(bound);
        cfg.insert(
            "optimize".into(),
            json!([other, "area", "pattern_score", "wiring"]),
        );
        Ok(())
    }

    fn set(self, job: &mut Job, cap: i32) {
        match self {
            Self::Depth => job.max_depth = Some(cap),
            Self::InterfaceWidth => job.max_interface = Some(cap),
        }
        job.constraints.insert(self.keys().0.to_owned(), json!(cap));
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    job: Value,
    axis: Axis,
    limits: BTreeSet<i32>,
    #[serde(default)]
    probes: BTreeSet<i32>,
}

struct Survey {
    cap: i32,
    run: Search,
}

fn select(job: &Job, metrics: &[&Value]) -> Answer<Option<usize>> {
    let mut query = job.clone();
    // A hard job can see peers from a different probe. Recheck their
    // actual spans against the requested bound before selecting one.
    query.best_effort = true;
    let winner = selection::select_metrics(&query, metrics)?;
    Ok(winner.filter(|&i| job.best_effort || limits::penalty(&query, metrics[i]).0 == 0.))
}

fn materialize(study: &mut Survey, index: usize) -> Answer<Value> {
    let result = study.run.layout(index)?;
    let fingerprint = study.run.passes[index].fingerprint;
    if study
        .run
        .cached
        .as_ref()
        .is_none_or(|c| super::telemetry::fingerprint(&c.b) != fingerprint)
    {
        return Err("重放排布与已搜索的实体不一致".into());
    }
    Ok(json!({"probe":study.cap,"layout":result}))
}

/// The returned choices index a shared set of blueprints. Each blueprint
/// keeps its original probe so it can be replayed with the discovery job.
pub fn sweep(request: &str, threads: usize) -> Answer<String> {
    let Request {
        mut job,
        axis,
        limits: bounds,
        mut probes,
    } = serde_json::from_str(request).map_err(|e| format!("场地扫描配置无效 · {e}"))?;
    if bounds.is_empty() || bounds.iter().chain(&probes).any(|&n| n < 1) {
        return Err("limits 需要至少一个正整数，probes 只能包含正整数".into());
    }
    if probes.is_empty() {
        probes = bounds.clone();
    }
    axis.setup(&mut job)?;
    let mut query = Job::parse(&job.to_string())?;
    let mut runs = Vec::new();
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    let mut details = Vec::new();
    for cap in probes {
        let mut config = job.clone();
        config["constraints"][axis.keys().0] = json!(cap);
        let mut search = match Search::new(&config.to_string()) {
            Ok(search) => search,
            Err(reason) => {
                details.push(json!({"limit":cap,"reason":reason}));
                continue;
            }
        };
        search.run(
            threads,
            crate::SearchControl {
                worker: None,
                progress: None,
                stop: None,
            },
        )?;
        let before = candidates.len();
        for (index, pass) in search.passes.iter().enumerate() {
            if !selection::supply_deficit(&pass.metrics) && seen.insert(pass.fingerprint) {
                candidates.push((runs.len(), index));
            }
        }
        let mut trace = json!({"limit":cap,"attempts":search.n,"solved":search.solved,
            "candidates":search.passes.len(),"added":candidates.len()-before});
        if search.passes.is_empty() {
            trace["reason"] = json!(search.last_error);
        }
        details.push(trace);
        search.pending.clear();
        if candidates.len() > before {
            runs.push(Survey { cap, run: search });
        }
    }
    if candidates.is_empty() {
        let reason = details
            .iter()
            .find_map(|v| v["reason"].as_str())
            .unwrap_or("生产或供料不足");
        return Err(format!("场地扫描没有可重放的完整排布 · {reason}"));
    }
    let mut entries = Vec::new();
    let mut choices = Vec::new();
    let mut ids = BTreeMap::new();
    let mut skipped = Vec::new();
    for limit in bounds {
        axis.set(&mut query, limit);
        let mut row = json!({"limit":limit,"choice":null});
        loop {
            let index = {
                let metrics = candidates
                    .iter()
                    .map(|&(i, p)| &runs[i].run.passes[p].metrics)
                    .collect::<Vec<_>>();
                select(&query, &metrics)?
            };
            let Some(index) = index else {
                break;
            };
            let (origin, pass) = candidates[index];
            let id = if let Some(&id) = ids.get(&(origin, pass)) {
                id
            } else {
                match materialize(&mut runs[origin], pass) {
                    Ok(layout) => {
                        let id = entries.len();
                        entries.push(layout);
                        ids.insert((origin, pass), id);
                        id
                    }
                    Err(reason) => {
                        skipped.push(
                            json!({"probe":runs[origin].cap,"candidate":pass,"reason":reason}),
                        );
                        candidates.remove(index);
                        continue;
                    }
                }
            };
            let metrics = &entries[id]["layout"]["metrics"];
            let mut info = json!({"metrics":metrics,"search":{}});
            limits::annotate(&query, &mut info);
            row["choice"] = json!(id);
            row["depth"] = metrics["depth"].clone();
            row["interface_width"] = metrics["interface_width"].clone();
            if let Some(miss) = info["search"].get("violations") {
                row["violations"] = miss.clone();
            }
            break;
        }
        choices.push(row);
    }
    if candidates.is_empty() {
        return Err("所有候选在重放时失效".into());
    }
    Ok(
        json!({"axis":axis.keys().0,"job":job,"probes":details,"candidates":candidates.len(),
        "entries":entries,"choices":choices,"skipped":skipped})
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],
          "attempts":1,"optimize":[{"area":0.035},"beacon_irregularity","turns"]})
    }

    #[test]
    fn geometry_precedes_style_and_raising_a_cap_keeps_shorter_peers() -> Answer<()> {
        let mut cfg = sample();
        let mut shapes = Vec::new();
        let plan = Job::parse(&cfg.to_string())?;
        let material = crate::plan::for_layout(&plan)?;
        let row = super::super::attempt(&plan, &material, 0)?.metrics;
        for (depth, width, style) in [(25, 89, 34), (63, 35, 24), (86, 25, 38), (87, 25, 0)] {
            let mut m = row.clone();
            m["depth"] = json!(depth);
            m["width"] = json!(depth);
            m["height"] = json!(width);
            m["interface_width"] = json!(width);
            m["area"] = json!(depth * width);
            m["beacon_irregularity"] = json!(style);
            shapes.push(m);
        }
        let metrics = shapes.iter().collect::<Vec<_>>();
        Axis::Depth.setup(&mut cfg)?;
        let mut job = Job::parse(&cfg.to_string())?;
        for (cap, index) in [
            (20, 0),
            (25, 0),
            (63, 1),
            (70, 1),
            (85, 1),
            (86, 2),
            (87, 2),
        ] {
            Axis::Depth.set(&mut job, cap);
            assert_eq!(select(&job, &metrics)?, Some(index));
        }
        job.best_effort = false;
        Axis::Depth.set(&mut job, 20);
        assert_eq!(select(&job, &metrics)?, None);
        Axis::InterfaceWidth.setup(&mut cfg)?;
        let mut job = Job::parse(&cfg.to_string())?;
        for (cap, index) in [(25, 2), (35, 1), (89, 0)] {
            Axis::InterfaceWidth.set(&mut job, cap);
            assert_eq!(select(&job, &metrics)?, Some(index));
        }
        Ok(())
    }

    #[test]
    fn two_probes_can_answer_unsampled_limits_with_the_actual_routed_bounds() -> Answer<()> {
        let q = json!({"job":sample(),"axis":"depth","limits":[100,8,19,8,55,1],"probes":[8,100]});
        let result: Value = serde_json::from_str(&sweep(&q.to_string(), 1)?).unwrap();
        assert_eq!(result["choices"].as_array().unwrap().len(), 5);
        assert_eq!(result["probes"].as_array().unwrap().len(), 2);
        assert!(result["skipped"].as_array().unwrap().is_empty());
        assert!(!result["choices"][0]["violations"].is_null());
        let mut previous = u64::MAX;
        for choice in result["choices"].as_array().unwrap() {
            let id = choice["choice"].as_u64().unwrap() as usize;
            let m = &result["entries"][id]["layout"]["metrics"];
            assert_eq!(m["depth"], choice["depth"]);
            assert_eq!(m["interface_width"], choice["interface_width"]);
            if choice.get("violations").is_none() {
                assert!(m["depth"].as_u64() <= choice["limit"].as_u64());
                let width = m["interface_width"].as_u64().unwrap();
                assert!(width <= previous);
                previous = width;
            }
        }
        Ok(())
    }
}
