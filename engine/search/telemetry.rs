//! Aggregate completed trials at the coordinator. A worker only returns a
//! compact geometry signature and numeric scores, even for very large layouts.

use super::{effort::Observation, select_metrics, Score, Search};
use crate::board::Board;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Native timing events are separate from the deterministic score and
/// progress records. Enable them with FBG_LAYOUT_TIMING for offline profiling.
pub(super) struct Timer {
    #[cfg(not(target_arch="wasm32"))]
    state:Option<(usize,std::time::Instant)>,
}

impl Timer {
    pub fn start(_trial:usize)->Self {
        #[cfg(not(target_arch="wasm32"))]
        static ACTIVE:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
        Self {
            #[cfg(not(target_arch="wasm32"))]
            state:ACTIVE.get_or_init(||std::env::var_os("FBG_LAYOUT_TIMING").is_some())
                .then(||(_trial,std::time::Instant::now())),
        }
    }
    pub fn record(&mut self,_phase:&str) {
        #[cfg(not(target_arch="wasm32"))]
        if let Some((trial,started))=&mut self.state {
            eprintln!("{}",json!({"trial":*trial,"phase":_phase,"ms":started.elapsed().as_millis()}));
            *started=std::time::Instant::now();
        }
    }
}

/// A routed candidate that violates only the bounded side. The excess
/// is an observation from the search, never a lower bound on all layouts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(super) struct NearMiss {
    pub excess: i32,
    pub depth: i32,
    pub interface_width: i32,
    trial: usize,
}

impl NearMiss {
    pub(super) fn from_candidate(
        candidate: &super::Candidate,
        job: &super::Job,
        plan: &super::Plan,
        trial: usize,
    ) -> Option<Self> {
        let depth = i32::try_from(candidate.metrics["depth"].as_i64()?).ok()?;
        let interface_width = i32::try_from(candidate.metrics["interface_width"].as_i64()?).ok()?;
        let (excess, key) = match (job.max_depth, job.max_interface) {
            (Some(d), None) if depth > d => (depth - d, "max_depth"),
            (None, Some(h)) if interface_width > h => (interface_width - h, "max_interface_width"),
            _ => return None,
        };
        let mut relaxed = job.clone();
        relaxed.max_depth = None;
        relaxed.max_interface = None;
        relaxed.constraints.remove(key);
        candidate.check(&relaxed, plan).ok()?;
        Some(Self {
            excess,
            depth,
            interface_width,
            trial,
        })
    }

    pub(super) fn retain(self, best: &mut Option<Self>) {
        *best = Some(best.map_or(self, |old| old.min(self)));
    }
}

/// Entity serial numbers depend on insertion order. Name wire endpoints by
/// position and connector so reordering either list preserves the signature.
pub(super) fn fingerprint(b: &Board) -> u64 {
    let mut h = DefaultHasher::new();
    let mut entities = b.entities.iter().collect::<Vec<_>>();
    entities.sort_unstable_by_key(|e| e.pos);
    entities.len().hash(&mut h);
    for e in entities {
        (e.pos, &e.name, e.d, &e.recipe, &e.attrs).hash(&mut h);
    }
    let mut wires = b
        .wires
        .iter()
        .map(|&[a, x, b_id, y]| {
            let u = (b.entities[a - 1].pos, x);
            let v = (b.entities[b_id - 1].pos, y);
            (u.min(v), u.max(v))
        })
        .collect::<Vec<_>>();
    wires.sort_unstable();
    wires.hash(&mut h);
    h.finish()
}

/// Measure the relative production sites independently of routes, power,
/// support equipment and global shifts caused by a wider intake corridor.
pub(super) fn placement(b: &Board) -> u64 {
    let mut sites = b
        .entities
        .iter()
        .filter(|e| e.production_site())
        .collect::<Vec<_>>();
    sites.sort_unstable_by_key(|e| e.pos);
    let mut h = DefaultHasher::new();
    if let Some(first) = sites.first() {
        let origin = first.pos;
        for site in sites {
            (site.pos - origin, site.size, &site.name, &site.recipe).hash(&mut h);
        }
    }
    h.finish()
}

#[derive(Default)]
pub(super) struct Telemetry {
    pub(super) near_miss: Option<NearMiss>,
    layouts: HashSet<u64>,
    placements: HashSet<u64>,
    refining: usize,
    improvements: usize,
    pub(super) last_improvement: Option<usize>,
    pub(super) winner: Option<(usize, u64)>,
    pub(super) adaptive: Option<Value>,
    failures: BTreeMap<String, usize>,
}

impl Telemetry {
    pub(super) fn record(&mut self, refined: bool, result: &Result<Score, String>) -> Observation {
        self.refining += usize::from(refined);
        match result {
            Ok(score) => {
                self.placements.insert(score.placement);
                if self.layouts.insert(score.fingerprint) {
                    Observation::New
                } else {
                    Observation::Repeat
                }
            }
            Err(e) => {
                let reason = group(e);
                let count = self.failures.entry(reason).or_default();
                *count += 1;
                Observation::Failure {
                    new_cause: *count == 1,
                }
            }
        }
    }

    fn common_failures(&self) -> Vec<Value> {
        let mut groups = self.failures.iter().collect::<Vec<_>>();
        groups.sort_unstable_by_key(|(msg, n)| (std::cmp::Reverse(**n), *msg));
        groups
            .into_iter()
            .take(3)
            .map(|(reason, count)| json!({ "reason": reason, "count": count }))
            .collect()
    }
}

fn group(s: &str) -> String {
    // Coordinates, percentages and measured dimensions vary on every attempt.
    // Keep the material and constraint in the group, and the exact error in reason.
    let head = s.split(['，', '。', '；', '\n']).next().unwrap_or(s);
    let mut out = String::new();
    let mut number = false;
    for c in head.chars().take(120) {
        if c.is_ascii_digit() || (number && c == '.') {
            if !number {
                out.push('…');
            }
            number = true;
        } else {
            number = false;
            out.push(c);
        }
    }
    out
}

/// Send scalar measurements for every distinct admission. Only a displayed
/// incumbent needs the entity list and the encoded exchange strings.
#[cfg(any(test, target_arch = "wasm32"))]
pub(super) fn row(job: &super::Job, candidate: &super::Candidate, key: u64) -> Value {
    let m = &candidate.metrics;
    let mut metrics = json!({});
    for field in [
        "area", "depth", "interface_width", "non_routing_occupancy", "machine_occupancy",
        "belt_tiles", "pipe_tiles", "arms", "splitters", "beacons", "machines",
        "connected_supply", "input_belts", "cost_index", "routing_tiles", "pattern_score",
        "foreign_contacts", "lane_collisions", "thermal_tiles", "perimeter_tower_tiles",
    ] {
        if m[field].is_number() {
            metrics[field] = m[field].clone();
        }
    }
    if let Some(&(name, _)) = super::ranking(job).ok().as_deref().and_then(|keys| keys.first()) {
        let field = crate::report::column(name);
        if name == "balanced" {
            metrics[field] = json!(crate::report::score(m, name).ok());
        } else if m[field].is_number() {
            metrics[field] = m[field].clone();
        }
    }
    let violations = super::limits::violations(job, m);
    json!({
        "signature":format!("{key:016x}"), "trial":candidate.trial, "metrics":metrics,
        "relaxed":!violations.is_empty(), "violations":violations,
        "deficit":super::selection::supply_deficit(m),
    })
}

impl Search {
    pub(super) fn update_winner(&mut self, ix: usize) {
        let winner = &self.passes[ix];
        let prior = self.telemetry.winner;
        let key = (winner.trial, winner.fingerprint);
        if prior == Some(key) {
            return;
        }
        self.telemetry.winner = Some(key);
        if let Some(old) = prior.and_then(|n| self.score(n)) {
            // A late result with an earlier trial number can win a tie.
            if select_metrics(&self.job, &[&old.metrics, &winner.metrics]) != Ok(Some(1)) {
                return;
            }
            self.telemetry.improvements += 1;
        }
        self.telemetry.last_improvement = Some(self.n + 1);
    }

    pub(super) fn summary(&self) -> Value {
        let t = &self.telemetry;
        let best = t.winner.and_then(|trial| self.score(trial));
        let mut summary = json!({
            "step":self.n,"steps":self.steps,"solved":self.solved,
            "best_trial":best.map(|s|s.trial),
            "best_signature":best.map(|s|format!("{:016x}",s.fingerprint)),
            "best_metrics":best.map(|s|&s.metrics),
            "unique":t.layouts.len(),"placements":t.placements.len(),"improvements":t.improvements,
            "last_improvement":t.last_improvement,
            "exploring":self.n - t.refining,"refining":t.refining,
            "reason":self.last_error,"failures":t.common_failures(),
            "stop_reason":self.convergence.reason(),"effort":self.job.effort,
            "window":self.convergence.window(),"recent_gain":self.convergence.primary_gain(),
            "stagnant":self.convergence.stagnant()
        });
        if let Some(sample) = &t.adaptive {
            summary["adaptive"] = sample.clone();
        }
        if best.is_none() {
            if let Some(near) = t.near_miss {
                summary["near_miss"] = json!(near);
            }
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, P};

    #[test]
    fn placement_identity_ignores_infrastructure_and_translation() {
        let mut a = Board::default();
        for x in [1, 8] {
            a.add("electric-furnace", P(x, 3), N, json!({})).unwrap();
        }
        let mut b = Board::default();
        b.append(&a, P(11, -3)).unwrap();
        b.belt(P(3, 4), E).unwrap();
        assert_ne!(fingerprint(&a), fingerprint(&b));
        assert_eq!(placement(&a), placement(&b));
        b.entities[0].pos.0 += 1;
        assert_ne!(placement(&a), placement(&b));
    }

    #[test]
    fn signatures_ignore_entity_and_wire_order_but_distinguish_connections_and_orientations() {
        let mut a = Board::default();
        let mut b = Board::default();
        for i in 0..3 {
            a.belt(P(i, 0), E).unwrap();
            b.belt(P(2 - i, 0), E).unwrap();
        }
        a.wires = vec![[1, 1, 2, 1], [2, 2, 3, 2]];
        b.wires = vec![[1, 2, 2, 2], [2, 1, 3, 1]];
        assert_eq!(fingerprint(&a), fingerprint(&b));
        b.entities[0].d = N;
        assert_ne!(fingerprint(&a), fingerprint(&b));
        b.entities[0].d = E;
        b.wires[0][1] = 1;
        assert_ne!(fingerprint(&a), fingerprint(&b));
    }

    #[test]
    fn repeated_failures_keep_a_diagnostic_and_share_a_counter() {
        let mut t = Telemetry::default();
        for msg in [
            "布线剩余 3 处冲突，位置 A",
            "布线剩余 1 处冲突，位置 B",
            "接口边长超出限制",
        ] {
            t.record(false, &Err(msg.to_owned()));
        }
        let f = t.common_failures();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0]["count"], 2);
        assert_eq!(f[1]["count"], 1);
    }
}
