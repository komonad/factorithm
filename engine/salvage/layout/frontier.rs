//! Shortlist recovery floors using the same physical pins, beacon coverage
//! and initial routes as the final fabric. Manufacturing and direct disposal
//! keep independent alternatives until routing establishes feasibility.
use super::*;
use crate::salvage::sorting::branches::{Choice, Path};
use std::collections::BTreeMap;

mod bands;

/// Distance to first contact along columns shared by the two floors.
/// An occupied square may not cross the other floor's reserved outlet.
/// Two empty reservations are compatible.
pub(super) fn approach(upper: &Board, by: P, lower: &Board, start: i32) -> i32 {
    let mut edge = BTreeMap::<i32, (i32, i32)>::new();
    for (&pos, reserved) in upper
        .occ
        .keys()
        .map(|p| (p, false))
        .chain(upper.reserved.iter().map(|p| (p, true)))
    {
        let P(x, y) = pos + by;
        let e = edge.entry(x).or_insert((i32::MIN, i32::MIN));
        if !reserved {
            e.0 = e.0.max(y);
        }
        e.1 = e.1.max(y);
    }
    let free = |&P(x, y): &P, reserved: bool| {
        if y < start {
            return None;
        }
        let &(solid, any) = edge.get(&x)?;
        let top = if reserved { solid } else { any };
        Some(y.saturating_sub(top).saturating_sub(1).max(0))
    };
    lower
        .occ
        .keys()
        .filter_map(|p| free(p, false))
        .chain(lower.reserved.iter().filter_map(|p| free(p, true)))
        .min()
        .unwrap_or(0)
}

// Only the floor clearance changes between mounts. The assigned draw,
// machine poses in the rack and overflow schedules are unchanged.
fn measure(
    job: &Job,
    plant: &mut Plant<'_>,
    graph: &crate::synthesis::Graph,
    placed: &Plan,
    trial: usize,
) -> Answer<(Rank, i32)> {
    let mut limit = 0;
    let (g, p, _) = position(
        job,
        plant,
        graph.clone(),
        placed,
        trial,
        false,
        Some(&mut limit),
        None,
    )?;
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
    let available = cover.minimum.min(probe.initial);
    let missing = (1. - available).max(0.);
    let shortfall = (1. + crate::towers::margin(job) - available).max(0.);
    let space = area + gaps + (area as f64 * shortfall).ceil() as i64;
    Ok((
        (
            overflow,
            missing > crate::plan::EPS,
            space + wiring + repairs,
            wiring,
        ),
        limit,
    ))
}

type Rank = (i32, bool, i64, i64);
type Family = (bool, String);
type Leader = (Rank, Job, Space);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Connections {
    joint: bool,
    shared: bool,
    direct: bool,
}

fn connections(job: &Job) -> Connections {
    Connections {
        joint: super::super::joint(job),
        shared: job.floor["recovery_columns"]["shared_tail"] == true,
        direct: job
            .floor
            .get("recovery_contacts")
            .is_some_and(|s| s != "belt"),
    }
}

fn family(candidate: &Job) -> Family {
    let columns = &candidate.floor["recovery_columns"];
    let head = columns["separation"]
        .as_object()
        .and_then(|m| m.iter().find(|(_, path)| *path == "collector"))
        .map(|(item, _)| format!("/collector/{item}"))
        .unwrap_or_default();
    if let Some(rows) = candidate.floor.get("rows").and_then(Value::as_u64) {
        return (
            super::super::joint(candidate),
            format!("strips/{rows}/{}{head}", bands::profile(columns)),
        );
    }
    let flow = candidate.floor.get("flow_rows").is_some_and(|v| v == true);
    if flow || columns["matrix"] == true {
        let topology = match columns["separation"].as_object() {
            Some(map) if map.values().any(|m| m == "extract") => "extract",
            Some(map) if map.values().any(|m| m == "processor") => "converter",
            Some(_) => "filtered",
            None => "direct",
        };
        let groups = if columns["matrix"] == true {
            "matrix"
        } else {
            "rows"
        };
        return (
            super::super::joint(candidate),
            format!("{groups}/{flow}/{topology}{head}"),
        );
    }
    if let Some(decisions) = columns["separation"].as_object() {
        return (
            super::super::joint(candidate),
            serde_json::to_string(decisions).unwrap(),
        );
    }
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
    reused: usize,
    probes: BTreeMap<Vec<u8>, Answer<(Rank, i32)>>,
    projected: usize,
    best: BTreeMap<Family, Leader>,
    contacts: BTreeMap<Family, i32>,
    collectors: BTreeMap<Family, Vec<Choice>>,
    compact: Option<(Rank, Job)>,
    openings: BTreeMap<(Connections, String, Path), Leader>,
    alternatives: BTreeMap<(String, Path), Choice>,
    substitutions: usize,
    rejected: BTreeMap<String, usize>,
    reasons: BTreeMap<String, String>,
}

impl Screen {
    fn record(&mut self, job: &Job, rank: Rank, space: Space, profiles: &[Choice]) {
        let ports = connections(job);
        for offer in profiles {
            if offer.path == Path::Collector && job.floor["recovery_columns"]["trunks"] != true {
                continue;
            }
            let item = &offer.item;
            let path = offer.path;
            self.alternatives
                .entry((item.clone(), path))
                .or_insert_with(|| offer.clone());
            let key = (ports, item.clone(), path);
            if self.openings.get(&key).is_none_or(|(r, _, _)| rank < *r) {
                self.openings.insert(key, (rank, job.clone(), space));
            }
        }
    }

    fn extend(&mut self, plan: &Plan, trial: usize) {
        // Substitutions can move the processor into the sorting rack.
        // Compare them with independent and co-located consumers before
        // combining diversions that have passed physical projection.
        let mut combined = BTreeMap::<(Connections, Path), (BTreeMap<String, Path>, Leader)>::new();
        for ((ports, item, path), (_, mut job, space)) in std::mem::take(&mut self.openings) {
            job.floor.get_mut("recovery_columns").unwrap()["separation"] =
                json!({(item.clone()):path});
            let Some(leader) = self.evaluate_branch(plan, job, space, trial) else {
                continue;
            };
            let (map, best) = combined
                .entry((ports, path))
                .or_insert_with(|| (BTreeMap::new(), leader.clone()));
            map.insert(item, path);
            if leader.0 < best.0 {
                *best = leader;
            }
        }
        // Chute extraction can share a row with a separate filtered draw.
        // Join only physically mounted decisions on the same outlet type.
        for ((ports, path), (extracted, (_, origin, space))) in &combined {
            if *path != Path::Extract {
                continue;
            }
            for ((other, mode), (items, _)) in &combined {
                if other != ports || mode == path {
                    continue;
                }
                for (item, &route) in items {
                    if extracted.contains_key(item) {
                        continue;
                    }
                    let mut choices = extracted.clone();
                    choices.insert(item.clone(), route);
                    let mut job = origin.clone();
                    job.floor.get_mut("recovery_columns").unwrap()["separation"] = json!(choices);
                    self.evaluate_branch(plan, job, *space, trial);
                }
            }
        }
        for (map, (_, mut job, space)) in combined.into_values() {
            if map.len() < 2 {
                continue;
            }
            job.floor.get_mut("recovery_columns").unwrap()["separation"] = json!(map);
            self.evaluate_branch(plan, job, space, trial);
        }
    }

    // A processor and a chute may change both the available material
    // and the order of the remaining feeds. Recompute eligible heads on
    // each retained rack and keep its original overflow path in the pool.
    fn add_collectors(&mut self, plan: &Plan, trial: usize) -> usize {
        let mut alternatives = Vec::new();
        for (key, offers) in std::mem::take(&mut self.collectors) {
            let (_, origin, space) = &self.best[&key];
            for offer in offers {
                let mut job = origin.clone();
                let decisions = &mut job.floor.get_mut("recovery_columns").unwrap()["separation"];
                decisions[&offer.item] = json!(Path::Collector);
                alternatives.push((job, *space));
            }
        }
        let count = alternatives.len();
        for (job, space) in alternatives {
            self.substitutions += 1;
            self.evaluate(plan, job, trial, std::iter::once(space), None);
        }
        count
    }

    fn shapes(&mut self, plan: &Plan, trial: usize) -> Value {
        let mut roots = BTreeMap::<(Connections, bool, bool, bool), Leader>::new();
        for leader in self.best.values() {
            let (_, job, _) = leader;
            let c = &job.floor["recovery_columns"];
            if c["output_arms"] == true {
                continue;
            }
            let processor = c["separation"]
                .as_object()
                .is_some_and(|m| m.values().any(|v| v == "processor" || v == "extract"));
            let attempt = c["separation"]
                .as_object()
                .is_some_and(|m| m.values().any(|v| v == "extract"));
            let key = (
                connections(job),
                c["separation"].is_object(),
                processor,
                attempt,
            );
            if roots.get(&key).is_none_or(|v| leader.0 < v.0) {
                roots.insert(key, leader.clone());
            }
        }
        let recovery = Network::new(plan).ok();
        let mut proposed = 0;
        let mut mounted = 0;
        let mut matrix = 0;
        let mut rejected = BTreeMap::<String, usize>::new();
        for (_, job, space) in roots.into_values() {
            for (flow, grid) in [(true, false), (false, true), (true, true)] {
                if grid && job.floor["recovery_columns"]["shared_tail"] == true {
                    continue;
                }
                let mut target = job.clone();
                // A sparse incoming stream can pause a chain even when the
                // mean balance holds. Price catch-up service on every stage.
                if let Some(net) = recovery.as_ref().filter(|_| job.expected && job.beacons) {
                    let reserve = net.reserve_fraction(job.seconds as u64).min(0.5);
                    if reserve > crate::towers::margin(&job) {
                        target
                            .allocation
                            .entry("margin".into())
                            .or_insert(json!(reserve));
                    }
                }
                if flow {
                    target.floor.insert("flow_rows".into(), json!(true));
                }
                if grid {
                    target.floor.get_mut("recovery_columns").unwrap()["matrix"] = json!(true);
                }
                proposed += 1;
                let mut placement = None;
                let variations = (0..32)
                    .map(Space::from_index)
                    .filter(|&s| s.distance(space) <= 1);
                if self.evaluate(plan, target, trial, variations, Some(&mut placement)) {
                    mounted += 1;
                    matrix += usize::from(grid);
                    if placement.is_none() {
                        *rejected.entry("projection".into()).or_default() += 1;
                    }
                } else {
                    *rejected.entry("mount".into()).or_default() += 1;
                }
            }
        }
        json!({"proposed":proposed,"mounted":mounted,"matrix":matrix,"rejected":rejected})
    }

    fn evaluate_branch(
        &mut self,
        plan: &Plan,
        job: Job,
        space: Space,
        trial: usize,
    ) -> Option<Leader> {
        self.substitutions += 1;
        let nearby = (0..32)
            .map(Space::from_index)
            .filter(|&c| space.distance(c) <= 1);
        let mut local = None;
        self.evaluate(plan, job, trial, nearby, Some(&mut local));
        local
    }

    fn reject(&mut self, key: &Family, stage: &str, error: String) {
        *self.rejected.entry(stage.to_owned()).or_default() += 1;
        self.reasons.entry(key.1.clone()).or_insert(error);
    }

    fn evaluate(
        &mut self,
        plan: &Plan,
        mut job: Job,
        trial: usize,
        options: impl Iterator<Item = Space>,
        mut candidate: Option<&mut Option<Leader>>,
    ) -> bool {
        let key = family(&job);
        let columns = &job.floor["recovery_columns"];
        let branch = columns["separation"].is_object();
        let search = !branch
            && !job.floor.contains_key("flow_rows")
            && columns["matrix"] != true
            && columns["output_arms"] != true
            && !matches!(
                job.floor.get("recovery_sort").and_then(Value::as_str),
                Some("splitters" | "arms")
            );
        let (mut local, mut graph, mut plant) = match assembly(&job, plan, trial, false) {
            Ok(v) => v,
            Err(e) => {
                if branch {
                    self.reject(&key, "assembly", e)
                }
                return false;
            }
        };
        let offers = if search {
            plant.separations()
        } else {
            Vec::new()
        };
        let heads = if columns["trunks"] == true
            && columns["separation"]
                .as_object()
                .is_some_and(|s| !s.is_empty() && s.values().all(|p| p != "collector"))
        {
            plant.collectors()
        } else {
            Vec::new()
        };
        let placed = match attach(&plant, &mut graph, &local, false) {
            Ok(v) => v,
            Err(e) => {
                if branch {
                    self.reject(&key, "consumer", e)
                }
                return false;
            }
        };
        let mut reason = None;
        let mut ranked = false;
        for space in options {
            space.set(&mut job);
            local.floor.clone_from(&job.floor);
            self.tested += 1;
            // Branch substitutions and shape refinement can reach the
            // same floor. A screen is local to one job, plan and trial.
            let id = serde_json::to_vec(&(&local.floor, &local.allocation)).unwrap();
            let measured = match self.probes.entry(id) {
                std::collections::btree_map::Entry::Occupied(e) => {
                    self.reused += 1;
                    e.get().clone()
                }
                std::collections::btree_map::Entry::Vacant(e) => e
                    .insert(measure(&local, &mut plant, &graph, &placed, trial))
                    .clone(),
            };
            let (rank, limit) = match measured {
                Ok(v) => v,
                Err(e) => {
                    reason.get_or_insert(e);
                    continue;
                }
            };
            if let Some(slot) = candidate.as_deref_mut() {
                if slot.as_ref().is_none_or(|best| rank < best.0) {
                    *slot = Some((rank, job.clone(), space));
                }
            }
            self.projected += 1;
            ranked = true;
            self.record(&job, rank, space, &offers);
            if self.best.get(&key).is_none_or(|(v, _, _)| rank < *v) {
                self.contacts.insert(key.clone(), limit);
                if heads.is_empty() {
                    self.collectors.remove(&key);
                } else {
                    self.collectors.insert(key.clone(), heads.clone());
                }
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
        if branch && !ranked {
            self.reject(&key, "projection", reason.unwrap_or_default());
        }
        true
    }
}

/// Rank a small set of opposed collectors before committing any long
/// routes. The shape generator already orders banks by lane demand and
/// footprint. Keep different outlet phases even at the same footprint.
fn opening(plan: &Plan, mut offers: Vec<Job>, round: usize) -> Vec<Job> {
    let mut phases = std::collections::BTreeSet::new();
    offers.sort_by_key(|job| {
        let spec = &job.floor["recovery_columns"];
        let handoff = connections(job);
        (spec["output_arms"] == true, !handoff.direct,
            spec["through_feeds"] != true, handoff.shared,
            spec["beacons"] == 0)
    });
    offers.retain(|job| {
        let spec = &job.floor["recovery_columns"];
        let mode = job.floor.get("recovery_contacts").and_then(Value::as_str).unwrap_or("belt");
        phases.insert((spec["phase"].as_u64(), spec["pairs"].as_u64(), spec["beacons"].as_u64(),
            mode.to_owned(), connections(job)))
    });
    let mut ranked = Vec::new();
    let limit = offers.len().min(12);
    for (i, mut job) in offers.into_iter().take(limit).enumerate() {
        crate::progress::batch("试排对向回收列", i + 1, limit);
        // The consumer row orientation and the recycler outlet phase are
        // independent. Check both orientations at each phase.
        for variant in [round, round + 1] {
            job.floor.insert("variant".into(), json!(variant));
            clearance(&mut job, 1, 1, 0, 0, true);
            let Ok((mut cfg, mut graph, mut plant)) = assembly(&job, plan, variant, false) else {
                continue;
            };
            let Ok(placed) = attach(&plant, &mut graph, &cfg, false) else { continue };
            let feed = plant.feed_state();
            for border in [0, 1] {
                clearance(&mut job, 1, 1, border, 0, true);
                cfg.floor.clone_from(&job.floor);
                plant.reset_feed(&feed);
                let Ok((g, p, _)) = position(&cfg, &mut plant, graph.clone(), &placed,
                    variant, false, None, None) else { continue };
                let factory = &plant.net.factory;
                let cover = crate::towers::coverage(&cfg, factory, variant, &g, &p);
                if cover.minimum + crate::plan::EPS < 1. { continue; }
                let Ok(probe) = crate::towers::project(&cfg, factory, variant, &g, &p) else {
                    continue;
                };
                let overflow = (p.size.0 - 2 - job.max_depth.unwrap_or(i32::MAX)).max(0)
                    + (p.size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0);
                let loss = (1. - probe.cover.minimum).max(0.);
                let pitch = (p.size.area() as f64).sqrt().ceil() as i64;
                let repairs = (probe.routes.hot.len() + 3 * probe.lost.len()) as i64;
                // Price displaced pads against the hull they save. A routing
                // projection can recover its lost coverage during negotiation.
                let area = i64::from(p.size.area());
                let cost = area + (loss * area as f64).ceil() as i64 + repairs * pitch.isqrt();
                ranked.push(((overflow, cost, area), job.clone()));
            }
        }
    }
    ranked.sort_by_key(|v| v.0);
    let mut distinct = std::collections::BTreeSet::new();
    ranked.retain(|(_, job)| distinct.insert((
        job.floor.get("recovery_contacts").map(Value::to_string),
        job.floor["variant"].as_u64(), job.floor["recovery_columns"]["phase"].as_u64(),
    )));
    ranked.into_iter().take(4).map(|(_, job)| job).collect()
}

/// Spread outlet families across rounds. Neighbouring clearances and
/// auxiliary withdrawals share the same projection budget as the main rack.
fn progressive(plan: &Plan, candidates: Vec<Job>, round: usize) -> (Vec<Job>, Value) {
    let raw = candidates.len();
    let anchor = opening(plan, candidates.clone(), round);
    let budget = candidates[0].joint_search_steps.unwrap_or(3).clamp(1, 6);
    let mut groups = BTreeMap::<_, Vec<Job>>::new();
    for job in candidates {
        groups.entry((family(&job), connections(&job))).or_default().push(job);
    }
    let mut families = groups.into_values().collect::<Vec<_>>();
    let count = families.len();
    let start = round.wrapping_mul(budget) % count;
    families.rotate_left(start);
    let take = count.min(budget * 4);
    let mut screen = Screen::default();
    let mut mounted = 0;
    for (i, group) in families.into_iter().take(take).enumerate() {
        crate::progress::batch("比较回收列与分拣方式", i + 1, take);
        let mut job = group[round % group.len()].clone();
        // Receiver orientation is independent of the outlet positions.
        let variant = round + (i + round) % 2;
        job.floor.insert("variant".into(), json!(variant));
        let tight = Space { gap: 1, aisle: 1, border: 0, overlap: 0, ordered: true };
        let other = Space::from_index(i + round);
        let options = [tight, other].into_iter().take(1 + usize::from(tight != other));
        mounted += usize::from(screen.evaluate(plan, job, variant, options, None));
    }
    let mut outlets = std::mem::take(&mut screen.openings).into_iter().collect::<Vec<_>>();
    let n = outlets.len();
    if n > 0 {
        outlets.rotate_left(round.wrapping_mul(budget) % n);
    }
    for (i, ((_, item, path), (_, mut job, space))) in outlets.into_iter().take(budget).enumerate() {
        crate::progress::batch("校核回收支路", i + 1, n.min(budget));
        let variant = job.floor["variant"].as_u64().unwrap_or(round as u64) as usize;
        job.floor.get_mut("recovery_columns").unwrap()["separation"] = json!({(item):path});
        screen.evaluate(plan, job, variant, std::iter::once(space), None);
    }
    let mut ranked = screen.best.into_values().collect::<Vec<_>>();
    ranked.sort_by_key(|v| v.0);
    let mut choices = ranked.into_iter().take(budget).map(|v| v.1).collect::<Vec<_>>();
    if let Some((_, cfg)) = screen.compact {
        if !choices.iter().any(|v| v.floor == cfg.floor) {
            choices.push(cfg);
        }
    }
    for candidate in anchor {
        if !choices.iter().any(|job| job.floor == candidate.floor && job.allocation == candidate.allocation) {
            choices.push(candidate);
        }
    }
    let report = json!({
        "racks":raw, "families":count, "assembled":mounted,
        "probes":screen.tested, "projected":screen.projected, "routed":choices.len(),
        "separation":{"tried":n.min(budget), "rejected":screen.rejected},
    });
    (choices, report)
}

pub(in crate::salvage) fn select(
    plan: &Plan,
    candidates: Vec<Job>,
    trial: usize,
) -> (Vec<Job>, Value) {
    if candidates.is_empty() {
        return Default::default();
    }
    if candidates[0].first_route.is_some() {
        return (opening(plan, candidates, trial), Value::Null);
    }
    if candidates[0].attempts.is_none()
        && matches!(candidates[0].effort, Some(crate::plan::Effort::First | crate::plan::Effort::Balanced))
    {
        return progressive(plan, candidates, trial);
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
        mounted += usize::from(screen.evaluate(plan, job, trial, settings, None));
    }
    screen.extend(plan, trial);
    let shapes = screen.shapes(plan, trial);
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
        screen.evaluate(plan, job, trial, options, None);
    }
    let strips = screen.bands(plan, trial);
    // A contact changes how upstream pins are priced. Rebuild the floor
    // for every approach distance and keep the initial routing candidate.
    let mut reserve = Vec::new();
    let mut probes = 0;
    let mut reached = 0;
    let mut accepted = 0;
    let mut limits = BTreeMap::<i32, usize>::new();
    for (key, limit) in std::mem::take(&mut screen.contacts) {
        *limits.entry(limit).or_default() += 1;
        let (score, job, current) = screen.best[&key].clone();
        let choices = (1..=limit)
            .filter(|&n| n != 2 && n != current.overlap)
            .map(|overlap| Space { overlap, ..current });
        let first = screen.tested;
        let projected = screen.projected;
        if limit < 1 || limit == 1 && current.overlap == 1 {
            continue;
        }
        screen.evaluate(plan, job.clone(), trial, choices, None);
        probes += screen.tested - first;
        reached += screen.projected - projected;
        if screen.best[&key].0 < score {
            reserve.push(job);
            accepted += 1;
        }
    }
    let head_variants = screen.add_collectors(plan, trial);
    let mut result = screen
        .best
        .into_values()
        .map(|(_, job, _)| job)
        .collect::<Vec<_>>();
    result.extend(reserve);
    if let Some((_, job)) = screen.compact {
        if !result.iter().any(|a| a.floor == job.floor) {
            result.push(job);
        }
    }
    let info = json!({"racks":raw,"assembled":mounted,"shapes":shapes,"strips":strips,"probes":screen.tested,"reused":screen.reused,"families":finalists,
        "projected":screen.projected,"routed":result.len(),
        "approach":{"limits":limits, "tested": probes, "projected":reached, "improved":accepted},
        "separation":{"tried":screen.substitutions,"combined_collectors":head_variants,"rejected":screen.rejected,"examples":screen.reasons,
            "choices":screen.alternatives.values().collect::<Vec<_>>()}});
    (result, info)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_observes_both_footprints_and_only_moving_inlets() -> Answer<()> {
        let mut upper = Board::default();
        let mut lower = Board::default();
        upper.belt(P(0, 1), E)?;
        upper.belt(P(1, 5), E)?;
        lower.belt(P(2, 10), E)?;
        lower.belt(P(3, 13), E)?;
        lower.belt(P(2, 4), E)?;
        let by = P(2, 2);
        assert_eq!(approach(&upper, by, &lower, 10), 5);
        lower.reserved.insert(P(3, 11));
        assert_eq!(approach(&upper, by, &lower, 10), 3);
        upper.reserved.insert(P(1, 7));
        assert_eq!(approach(&upper, by, &lower, 10), 3);
        upper.reserved.insert(P(0, 6));
        assert_eq!(approach(&upper, by, &lower, 10), 1);
        Ok(())
    }

    #[test]
    fn pooled_outlets_keep_the_unshared_pose_for_each_pickup_method() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/fulgora-recovery-1.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        let job = job.for_surface(&plan.surface);
        let net = Network::new(&plan)?;
        job.inserters.scope(|| job.quality.build(job.modules, || {
            crate::inserters::dispatch(&job, &plan, || {
                let proposals = crate::salvage::array::proposals(&job, &net, 0);
                let mut tested = 0;
                for pose in &proposals {
                    let columns = &pose.floor["recovery_columns"];
                    if columns["shared_tail"] != true || columns["output_arms"] == true
                        || !pose.floor.contains_key("recovery_contacts")
                    {
                        continue;
                    }
                    let mut independent = pose.floor.clone();
                    independent.get_mut("recovery_columns").unwrap().as_object_mut().unwrap()
                        .remove("shared_tail");
                    assert!(proposals.iter().any(|q| q.floor == independent));
                    tested += 1;
                }
                assert!(tested > 0);
                Ok(())
            })
        }))
    }

    #[test]
    fn moving_secondary_recovery_to_a_collector_reattaches_its_consumers() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/fulgora-recovery-1.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        let job = job.for_surface(&plan.surface);
        let net = Network::new(&plan)?;
        let trial = 0;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    let mut failures = Vec::new();
                    for mut cfg in crate::salvage::array::proposals(&job, &net, trial) {
                        let Ok((_, _, initial)) = assembly(&cfg, &plan, trial, false) else {
                            continue;
                        };
                        let Some(c) = initial
                            .separations()
                            .into_iter()
                            .find(|c| c.path == Path::Extract)
                        else {
                            continue;
                        };
                        cfg.floor.get_mut("recovery_columns").unwrap()["separation"] =
                            json!({(c.item.clone()):c.path});
                        let (local, mut graph, plant) = match assembly(&cfg, &plan, trial, false) {
                            Ok(v) => v,
                            Err(e) => {
                                failures.push(e);
                                continue;
                            }
                        };
                        let placed = attach(&plant, &mut graph, &local, false)?;
                        let (_, op) = net.branches.iter().find(|(k, _)| *k == c.item).unwrap();
                        assert!(!plant.rack.ports.contains_key(&c.item));
                        assert!(!placed.inputs_s.contains_key(&c.item));
                        for k in op
                            .outputs
                            .keys()
                            .filter(|k| net.factory.inputs_s.contains_key(*k))
                        {
                            assert!(plant.rack.ports.contains_key(k));
                            assert!(graph.external.iter().any(|&z| graph.sink(z).name == *k));
                        }
                        assert_eq!(
                            plant
                                .rack
                                .board
                                .entities
                                .iter()
                                .filter(|e| e.recipe == op.recipe)
                                .count(),
                            1
                        );
                        assert!(!graph.blocks.iter().any(|b| b
                            .cell
                            .board
                            .entities
                            .iter()
                            .any(|e| e.recipe == op.recipe)));
                        return Ok(());
                    }
                    Err(format!("缺少可连接的回收列 · {:?}", failures.first()))
                })
            })
        })
    }

    #[test]
    fn a_collector_can_coexist_with_local_conversion_and_shared_outputs() -> Answer<()> {
        let mut cfg = Job::parse(include_str!("../../../examples/fulgora-recovery-1.json"))?;
        cfg.floor.insert(
            "recovery_columns".into(),
            json!({
                "trunks":true, "separation":{"iron-plate":"processor", "copper-plate":"extract"}
            }),
        );
        for (name, val) in [("flow_rows", json!(true)), ("rows", json!(2))] {
            cfg.floor.insert(name.into(), val);
            let mut alternate = cfg.clone();
            let decisions = &mut alternate.floor.get_mut("recovery_columns").unwrap()["separation"];
            decisions["stone"] = json!(Path::Collector);
            assert_ne!(family(&cfg), family(&alternate));
            assert_eq!(
                alternate.floor["recovery_columns"]["separation"]["iron-plate"],
                "processor"
            );
        }
        Ok(())
    }

    #[test]
    fn every_clearance_and_outlet_order_is_reachable() {
        let space = (0..32).map(Space::from_index).collect::<Vec<_>>();
        for (n, s) in space.iter().enumerate() {
            assert!(!space[..n].contains(s));
            assert_eq!(s.distance(Space::from_index(31 - n)), 5);
        }
    }
}
