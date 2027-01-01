//! Adaptive stopping compares only completed trials. A first layout may
//! exceed a geometric target, but known supply deficits keep the search open.

use super::{ranking, Search};
use crate::plan::Effort;
use std::collections::VecDeque;

pub(super) enum Observation {
    New,
    Repeat,
    Failure { new_cause: bool },
}

// Only feasible trials compare objective values. Repeated layouts provide
// less information than new ones. The diagnostic horizon bounds failed trials.
impl Observation {
    fn weight(&self) -> usize {
        match self {
            Self::New => 3,
            Self::Repeat => 2,
            Self::Failure { .. } => 0,
        }
    }
}

#[derive(Clone, Copy)]
struct Policy {
    comparisons: usize,
    min_gain: f64,
}

impl Policy {
    fn for_level(level: Option<Effort>) -> Self {
        if level == Some(Effort::Deep) {
            Self {
                comparisons: 32,
                min_gain: 0.001,
            }
        } else {
            Self {
                comparisons: 8,
                min_gain: 0.005,
            }
        }
    }
}

struct Sample {
    weight: usize,
    before: f64,
    gain: f64,
}

#[derive(Default)]
pub(super) struct Convergence {
    trial: Option<usize>,
    scores: Vec<(f64, f64)>,
    stagnant: usize,
    unsuccessful: usize,
    last_cause: usize,
    recent: VecDeque<Sample>,
    weight: usize,
    gain: f64,
    stop: Option<&'static str>,
}

fn relative(before: f64, after: f64) -> f64 {
    (before - after) / before.abs().max(1e-9)
}

impl Convergence {
    pub(super) fn reason(&self) -> Option<&'static str> {
        self.stop
    }

    pub(super) fn window(&self) -> usize {
        self.recent.len()
    }

    pub(super) fn stagnant(&self) -> usize {
        self.stagnant
    }

    pub(super) fn primary_gain(&self) -> Option<f64> {
        Some(relative(
            self.recent.front()?.before,
            self.scores.first()?.0,
        ))
    }

    fn observe(
        &mut self,
        level: Option<Effort>,
        outcome: Observation,
        updated: Option<(usize, Vec<(f64, f64)>)>,
        improved: bool,
    ) {
        let policy = Policy::for_level(level);
        self.stop = None;
        self.stagnant = if improved { 0 } else { self.stagnant + 1 };
        let prior = self.scores.first().map(|k| k.0);
        let mut gain = 0.;
        if let Some((trial, scores)) = updated {
            if improved {
                // Tied objectives defer to the next criterion in ranking order.
                for (&(old, tolerance), &(new, _)) in self.scores.iter().zip(&scores) {
                    if (old - new).abs() > old.abs().min(new.abs()) * tolerance + 1e-9 {
                        gain = relative(old, new).clamp(0., 1.);
                        break;
                    }
                }
            }
            self.scores = scores;
            self.trial = Some(trial);
        }
        let limit = 16 * policy.comparisons;
        if self.trial.is_none() {
            // The first-layout policy samples several topologies per trial.
            // A short diagnostic window remains resumable at balanced effort.
            let limit = if level == Some(Effort::First) { policy.comparisons } else { limit };
            self.unsuccessful += 1;
            if matches!(outcome, Observation::Failure { new_cause: true }) {
                self.last_cause = self.unsuccessful;
            }
            // Before a first solution there is no score to extrapolate. Allow
            // more trials for newly encountered constraints, up to twice the
            // initial diagnostic window. An unresolved search remains resumable.
            if matches!(level, Some(Effort::First | Effort::Balanced | Effort::Deep))
                && self.unsuccessful >= limit
                && (self.unsuccessful - self.last_cause >= limit / 4
                    || self.unsuccessful >= 2 * limit)
            {
                self.stop = Some("no_layout");
            }
            return;
        }
        if level == Some(Effort::First) {
            self.stop = Some("first");
            return;
        }
        let Some(before) = prior else { return };
        let weight = outcome.weight();
        self.weight += weight;
        self.gain += gain;
        self.recent.push_back(Sample {
            weight,
            before,
            gain,
        });
        let target = 3 * policy.comparisons;
        while self.weight - self.recent[0].weight >= target || self.recent.len() > limit {
            let expired = self.recent.pop_front().unwrap();
            self.weight -= expired.weight;
            self.gain -= expired.gain;
        }
        if matches!(level, Some(Effort::Balanced | Effort::Deep))
            && (self.weight >= target || self.recent.len() >= limit)
            && self.stagnant > 0
            && self.gain + 1e-9 < policy.min_gain
        {
            self.stop = Some("plateau");
        }
    }
}

impl Search {
    pub(super) fn observe(&mut self, outcome: Observation) {
        let winner = self.telemetry.winner;
        let updated = winner
            .filter(|&(n, _)| {
                Some(n) != self.convergence.trial || self.telemetry.last_improvement == Some(self.n)
            })
            .and_then(|n| {
                let best = self.score(n)?;
                let (worst, total) = super::limits::penalty(&self.job, &best.metrics);
                if self.job.effort == Some(Effort::First) && super::supply_deficit(&best.metrics) {
                    return None;
                }
                let mut scores = ranking(&self.job)
                    .ok()?
                    .into_iter()
                    .map(|(key, tol)| crate::report::score(&best.metrics, key).map(|s| (s, tol)))
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                if super::limits::active(&self.job) {
                    scores.splice(0..0, [(worst, 0.), (total, 0.)]);
                }
                Some((n.0, scores))
            });
        let improved = self.telemetry.last_improvement == Some(self.n);
        self.convergence
            .observe(self.job.effort, outcome, updated, improved);
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn resume(&mut self, level: Effort) {
        let old = std::mem::take(&mut self.convergence);
        self.convergence.trial = old.trial;
        self.convergence.scores = old.scores;
        self.job.effort = Some(level);
    }

    /// A finite attempt count bounds both adaptive and fixed-length runs.
    pub(super) fn advance_batch(&mut self) -> crate::plan::Answer<bool> {
        if self.n < self.steps
            || self.job.attempts.is_some()
            || self.job.effort.is_none()
            || self.convergence.reason().is_some()
        {
            return Ok(false);
        }
        self.extend(self.steps.max(16))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn change(index: usize, primary: f64, tiebreak: f64) -> Option<(usize, Vec<(f64, f64)>)> {
        Some((index, vec![(primary, 0.), (tiebreak, 0.)]))
    }

    #[test]
    fn a_large_primary_or_secondary_gain_keeps_searching_beyond_small_changes() {
        let run = |primary, secondary| {
            let mut search = Convergence::default();
            let mode = Some(Effort::Balanced);
            search.observe(mode, Observation::New, change(0, 1000., 1000.), true);
            for _ in 0..5 {
                search.observe(mode, Observation::New, None, false);
            }
            search.observe(mode, Observation::New, change(6, primary, secondary), true);
            for _ in 0..2 {
                search.observe(mode, Observation::New, None, false);
            }
            search
        };
        assert_eq!(run(999., 1000.).reason(), Some("plateau"));
        assert_eq!(run(990., 1000.).reason(), None);
        assert_eq!(run(1000., 970.).reason(), None);
        assert_eq!(run(1000., 970.).primary_gain(), Some(0.));
        let mut t = run(990., 1000.);
        for _ in 0..6 {
            t.observe(Some(Effort::Balanced), Observation::New, None, false);
        }
        assert_eq!(t.reason(), Some("plateau"));
        assert_eq!(t.primary_gain(), Some(0.));
        t.observe(
            Some(Effort::Balanced),
            Observation::New,
            change(15, 950., 1000.),
            true,
        );
        assert_eq!(t.reason(), None);
    }

    #[test]
    fn difficult_searches_have_a_longer_observation_window() {
        for (level, count) in [(Effort::Balanced, 8), (Effort::Deep, 32)] {
            for (weight, span) in [(3, count), (2, count * 3 / 2), (0, count * 16)] {
                let mut c = Convergence::default();
                c.observe(Some(level), Observation::New, change(0, -0.5, 0.), true);
                for _ in 0..span {
                    assert_eq!(c.reason(), None);
                    let observed = match weight {
                        3 => Observation::New,
                        2 => Observation::Repeat,
                        _ => Observation::Failure { new_cause: false },
                    };
                    c.observe(Some(level), observed, None, false);
                }
                assert_eq!(c.window(), span);
                assert_eq!(c.reason(), Some("plateau"));
            }
        }
    }

    #[test]
    fn a_run_of_routing_failures_does_not_displace_feasible_comparisons() {
        let mut c = Convergence::default();
        let level = Some(Effort::Balanced);
        c.observe(level, Observation::New, change(0, 100., 0.), true);
        for _ in 0..7 {
            c.observe(level, Observation::New, None, false);
            for _ in 0..8 {
                c.observe(
                    level,
                    Observation::Failure { new_cause: false },
                    None,
                    false,
                );
                assert_eq!(c.reason(), None);
            }
        }
        c.observe(level, Observation::New, change(64, 92., 0.), true);
        assert_eq!(c.reason(), None);
        assert_eq!(c.primary_gain(), Some(0.08));
        for _ in 0..8 {
            c.observe(level, Observation::New, None, false);
        }
        assert_eq!(c.reason(), Some("plateau"));
        assert_eq!(c.window(), 8);
    }

    #[test]
    fn first_layout_stops_on_repeated_failures_and_extends_for_new_evidence() {
        for (novel, budget) in [(false, 8), (true, 16)] {
            let mut c = Convergence::default();
            for _ in 0..budget {
                assert_eq!(c.reason(), None);
                c.observe(Some(Effort::First), Observation::Failure { new_cause: novel }, None, false);
            }
            assert_eq!(c.reason(), Some("no_layout"));
            assert_eq!(c.primary_gain(), None);
        }
    }

    #[test]
    fn failures_before_first_solution_are_never_scored_as_convergence() {
        let mut c = Convergence::default();
        for _ in 0..127 {
            c.observe(
                Some(Effort::Balanced),
                Observation::Failure { new_cause: false },
                None,
                false,
            );
            assert_eq!(c.reason(), None);
        }
        c.observe(
            Some(Effort::Balanced),
            Observation::Failure { new_cause: true },
            None,
            false,
        );
        assert_eq!(c.reason(), None);
        for _ in 0..32 {
            c.observe(
                Some(Effort::Balanced),
                Observation::Failure { new_cause: false },
                None,
                false,
            );
        }
        assert_eq!(c.reason(), Some("no_layout"));
        assert_eq!(c.primary_gain(), None);
        c.observe(
            Some(Effort::Balanced),
            Observation::New,
            change(160, 150., 100.),
            true,
        );
        assert_eq!(c.reason(), None);
        assert_eq!(c.window(), 0);
    }

    fn job(level: &str) -> Value {
        json!({"per_min":{"iron-gear-wheel":120},"raw":["iron-plate"],"effort":level})
    }

    #[test]
    fn resume_preserves_the_winner_and_changes_only_the_stopping_rule() {
        let mut s = Search::new(&job("first").to_string()).unwrap();
        s.run_serial().unwrap();
        assert_eq!(s.n, 1);
        assert_eq!(s.summary()["stop_reason"], "first");
        let first = s.summary()["best_metrics"]["area"].as_u64().unwrap();
        s.resume(Effort::Balanced);
        assert_eq!(s.n, 1);
        assert_eq!(s.summary()["window"], 0);
        assert_eq!(s.summary()["best_metrics"]["area"], first);
        s.run_serial().unwrap();
        assert!(s.n > 5);
        assert_eq!(s.summary()["stop_reason"], "plateau");
        let mut fixed = job("continuous");
        fixed["attempts"] = json!(s.n);
        assert_eq!(
            s.finish().unwrap(),
            crate::generate(&fixed.to_string()).unwrap()
        );
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn interrupted_search_drains_issued_trials_and_retains_their_best_result() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let job = job("continuous").to_string();
        assert!(crate::generate(&job).is_err());
        for threads in [1, 3] {
            let stop = AtomicBool::new(false);
            let mut steps = 0;
            let mut report = |s: Value| {
                steps += 1;
                assert_eq!(s["step"], steps);
                if steps == 8 {
                    stop.store(true, Ordering::Relaxed);
                }
            };
            let control = crate::SearchControl {
                worker: None,
                progress: Some(&mut report),
                stop: Some(&stop),
            };
            let out = crate::generate_controlled(&job, threads, control).unwrap();
            let parsed: Value = serde_json::from_str(&out).unwrap();
            assert!((8..8 + threads).contains(&steps));
            assert_eq!(parsed["search"]["attempts"], steps);
            assert_eq!(parsed["search"]["solved"], steps);
        }
    }
}
