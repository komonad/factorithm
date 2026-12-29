//! Shortlist recovery floors using the same physical pins, beacon coverage
//! and initial routes as the final fabric. Manufacturing and direct disposal
//! keep independent alternatives until routing establishes feasibility.
use super::*;

// Only the floor clearance changes between mounts. The assigned draw,
// machine poses in the rack and overflow schedules are unchanged.
fn measure(
    job: &Job,
    plant: &mut Plant<'_>,
    graph: &crate::synthesis::Graph,
    placed: &Plan,
    trial: usize,
) -> Answer<Rank> {
    let (g, p, _) = position(job, plant, graph.clone(), placed, trial, false)?;
    let probe = crate::towers::project(job, &plant.net.factory, trial, &g, &p)?;
    let length = probe.routes.belts.iter().map(|r| r[0]).sum::<usize>() + probe.routes.pipe_tiles;
    let repairs = (probe.lost.len() * 9 + probe.routes.hot.len() * 2) as i64;
    let cover = probe.cover;
    let mut base = json!({});
    crate::report::physical::transport(&p.b, &mut base);
    let wiring = length as i64 + base["routing_tiles"].as_i64().unwrap_or(0);
    let overflow = (p.size.0 - job.max_depth.unwrap_or(i32::MAX)).max(0)
        + (p.size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0);
    let gaps = crate::report::hull::equipment_gaps(&p.b, P::default(), p.size, &cover.pads);
    let area = i64::from(p.size.0) * i64::from(p.size.1);
    let missing = (1. - cover.minimum.min(probe.initial)).max(0.);
    let space = area + gaps + (area as f64 * missing).ceil() as i64;
    Ok((
        overflow,
        missing > crate::plan::EPS,
        space + wiring + repairs,
        wiring,
    ))
}

type Rank = (i32, bool, i64, i64);
type Family = (bool, String);

fn family(candidate: &Job) -> Family {
    let columns = &candidate.floor["recovery_columns"];
    let contact = candidate
        .floor
        .get("recovery_contacts")
        .and_then(Value::as_str);
    let policy = if columns["dominant_output"] == true {
        "dominant"
    } else if columns["common_output"] == true {
        "common"
    } else if columns["split_banks"].is_array() {
        "partial"
    } else if columns["output_arms"] == true {
        "split"
    } else if let Some(method) = contact.filter(|&s| s != "belt") {
        method
    } else if columns["shared_tail"] == true {
        "shared"
    } else if columns["through_feeds"] == true {
        "through"
    } else {
        candidate
            .floor
            .get("recovery_sort")
            .and_then(Value::as_str)
            .unwrap_or("mixed")
    };
    (super::super::joint(candidate), policy.to_owned())
}

fn contour(rank: Rank) -> Rank {
    (rank.0, rank.1, rank.2 - rank.3, rank.3)
}

fn clearance(job: &mut Job, gap: i32, aisle: i32, border: i32, overlap: i32, ordered: bool) {
    let f = &mut job.floor;
    f.insert("gap".into(), json!(gap));
    f.insert("aisle".into(), json!(aisle));
    f.insert("border".into(), json!(border));
    f.insert("recovery_overlap".into(), json!(overlap));
    f.get_mut("recovery_columns").unwrap()["by_consumer"] = json!(ordered);
}

/// Five independent clearance choices. The folded bit sequence visits every
/// combination over a cycle, including simultaneous aisle and border changes.
#[derive(Clone, Copy, Eq, PartialEq)]
struct Space {
    gap: i32,
    aisle: i32,
    border: i32,
    overlap: i32,
    ordered: bool,
}

impl Space {
    fn from_index(index: usize) -> Self {
        let code = index % 32;
        let bit = |i: usize| ((code >> i) & 1) as i32;
        Self {
            gap: 1 + bit(0),
            aisle: 1 + bit(1),
            border: 1 - bit(2),
            overlap: 2 * bit(3),
            ordered: bit(4) != 0,
        }
    }
    fn set(self, job: &mut Job) {
        clearance(
            job,
            self.gap,
            self.aisle,
            self.border,
            self.overlap,
            self.ordered,
        )
    }
    fn distance(self, other: Self) -> usize {
        [
            self.gap != other.gap,
            self.aisle != other.aisle,
            self.border != other.border,
            self.overlap != other.overlap,
            self.ordered != other.ordered,
        ]
        .into_iter()
        .filter(|v| *v)
        .count()
    }
}

#[derive(Default)]
struct Screen {
    tested: usize,
    projected: usize,
    best: std::collections::BTreeMap<Family, (Rank, Job, Space)>,
    compact: Option<(Rank, Job)>,
}

impl Screen {
    fn evaluate(
        &mut self,
        plan: &Plan,
        mut job: Job,
        trial: usize,
        options: impl Iterator<Item = Space>,
    ) -> bool {
        let key = family(&job);
        let Ok((mut local, mut graph, mut plant)) = assembly(&job, plan, trial, false) else {
            return false;
        };
        let Ok(placed) = attach(&plant, &mut graph, &local, false) else {
            return false;
        };
        for space in options {
            space.set(&mut job);
            local.floor.clone_from(&job.floor);
            self.tested += 1;
            let Ok(rank) = measure(&local, &mut plant, &graph, &placed, trial) else {
                continue;
            };
            self.projected += 1;
            if self.best.get(&key).is_none_or(|(v, _, _)| rank < *v) {
                self.best.insert(key.clone(), (rank, job.clone(), space));
            }
            if self
                .compact
                .as_ref()
                .is_none_or(|(v, _)| contour(rank) < *v)
            {
                self.compact = Some((contour(rank), job.clone()));
            }
        }
        true
    }
}

pub(in crate::salvage) fn select(
    plan: &Plan,
    candidates: Vec<Job>,
    trial: usize,
) -> (Vec<Job>, Value) {
    if candidates.is_empty() {
        return Default::default();
    }
    let raw = candidates.len();
    let mut screen = Screen::default();
    let mut mounted = 0;
    for (i, job) in candidates.into_iter().enumerate() {
        // Compare all contact families on the same clearance. Sample a
        // complementary pair of placements across phases and later rounds.
        let phase = (i + trial) % 32;
        let options = [0, phase, 31 - phase];
        let settings = options
            .into_iter()
            .enumerate()
            .filter_map(|(j, x)| (!options[..j].contains(&x)).then(|| Space::from_index(x)));
        mounted += usize::from(screen.evaluate(plan, job, trial, settings));
    }
    let leaders = screen.best.values().cloned().collect::<Vec<_>>();
    let finalists = leaders.len();
    for (score, job, current) in leaders {
        // An uncovered group may require simultaneous changes on both axes.
        let options = (0..32).map(Space::from_index).filter(|&c| {
            c != current
                && (score.0 > 0
                    || score.1
                    || c.distance(current) == 1
                    || (c.gap != current.gap
                        && c.aisle != current.aisle
                        && c.distance(current) == 2))
        });
        screen.evaluate(plan, job, trial, options);
    }
    let mut result = screen
        .best
        .into_values()
        .map(|(_, job, _)| job)
        .collect::<Vec<_>>();
    if let Some((_, job)) = screen.compact {
        if !result.iter().any(|a| a.floor == job.floor) {
            result.push(job);
        }
    }
    let info = json!({"racks":raw,"assembled":mounted,"probes":screen.tested,"families":finalists,
        "projected":screen.projected,"routed":result.len()});
    (result, info)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_clearance_and_outlet_order_is_reachable() {
        let space = (0..32).map(Space::from_index).collect::<Vec<_>>();
        for (n, s) in space.iter().enumerate() {
            assert!(!space[..n].contains(s));
            assert_eq!(s.distance(Space::from_index(31 - n)), 5);
        }
    }
}
