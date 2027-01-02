//! Assign solid flows to ordered two-lane tracks. An assignment specifies
//! incidences and sides. Coordinates are solved after the flow constraints.
use super::{faces, hands};
use crate::{
    board::*,
    catalog::data,
    heat, inserters,
    plan::{Answer, Job, Plan, EPS},
    report::{self, Candidate},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

mod liquid;
mod pack;
mod realize;
mod topology;

type Set = u32;

fn bits(mut mask: Set) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let k = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(k)
    })
}

#[derive(Debug)]
struct Material<'a> {
    item: &'a str,
    rate: f64,
    source: Option<usize>,
    boundary: bool,
}

#[derive(Clone, Copy, Debug)]
enum Site {
    Process(usize),
    Burner,
    Recovery,
}

#[derive(Debug)]
struct Row<'a> {
    site: Site,
    size: P,
    count: usize,
    feed: Set,
    output: Set,
    fluids: BTreeSet<&'a str>,
    valve: Option<(&'a str, bool)>,
}

impl Row<'_> {
    fn solid(&self) -> Set {
        self.feed | self.output
    }
    fn width(&self, pitch: i32) -> i32 {
        self.size.0 + (self.count as i32 - 1) * pitch
    }
    fn pitch(&self) -> i32 {
        self.size.0 + i32::from(!self.fluids.is_empty())
    }
}

struct Attachment<'a> {
    options: Vec<Board>,
    extensions: [i32; 2],
    control: (&'a str, bool),
}

struct Model<'a> {
    plan: &'a Plan,
    job: &'a Job,
    items: Vec<Material<'a>>,
    rows: Vec<Row<'a>>,
    fuel: Option<&'a str>,
    compact: bool,
    attached: BTreeMap<usize, Attachment<'a>>,
    direct: bool,
    nonlocal: Set,
}

impl<'a> Model<'a> {
    fn lower(job: &'a Job, plan: &'a Plan, trial: usize, compact: bool) -> Option<Self> {
        if !enabled(job, plan) || job.design.get("mixed_inlets").is_some_and(|v| v == false) {
            return None;
        }
        let db = data();
        let mut supplies = BTreeMap::<&str, (Option<usize>, f64)>::new();
        for (k, &rate) in &plan.inputs_s {
            if !db.is_fluid(k) {
                supplies.insert(k, (None, rate));
            }
        }
        for (i, op) in plan.processes.iter().enumerate() {
            let prototype = &db.machines[&op.machine];
            if prototype.vector_to_place_result.is_some() || prototype.burner.is_some() {
                return None;
            }
            for (k, &rate) in &op.outputs {
                if !db.is_fluid(k) && supplies.insert(k, (Some(i), op.runs_s * rate)).is_some() {
                    return None;
                }
            }
        }
        if supplies.is_empty() || supplies.len() > Set::BITS as usize - 1 {
            return None;
        }
        let mut items = Vec::new();
        let mut nonlocal = 0;
        for (item, (source, rate)) in supplies {
            let boundary = source.is_none() || plan.outputs_s.contains_key(item);
            let side = inserters::belt(item);
            let cap = if source.is_none() {
                side.rate(db, item)
            } else {
                side.speed(db) * 0.5
            };
            if rate > cap + EPS {
                return None;
            }
            if boundary {
                nonlocal |= 1 << items.len();
            }
            items.push(Material {
                item,
                rate,
                source,
                boundary,
            });
        }
        if plan.outputs_s.keys().any(|k| db.is_fluid(k)) {
            return None;
        }
        let mask = |k: &str| items.iter().position(|m| m.item == k).map(|j| 1u32 << j);
        let mut rows = vec![];
        for (i, op) in plan.processes.iter().enumerate() {
            let mut fluids = BTreeSet::new();
            let mut feed: Set = 0;
            let mut output: Set = 0;
            for (k, target) in op
                .inputs
                .keys()
                .map(|k| (k, true))
                .chain(op.outputs.keys().map(|k| (k, false)))
            {
                if db.is_fluid(k) {
                    fluids.insert(k.as_str());
                } else if target {
                    feed |= mask(k)?;
                } else {
                    output |= mask(k)?;
                }
            }
            let distinct = (nonlocal & (feed | output)).count_ones()
                + (output & !nonlocal).count_ones()
                + (feed & !nonlocal).count_ones().div_ceil(2);
            if feed & output != 0 || distinct > 2 {
                return None;
            }
            let size = dimensions(&op.machine, N);
            if size.0 != size.1 {
                return None;
            }
            let nominal = op.runs_s / (op.capacity(0) * job.utilization);
            let count = ((nominal - EPS).ceil() as usize).max(1);
            if count > crate::fabric::GRID_TILES as usize / size.area() as usize {
                return None;
            }
            let valve = op
                .outputs
                .keys()
                .filter(|k| db.is_fluid(k))
                .find(|k| {
                    plan.processes.iter().any(|p| {
                        p.recipe != op.recipe
                            && p.outputs.contains_key(*k)
                            && p.inputs.keys().any(|a| {
                                plan.processes
                                    .iter()
                                    .any(|z| z.inputs.contains_key(*k) && z.outputs.contains_key(a))
                            })
                    })
                })
                .map(|k| (k.as_str(), false));
            rows.push(Row {
                site: Site::Process(i),
                size,
                count,
                feed,
                output,
                fluids,
                valve,
            });
        }
        let mut model = Self {
            plan,
            job,
            items,
            rows,
            fuel: None,
            compact,
            attached: BTreeMap::new(),
            direct: false,
            nonlocal,
        };
        if db.heating.contains(&plan.surface) {
            model.support(trial)?;
        } else if !plan.recycle_s.is_empty() || db.lightning.contains_key(&plan.surface) {
            return None;
        }
        Some(model)
    }

    /// A co-product can stop the only fuel source during an output stall.
    /// Select both surplus consumers from the material balance and gate them
    /// on opposite thresholds of the same internal fluid network.
    fn support(&mut self, trial: usize) -> Option<()> {
        let db = data();
        let (fuel, &excess) = self.plan.recycle_s.first_key_value()?;
        if self.plan.recycle_s.len() != 1 || !inserters::allowed("burner-inserter") {
            return None;
        }
        let j = self.items.iter().position(|m| m.item == fuel)?;
        let energy = db.thermal.fuels.get(fuel)? * db.thermal.effectivity;
        let burn = (excess * energy / heat::tower_watts()).ceil() as usize;
        let made = &self.plan.processes[self.items[j].source?];
        let mut matches = made
            .inputs
            .keys()
            .filter(|k| db.is_fluid(k))
            .flat_map(|k| {
                self.plan
                    .processes
                    .iter()
                    .enumerate()
                    .filter(move |(_, op)| op.outputs.contains_key(k))
                    .map(move |(i, _)| (k, i))
            })
            .filter(|(_, i)| self.rows[*i].output.count_ones() == 1);
        let (fluid, source) = matches.next()?;
        if matches.next().is_some()
            || burn == 0
            || burn > self.rows.iter().map(|r| r.count).sum::<usize>()
        {
            return None;
        }
        let other = bits(self.rows[source].output).next()?;
        self.fuel = Some(fuel);
        self.direct = burn > 1 && trial.is_multiple_of(2);
        for _ in usize::from(self.direct)..burn {
            self.rows.push(Row {
                site: Site::Burner,
                size: dimensions(TOWER, N),
                count: 1,
                feed: 1 << j,
                output: 0,
                fluids: Default::default(),
                valve: None,
            });
        }
        for (item, high) in [(j, true), (other, false)] {
            let branch = if high {
                trial / 2 % 2 == 1
            } else {
                trial / 2 % 3 != 2
            };
            if branch && self.attach(item, fluid, high, trial).is_some() {
                continue;
            }
            let m = &self.items[item];
            let options = crate::recovery::track_pairs(m.item, m.rate, self.job, E, 1).ok()?;
            if options.is_empty() {
                return None;
            }
            let phase = if high { trial } else { trial / options.len() };
            let (lo, hi) = options[phase % options.len()].bounds();
            self.rows.push(Row {
                site: Site::Recovery,
                size: P(hi.0 - lo.0, hi.1 - lo.1 - 2),
                count: 1,
                feed: 1 << item,
                output: 0,
                fluids: Default::default(),
                valve: Some((fluid.as_str(), high)),
            });
        }
        Some(())
    }

    /// A relief device may take a co-product from inventory before it
    /// ever occupies a lane. Its bounding box participates in packing.
    fn attach(&mut self, item: usize, fluid: &'a str, high: bool, trial: usize) -> Option<()> {
        let m = &self.items[item];
        let owner = m.source?;
        let row = &self.rows[owner];
        if row.count != 1 || self.attached.contains_key(&owner) {
            return None;
        }
        let mut draft = Board::default();
        draft
            .machine(&self.plan.processes[owner], P::default(), N)
            .ok()?;
        let mut candidates = Vec::new();
        for face in [E, W] {
            for mut b in
                crate::recovery::direct(&draft, P::default(), face, S, m.item, m.rate, self.job)
                    .unwrap_or_default()
            {
                let (lo, hi) = b.bounds();
                let half = row.size.1 / 2;
                let extra = [-lo.0 - row.size.0 / 2, hi.0 - row.size.0 + row.size.0 / 2];
                b.remove_unwired(&BTreeSet::from([P::default()]));
                let off = b
                    .entities
                    .iter()
                    .filter(|e| e.name.ends_with("inserter"))
                    .map(|e| e.pos.1.abs())
                    .sum::<i32>();
                let spill = (-lo.1 - half).max(0) + (hi.1 - row.size.1 + half).max(0);
                if !self.compact && spill > 0 {
                    continue;
                }
                let score = (
                    extra[0] + extra[1],
                    (face == E) != (trial / 4).is_multiple_of(2),
                    spill,
                    off,
                );
                candidates.push((score, extra, b));
            }
        }
        candidates.sort_by_key(|v| v.0);
        let extensions = candidates.first()?.1;
        let options = candidates
            .into_iter()
            .filter(|v| v.1 == extensions)
            .map(|v| v.2)
            .collect();
        self.attached.insert(
            owner,
            Attachment {
                options,
                extensions,
                control: (fluid, high),
            },
        );
        Some(())
    }

    fn extension(&self, row: usize) -> [i32; 2] {
        self.attached
            .get(&row)
            .map(|a| a.extensions)
            .unwrap_or_default()
    }
}

pub(crate) fn enabled(job: &Job, plan: &Plan) -> bool {
    !job.beacons
        && job.layout_search.is_empty()
        && job.floor.keys().all(|k| k == "variant")
        && job.allocation.is_empty()
        && plan.processes.len() >= 2
        && plan.nodes.is_empty()
        && !plan.processes.iter().any(|op| op.beacons)
        && !job.platform()
        && !job.recycle_overflow
        && plan.fluid_void_s.is_empty()
}

pub(crate) fn candidate(job: &Job, plan: &Plan, trial: usize, compact: bool) -> Option<Candidate> {
    inserters::single_layer_outputs(plan, || search(job, plan, trial, compact))
}

fn search(job: &Job, plan: &Plan, trial: usize, compact: bool) -> Option<Candidate> {
    // Paired thermal proposals vary the feed, then the drain geometry.
    // Visit the full rail before asking for a mandatory direct socket.
    let opening = job.first_route.is_some();
    let index = trial;
    let trial = if data().heating.contains(&plan.surface) {
        trial ^ 1
    } else {
        trial
    };
    let model = Model::lower(job, plan, trial, compact)?;
    crate::progress::stage("匹配生产排和共用带道");
    let choices = topology::alternatives(&model);
    let floors = pack::search(&model, &choices, trial);
    let budget = if opening {
        if compact {
            6
        } else {
            3
        }
    } else {
        9
    };
    let mut routed = 0;
    let mut tested = BTreeSet::new();
    let mut diversity = BTreeMap::new();
    for f in floors.iter().take(1000) {
        if !tested.insert((
            f.assignment.tracks.clone(),
            f.assignment.band.clone(),
            f.dir.clone(),
            f.span,
            f.fold.is_some(),
        )) {
            continue;
        }
        let used = diversity
            .entry((
                f.assignment.band.clone(),
                f.dir.clone(),
                f.pitch.clone(),
                f.fold.is_some(),
            ))
            .or_insert(0);
        if *used >= 2 {
            continue;
        }
        let draw = || {
            let mut draft = realize::place(&model, f)?;
            liquid::assign(&model, f, &mut draft.board, trial % 4)?;
            let mut variants = vec![];
            let mut feeds = if model.direct || trial / 2 % 2 == 0 {
                realize::feeds(&model, f, &draft.board)
                    .into_iter()
                    .map(Some)
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            if feeds.is_empty() && !model.direct {
                feeds.push(None);
            }
            for pose in feeds {
                let mut proposal = draft.clone();
                let b = &mut proposal.board;
                if let Some((p, d, offset)) = pose {
                    heat::self_fueled::install(b, p, d, offset, model.fuel.unwrap(), 0)?;
                }
                if model.fuel.is_some() && heat::perimeter::preferred(job) {
                    if heat::perimeter::reserve(b, f.span).is_err()
                        || trial / 2 % 2 == 1 && heat::perimeter::bridge(b).is_err()
                    {
                        continue;
                    }
                    let mut preview = b.clone();
                    if preview
                        .open_spans()
                        .and_then(|()| heat::grow(&mut preview, f.span, &[], &[]))
                        .is_err()
                    {
                        continue;
                    }
                }
                variants.push(proposal);
            }
            Ok::<_, String>(variants)
        };
        let Ok(drafts) = draw() else {
            continue;
        };
        if drafts.is_empty() {
            continue;
        }
        *used += 1;
        routed += 1;
        crate::progress::batch("共带排布与管线协商", routed, budget);
        // A shared socket and a dedicated heater can lead to different
        // inlet routes even on identical machine and belt coordinates.
        let mut best = None;
        for draft in drafts {
            match realize::finish(&model, f, draft, trial) {
                Ok(mut v) => {
                    v.trial = index;
                    let cost = (
                        v.metrics["area"].as_i64().unwrap_or_default(),
                        v.metrics["compact"].as_i64().unwrap_or_default(),
                        v.heating["estimated_startup_s"]
                            .as_u64()
                            .unwrap_or_default(),
                    );
                    if best.as_ref().is_none_or(|(old, _)| cost < *old) {
                        best = Some((cost, v));
                    }
                }
                Err(msg) => crate::progress::route(Some(&msg)),
            }
        }
        if let Some((_, v)) = best {
            crate::progress::route(None);
            return Some(v);
        }
        if routed >= budget {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_topologies(m: &Model<'_>) {
        let paths = topology::alternatives(m);
        assert!(!paths.is_empty());
        for path in paths {
            let mut used = 0;
            for (k, &line) in path.tracks.iter().enumerate() {
                assert_eq!(used & line, 0);
                assert!((1..=2).contains(&line.count_ones()));
                used |= line;
                let mut faces = BTreeSet::new();
                for (row, r) in m
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.solid() & line != 0)
                {
                    assert!(path.band[row] == k || path.band[row] == k + 1);
                    if r.output & line != 0 {
                        assert!(faces.insert(path.band[row]));
                    }
                }
            }
            assert_eq!(used, (1 << m.items.len()) - 1);
        }
    }

    #[test]
    fn opposed_taps_have_distinct_lanes_and_reachable_faces() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/aquilo-120.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    for variant in 0..2 {
                        let model = Model::lower(&job, &plan, variant, true).unwrap();
                        check_topologies(&model);
                        let choices = topology::alternatives(&model);
                        assert!(choices
                            .iter()
                            .any(|a| a.tracks.iter().any(|t| t.count_ones() == 2)));
                        let floors = pack::search(&model, &choices, variant);
                        assert!(floors.iter().any(|p| p.fold.is_some()));
                        assert!(floors.iter().any(|p| p.fold.is_none()));
                    }
                    Ok(())
                })
            })
        })
    }

    #[test]
    fn dedicated_and_boundary_heaters_compete_for_the_same_maker() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/aquilo-120.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    let model = Model::lower(&job, &plan, 0, true).unwrap();
                    let fuel = model.fuel.unwrap();
                    let maker = plan
                        .processes
                        .iter()
                        .find(|op| op.outputs.contains_key(fuel))
                        .unwrap();
                    let choices = topology::alternatives(&model);
                    let floors = pack::search(&model, &choices, 0);
                    let floor = &floors[0];
                    let mut b = Board::default();
                    let at = P(
                        dimensions(TOWER, N).0 + 1 + dimensions(&maker.machine, N).0 / 2,
                        floor.span.1 / 2,
                    );
                    b.machine(maker, at, N)?;
                    let mut edges = BTreeSet::new();
                    for (p, d, shift) in realize::feeds(&model, floor, &b) {
                        let mut proposal = b.clone();
                        heat::self_fueled::install(&mut proposal, p, d, shift, fuel, 0)?;
                        heat::perimeter::reserve(&mut proposal, floor.span)?;
                        assert!(heat::perimeter::covered(&proposal));
                        let arm = proposal
                            .entities
                            .iter()
                            .find(|e| e.name == "burner-inserter")
                            .unwrap();
                        assert_eq!(proposal.get(arm.pos.step(arm.d, 1)).unwrap().pos, at);
                        edges.insert(tiles(p, dimensions(TOWER, N)).any(|q| q.0 == 0));
                    }
                    assert_eq!(edges, BTreeSet::from([false, true]));
                    Ok(())
                })
            })
        })
    }

    fn fuel_order() -> serde_json::Value {
        json!({
            "quality":{"machines":"normal","beacons":"normal","modules":"normal","inserters":"normal"},
            "beacons":false, "machine_modules":false,
            "power":{"pole":"medium-electric-pole"},
            "belts":{"allowed":["basic","fast"], "input":{"tier":"basic","stacked":true},
                "output":{"tier":"basic","stacked":true}},
            "per_min":{"rocket-fuel":30},"raw":["light-oil"],"objective":"area","attempts":1
        })
    }

    fn generate(order: &serde_json::Value) -> Answer<serde_json::Value> {
        serde_json::from_str(&crate::generate(&order.to_string())?).map_err(|e| e.to_string())
    }

    #[test]
    fn shared_witness_replays_with_stack_capable_ports() -> Answer<()> {
        let mut order = fuel_order();
        let result = generate(&order)?;
        let replay = &result["search"]["replay"];
        assert!(replay["floor"]["shared_tracks"].is_string());
        assert!(result["layout"]["entities"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e[5] != STACK));
        order
            .as_object_mut()
            .unwrap()
            .extend(replay.as_object().unwrap().clone());
        assert_eq!(
            generate(&order)?["construction_blueprint"],
            result["construction_blueprint"]
        );
        order["floor"]["shared_tracks"] = json!("unavailable");
        assert!(Job::parse(&order.to_string()).is_err());
        Ok(())
    }

    #[test]
    fn a_shared_candidate_keeps_the_independent_assignment_search_open() -> Answer<()> {
        let mut order = fuel_order();
        order["per_min"] = json!({"rocket-fuel":20, "sulfur":90});
        order["raw"] = json!(["light-oil", "water", "petroleum-gas"]);
        order["inserter_capacity_level"] = json!(0);
        order["belt_stack_size"] = json!(1);
        order["inserters"] = json!(["inserter", "long-handed-inserter", "fast-inserter"]);
        for side in ["input", "output"] {
            order["belts"][side]["stacked"] = json!(false);
        }
        let result = generate(&order)?;
        let area = |v: &serde_json::Value| v["metrics"]["area"].as_u64().unwrap();
        for mode in ["compact", "regular"] {
            order["floor"] = json!({"shared_tracks":mode,"resolved":true,"variant":0});
            let constrained = generate(&order)?;
            assert!(area(&result) < area(&constrained));
        }
        Ok(())
    }

    #[test]
    fn liquid_fed_donors_can_share_a_rail_without_heating() -> Answer<()> {
        let job = Job::parse(
            r#"{"per_min":{"rocket-fuel":6},"raw":["light-oil"],"surface":"nauvis","beacons":false,"belts":{"input":{"stacked":false},"output":{"stacked":false}}}"#,
        )?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    let model = Model::lower(&job, &plan, 0, true).ok_or("未匹配到固体供料关系")?;
                    check_topologies(&model);
                    assert!(model.fuel.is_none());
                    let c = candidate(&job, &plan, 0, true).ok_or("无法接通液体和内部料带")?;
                    assert!(c
                        .b
                        .entities
                        .iter()
                        .all(|e| e.name != HEAT && e.name != TOWER));
                    c.check(&job, &plan)
                })
            })
        })
    }
}
