//! Trial variants can share a production floor despite having distinct
//! blueprints. Spend successive native tests across production groupings.
use super::{plan, select_metrics, supply_deficit, Answer, Search};

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Family {
    equipment: usize,
    rows: Option<u64>,
    clockwise: Option<bool>,
    local_rotation: bool,
    footprint: Option<(u64,u64)>,
}

impl Search {
    pub(super) fn verification_family(&self, i: usize) -> Family {
        let score = &self.passes[i];
        let floor = &score.replay["floor"];
        Family {
            equipment: score.trial % self.plans.len(),
            // Free assignments can have no shelf rows or rotation list.
            // Vary their actual mounted envelopes before repeating one.
            footprint:floor["assignment"].is_object().then(||(
                score.metrics["depth"].as_u64().unwrap_or_default(),
                score.metrics["interface_width"].as_u64().unwrap_or_default(),
            )),
            rows: floor["rows"].as_u64(),
            clockwise: floor["transverse"].as_str().map(|v| v == "clockwise"),
            local_rotation: floor["rotations"].as_array().is_some_and(|r| !r.is_empty()),
        }
    }

    pub(super) fn verification_index(&self) -> Answer<Option<usize>> {
        if self.job.placement != plan::PlacementMode::Adaptive || self.tested.is_empty() {
            return self.best_index();
        }
        // A known material deficit takes precedence over diversity. Within
        // the least sampled families retain the objective and trial tie order.
        let priorities = self
            .passes
            .iter()
            .enumerate()
            .map(|(i, score)| {
                let tested = self
                    .tested
                    .get(&self.verification_family(i))
                    .map(|layouts| layouts.len())
                    .unwrap_or(0);
                (supply_deficit(&score.metrics), tested)
            })
            .collect::<Vec<_>>();
        let Some(&priority) = priorities.iter().min() else {
            return Ok(None);
        };
        let indices = priorities
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (p == priority).then_some(i))
            .collect::<Vec<_>>();
        let metrics = indices
            .iter()
            .map(|&i| &self.passes[i].metrics)
            .collect::<Vec<_>>();
        Ok(select_metrics(&self.job, &metrics)?.map(|i| indices[i]))
    }
}


/// A proposal supplies geometry and routing choices. Recompute material
/// balances, coverage and feasibility under the receiving task.
fn probe_forms(
    search: &mut Search,
    job: &serde_json::Value,
    forms: &serde_json::Value,
) -> Answer<Vec<serde_json::Value>> {
    use serde_json::json;
    let forms = forms.as_array().ok_or("proposals 应为回放参数数组")?;
    if forms.is_empty() || forms.len() > search.steps {
        return Err("候选排布数量超出搜索预算".into());
    }
    let mut rejected = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (trial, form) in forms.iter().enumerate() {
        let run = || {
            let mut replay = form.clone();
            if let Some(floor) = replay.get_mut("floor").and_then(|f| f.as_object_mut()) {
                floor.remove("resolved");
            }
            let mut cfg = job.clone();
            for key in ["floor", "design", "allocation", "seed"] {
                if let Some(v) = replay.get(key) {
                    cfg[key] = v.clone();
                }
            }
            plan::Job::parse(&cfg.to_string())?;
            let _routes = crate::router::batch();
            let candidate = search.rebuild(trial, &replay)?;
            candidate.admit(&search.job, &search.plans[trial % search.plans.len()])?;
            let signature = super::telemetry::fingerprint(&candidate.b);
            super::Score::capture(&candidate, signature)
        };
        match run() {
            Ok(score) => {
                search.solved += 1;
                if seen.insert(score.fingerprint) {
                    search.passes.push(score);
                }
            }
            Err(reason) => rejected.push(json!({"trial":trial, "reason":reason})),
        }
        search.n += 1;
    }
    Ok(rejected)
}

/// Report the native validation order without starting a game. Each record
/// includes the replay settings and discovery trial for a matched comparison.
pub fn portfolio(request:&str) -> Answer<String> {
    use serde_json::{json,Value};
    let req:Value=serde_json::from_str(request).map_err(|e|e.to_string())?;
    let mut search=Search::new(&req["job"].to_string())?;
    let workers=req["threads"].as_u64().unwrap_or(1) as usize;
    let count=req["count"].as_u64().unwrap_or(64).min(1024) as usize;
    let include_layouts = req["include_layouts"] == true;
    let rejected = if let Some(forms) = req.get("proposals") {
        probe_forms(&mut search, &req["job"], forms)?
    } else {
        search.run(workers,crate::SearchControl{worker:None,progress:None,stop:None})?;
        vec![]
    };
    let available=search.passes.len();
    let mut ranked=Vec::new();
    while ranked.len()<count {
        let Some(i)=search.verification_index()? else{break;};
        let key=search.verification_family(i);
        let layout = include_layouts.then(|| search.layout(i)).transpose()?;
        let mut pass=search.passes.remove(i);
        search.resolve_replay(&mut pass.replay);
        if search.job.placement==plan::PlacementMode::Adaptive {
            search.tested.entry(key).or_default().insert(pass.fingerprint);
        }
        let mut record = json!({
            "trial":pass.trial,"fingerprint":format!("{:016x}",pass.fingerprint),
            "equipment":pass.trial%search.plans.len(),
            "metrics":pass.metrics,"replay":pass.replay,
        });
        if let Some(layout) = layout {
            if search.cached.as_ref().map(|c| super::telemetry::fingerprint(&c.b)) != Some(pass.fingerprint) {
                return Err(format!("第 {} 轮回放与候选几何不一致", pass.trial + 1));
            }
            record["layout"] = layout;
        }
        ranked.push(record);
    }
    let mut report = json!({"rounds":search.n,"available":available,"ranked":ranked});
    if req.get("proposals").is_some() {
        report["rejected"] = json!(rejected);
    }
    Ok(report.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Score;
    use serde_json::{json, Value};

    #[test]
    fn optional_portfolio_layouts_preserve_candidate_order_and_replays() {
        let mut request = json!({"job":{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],
                                       "design":{"shared":true},"attempts":2},"count":2});
        let metadata: Value = serde_json::from_str(&portfolio(&request.to_string()).unwrap()).unwrap();
        request["include_layouts"] = json!(true);
        let mut layouts: Value = serde_json::from_str(&portfolio(&request.to_string()).unwrap()).unwrap();
        assert!(!layouts["ranked"].as_array().unwrap().is_empty());
        for item in layouts["ranked"].as_array_mut().unwrap() {
            let layout = item.as_object_mut().unwrap().remove("layout").unwrap();
            assert!(layout["construction_blueprint"].is_string());
            assert_eq!(item["replay"], layout["search"]["replay"]);
            for key in ["area", "pipe_tiles", "belt_tiles", "machines", "turns"] {
                assert_eq!(item["metrics"][key], layout["metrics"][key]);
            }
        }
        assert_eq!(metadata, layouts);
    }

    #[test]
    fn proposals_recompute_geometry_and_preserve_trial_accounting() -> Answer<()> {
        let mut request = json!({"job":{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],
            "design":{"shared":true},"attempts":3},"include_layouts":true});
        let first: Value = serde_json::from_str(&portfolio(&request.to_string())?).unwrap();
        let form = &first["ranked"][0]["replay"];
        assert!(form["floor"].is_object());
        request["proposals"] = json!([{"floor":{"bad":true}},form,form]);
        request["job"]["constraints"] = json!({"max_depth":1});
        let next: Value = serde_json::from_str(&portfolio(&request.to_string())?).unwrap();
        assert_eq!(next["rounds"], 3);
        assert_eq!(next["available"], 1);
        assert_eq!(next["rejected"][0]["trial"], 0);
        let layout = &next["ranked"][0]["layout"];
        assert_eq!(layout["search"]["attempts"], 3);
        assert_eq!(layout["search"]["solved"], 2);
        assert_eq!(layout["search"]["violations"][0]["key"], "max_depth");
        let replay = super::super::replay_search(&request["job"].to_string(), &layout["search"])?;
        assert_eq!(layout["construction_blueprint"], replay["construction_blueprint"]);
        request["job"]["attempts"] = json!(1);
        assert!(portfolio(&request.to_string()).is_err());
        Ok(())
    }

    #[test]
    fn verification_spreads_trials_only_after_the_objective_winner() {
        let mut search = Search::new(r#"{"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"objective":"area","placement":"adaptive"}"#).unwrap();
        let config = &search.job;
        let base = crate::search::attempt(config, &search.plans[0], 0).unwrap();
        for (trial, (area, rows, capacity)) in [
            (60, 4, 1.),
            (61, 4, 1.),
            (80, 3, 1.),
            (73, 3, 1.),
            (65, 2, 0.8),
        ]
        .into_iter()
        .enumerate()
        {
            let mut metrics = base.metrics.clone();
            metrics["area"] = json!(area);
            metrics["connected_supply"] = json!(capacity);
            search.passes.push(Score {
                task_id: None,
                trial,
                metrics,
                fingerprint: trial as u64,
                placement: trial as u64,
                replay: json!({"floor":{"rows":rows}}),
            });
        }
        assert_eq!(search.verification_index().unwrap(), Some(0));
        search
            .tested
            .insert(search.verification_family(0), [0].into());
        search.passes.remove(0);
        assert_eq!(search.verification_index().unwrap(), Some(2));
        search
            .tested
            .insert(search.verification_family(2), [3].into());
        search.passes.remove(2);
        assert_eq!(search.verification_index().unwrap(), Some(0));
        search.job.placement = plan::PlacementMode::Standard;
        search.tested.clear();
        search
            .tested
            .insert(search.verification_family(0), [0].into());
        assert_eq!(search.verification_index().unwrap(), Some(0));
    }
}
