//! Trial variants can share a production floor despite having distinct
//! blueprints. Spend successive native tests across production groupings.
use super::{plan, select_metrics, supply_deficit, Answer, Search};

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Family {
    equipment: usize,
    rows: Option<u64>,
    clockwise: Option<bool>,
    local_rotation: bool,
}

impl Search {
    pub(super) fn verification_family(&self, i: usize) -> Family {
        let score = &self.passes[i];
        let floor = &score.replay["floor"];
        Family {
            equipment: score.trial % self.plans.len(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Score;
    use serde_json::json;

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
