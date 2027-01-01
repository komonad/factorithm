//! Evaluate cell positions before committing to a full belt and pipe search.
//! An intake assembly is invariant across floor clearances. Its consumer
//! graph is cloned for each mount because placement can rotate contacts.
use super::*;
use crate::catalog::Map;
use crate::plan::EPS;
use crate::synthesis::Graph;
use std::collections::BTreeSet;

#[derive(Default)]
struct Screen {
    errors: Map<usize>,
    tried: usize,
    equivalent: usize,
    geometries: usize,
    opening: bool,
    families: Vec<Value>,
    rows: Vec<(Rank, Job, Value)>,
}

type Rank = (bool, i64, i32, i64);

/// Mounts within one equipment and allocation family can differ only in
/// their floor decisions. Include directed pins and the router seed so a
/// second lane assignment remains eligible even at identical offsets.
fn routing_key(job: &Job, p: &crate::placement::Placement) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut key = std::collections::hash_map::DefaultHasher::new();
    p.size.hash(&mut key);
    p.offsets.hash(&mut key);
    job.floor.get("seed").hash(&mut key);
    for e in &p.b.entities {
        (e.pos, e.d, &e.name, &e.recipe, &e.attrs).hash(&mut key);
    }
    p.b.reserved.hash(&mut key);
    p.b.ports.hash(&mut key);
    p.b.hands.hash(&mut key);
    p.b.faces.hash(&mut key);
    p.b.openings.hash(&mut key);
    p.b.wires.hash(&mut key);
    p.b.terminals.hash(&mut key);
    for l in &p.links {
        for end in [l.from, l.to] {
            (end.p, end.d, end.arrivals).hash(&mut key);
        }
        (&l.item, l.rate.to_bits()).hash(&mut key);
    }
    key.finish()
}

fn preview(
    job: &Job,
    plant: &mut Plant<'_>,
    graph: &Graph,
    trial: usize,
    seen: &mut BTreeSet<u64>,
) -> Answer<Option<(Rank, Value)>> {
    let (g, p, _) = mount(job, plant, graph.clone(), trial, true)?;
    if !seen.insert(routing_key(job, &p)) {
        return Ok(None);
    }
    let probe = crate::towers::project(job, &plant.net.factory, trial, &g, &p)?;
    let area = i64::from(p.size.0) * i64::from(p.size.1);
    let gaps = crate::report::hull::equipment_gaps(&p.b, P::default(), p.size, &probe.cover.pads);
    let mut physical = json!({});
    crate::report::physical::transport(&p.b, &mut physical);
    let routes = probe.routes.belts.iter().map(|r| r[0]).sum::<usize>() + probe.routes.pipe_tiles;
    let length = routes as i64 + physical["routing_tiles"].as_i64().unwrap_or_default();
    let mut filled = vec![false; p.size.area() as usize];
    let mut towers = probe.cover.pads.iter().copied().collect::<BTreeSet<_>>();
    towers.extend(
        p.b.entities
            .iter()
            .filter(|e| e.name == BEACON)
            .map(|e| e.pos),
    );
    for q in
        p.b.occ
            .keys()
            .chain(&probe.routes.occupied)
            .copied()
            .chain(probe.cover.pads.iter().flat_map(|&a| square(a, 3)))
            .filter(|q| q.inside(p.size))
    {
        filled[q.index(p.size.0)] = true;
    }
    let clear =
        crate::report::physical::free_squares(p.size, |q| filled[q.index(p.size.0)])[1].0 as i64;
    let isolated = towers
        .iter()
        .filter(|&&p| {
            [N, E, S, W]
                .into_iter()
                .all(|d| !towers.contains(&p.step(d, 3)))
        })
        .count() as i64;
    let conflict = probe.routes.hot.len() as i64;
    let lost = probe.lost.len() as i64;
    let deficit = (1. - probe.initial.min(probe.cover.minimum)).max(0.);
    let overflow = (p.size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0)
        + ((p.size.0 - 2) - job.max_depth.unwrap_or(i32::MAX)).max(0);
    // A contested beacon footprint displaces at least a 3x3 square. About
    // one row of new routing is at risk on either side of a lost contact.
    let pitch = (area as f64).sqrt().ceil() as i64;
    // A local loss of the only pad of a small consumer may collapse the
    // minimum rate. Price the number of affected pads separately from the
    // weakest rate, since the final router can reclaim individual tiles.
    let exposed = (area as f64 * deficit.min(0.25)).ceil() as i64;
    let risk = exposed + pitch * (conflict * 2 + lost * 4) + 9 * lost * lost;
    let key = (
        probe.initial + EPS < 1.,
        area + gaps + length + risk + clear + isolated * 9 + i64::from(overflow) * pitch * 2,
        overflow,
        length,
    );
    if job.first_route.is_some() {
        crate::progress::stage(&format!(
            "试排 {}×{} 格 · {} 处线路冲突 · {} 个塔位需调整",
            p.size.0 - 2, p.size.1, conflict, lost
        ));
    }
    Ok(Some((
        key,
        json!({"size":[p.size.0,p.size.1],"wiring":length,"gaps":gaps,"hot":conflict,
        "lost":lost,"open_area_3":clear,"detached_beacons":isolated,"initial":probe.initial,"available":probe.cover.minimum}),
    )))
}

// Mixed-radix axes give each graph decision its own digit. Interlacing
// digits distributes both faces and different sharing policies early in
// the search without excluding combinations in subsequent rounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Family {
    variant: usize,
    share: bool,
    individual: bool,
    dense: bool,
    mixed: bool,
    direct: bool,
    bank: bool,
    regular: bool,
    reserve: usize,
}

fn sample_axis(k: usize, base: usize, levels: usize) -> usize {
    let mut index = k;
    let mut value = 0.;
    let mut unit = 1.;
    while index > 0 {
        unit /= base as f64;
        value += (index % base) as f64 * unit;
        index /= base;
    }
    (value * levels as f64) as usize
}

impl Family {
    fn at(k: usize) -> Self {
        // Each bit is independently recoverable. Row orientation and
        // inlet phase cycle through the full period of the row builders.
        let b = k % 128;
        let bits = b ^ (b << 1) ^ (b << 3);
        Self {
            variant: ((k % 8) * 3 + (k / 8) % 3 + k / 128) % 24,
            share: bits & 1 != 0,
            individual: bits & 2 == 0,
            dense: bits & 4 != 0,
            mixed: bits & 8 == 0,
            regular: bits & 16 != 0,
            direct: bits & 32 != 0,
            bank: bits & 64 == 0,
            reserve: (k + k / 128 / 24) % 4,
        }
    }
}

/// Project the number of disjoint 3x3 pads on one exposed machine face.
/// Opposite faces can add another strip, subject to the routing footprint.
pub(crate) fn shared_face_budget(job: &Job, plan: &Plan, paired: bool) -> usize {
    face_budget(job, plan, if paired { 2 } else { 3 })
}

fn face_budget(job: &Job, plan: &Plan, slot: usize) -> usize {
    let nominal = job.towers;
    let mut sides = plan
        .processes
        .iter()
        .filter(|p| p.beacons && p.machine != "recycler")
        .map(|p| data().machines[&p.machine].size)
        .collect::<Vec<_>>();
    sides.sort_unstable();
    let Some(&typical) = sides.get(sides.len() / 2) else {
        return nominal;
    };
    let line = usize::try_from((typical + 8) / 3)
        .unwrap_or(nominal)
        .min(nominal);
    let upper = (2 * line).min(nominal);
    [
        line,
        upper,
        (line + upper).div_ceil(2),
        (line + 1).min(nominal),
    ][slot]
}

fn family(job: &Job, plan: &Plan, k: usize) -> Job {
    let mut cfg = job.clone();
    let f = Family::at(k);
    cfg.allocation
        .entry("arrival_limit".into())
        .or_insert(json!(usize::from(k % 13 == 12)));
    // Select the domain for both the occupancy probe and the committed
    // negotiation. Explicit terminal settings always take precedence.
    if k % 2 == 0 {
        for (name, active) in [
            ("source_turns", sample_axis(k * 3, 7, 2) == 0),
            ("inventory_contacts", sample_axis(k * 5, 11, 2) == 1),
            ("swap_lanes", sample_axis(k * 7, 13, 2) == 0),
        ] {
            if active {
                cfg.allocation.entry(name.into()).or_insert(json!(true));
            }
        }
    }
    if !f.bank && k % 3 == 1 {
        cfg.design.insert("single_bank".into(), json!(true));
    }
    if f.regular {
        cfg.allocation
            .entry("regular".into())
            .or_insert(json!(true));
    }
    let d = &mut cfg.design;
    let sink = plan
        .nodes
        .iter()
        .find(|n| n.role == "sink" && n.details.get("cargo").is_some());
    if let Some(n) = sink {
        let boost = n.details["planned_beacons"].as_u64().unwrap_or_default();
        d.insert("device_towers".into(), json!(boost));
        d.insert("sink_population".into(), json!(n.count));
        d.insert("sink_contacts".into(), json!(f.direct));
        d.insert("shared_bank".into(), json!(f.bank));
        d.insert("align_receivers".into(), json!(true));
        d.insert("variable_pitch".into(), json!(true));
        d.insert("buffers".into(), json!(false));
        d.insert("share_suppliers".into(), json!(f.share));
        d.insert("individual".into(), json!(f.individual));
    }
    d.insert("towers".into(), json!(face_budget(job, plan, f.reserve)));
    let taps = match sample_axis(k * 2, 5, 4) {
        0 => 2,
        1 => plan.processes.len().clamp(3, 64),
        2 => 1,
        _ => 2,
    };
    d.insert("bus_rows".into(), json!(taps));
    d.insert(
        "contiguous_rows".into(),
        json!(taps > 1 && sample_axis(k * 3, 7, 2) == 1),
    );
    d.insert("shared".into(), json!(true));
    d.insert("dense".into(), json!(f.dense));
    if let Some(raw) = plan.inputs_s.keys().find(|k| !data().is_fluid(k)) {
        d.insert("lane".into(), json!(data().belt_rate(raw) / 2.));
    }
    let floor = &mut cfg.floor;
    if f.mixed {
        floor.insert("recovery_sort".into(), json!("mixed"));
    }
    floor.insert("variant".into(), json!(f.variant));
    floor.insert("recovery_storage".into(), json!("silo"));
    floor.insert("recovery_capacity".into(), json!("continuous"));
    floor.insert("recovery_supply".into(), json!("joint"));
    floor.insert("recovery_contacts".into(), json!("hybrid"));
    floor.insert("recovery_links".into(), json!("cascade"));
    floor.insert("recovery_lateral".into(), json!(true));
    floor.insert("recovery_pack".into(), json!(true));
    floor.insert("nest_stations".into(), json!(sample_axis(k * 23, 47, 4)));
    floor.insert("free_drains".into(), json!(sample_axis(k * 4, 11, 5) == 4));
    floor.insert(
        "dedicated_draws".into(),
        json!(sample_axis(k * 5, 13, 2) == 0),
    );
    floor.insert(
        "redundant_feeds".into(),
        json!(sample_axis(k * 7, 17, 2) == 0),
    );
    cfg
}
/// Compare joint and independent service with the same inbound port
/// ownership. Alternating the end of a supply row while keeping its
/// neighbours fixed isolates the cost of cross-row transfers.
fn service(job: &Job, plan: &Plan, round: usize, arm: usize) -> Job {
    let base = round.wrapping_mul(2).wrapping_add(arm);
    let mut cfg = family(job, plan, base);
    cfg.allocation = job.allocation.clone();
    cfg.allocation
        .entry("arrival_limit".into())
        .or_insert(json!(0));
    let d = &mut cfg.design;
    let share = arm % 2 == 0;
    if d.contains_key("sink_population") {
        d.insert("individual".into(), json!(!share));
        d.insert("share_suppliers".into(), json!(share));
        d.insert("sink_contacts".into(), json!(false));
        let opposite = arm % 3 != 2;
        d.insert("shared_bank".into(), json!(opposite));
        d.insert("single_bank".into(), json!(!opposite && round % 2 == 0));
    }
    d.insert(
        "towers".into(),
        json!(face_budget(job, plan, if share { 2 } else { 3 })),
    );
    d.insert("dense".into(), json!(false));
    d.insert("bus_rows".into(), json!(2));
    d.insert("contiguous_rows".into(), json!(false));
    let f = &mut cfg.floor;
    // Feeding phase cycles every three trials, hand mirroring every two.
    // Use both parities with counterflow before advancing the phase.
    f.insert(
        "variant".into(),
        json!((6 * (round % 4 + 1) + round / 4 + arm / 2) % 24),
    );
    for key in ["free_drains", "dedicated_draws", "redundant_feeds"] {
        f.insert(key.into(), json!(false));
    }
    f.insert(
        "nest_stations".into(),
        json!(!d.get("shared_bank").is_some_and(|v| v == true)),
    );
    f.remove("recovery_sort");
    cfg
}

fn pitch(g: &Graph) -> i32 {
    let mut heights = g
        .blocks
        .iter()
        .map(|b| b.cell.size.1)
        .filter(|&y| y > 2)
        .collect::<Vec<_>>();
    heights.sort_unstable();
    heights.get(heights.len() / 2).copied().unwrap_or(3)
}

fn dimensions(g: &Graph, plant: &Plant<'_>, cfg: &Job) -> (i32, i32) {
    let pitch = pitch(g);
    let (lo, hi) = plant.rack.board.bounds();
    let height = cfg.max_interface.unwrap_or_else(|| {
        if cfg.floor.get("balance_stations").is_some_and(|v| v == true) {
            return (hi.1 - lo.1 + 2).max(pitch + 2);
        }
        let area = g.blocks.iter().map(|b| b.cell.size.area()).sum::<i32>();
        ((area + plant.rack.width * (hi.1 - lo.1)) as f64)
            .sqrt()
            .ceil() as i32
    });
    (height, pitch)
}

fn floor(job: &mut Job, height: i32, pitch: i32, k: usize) {
    let index = k + 1;
    let delta = [0, 0, -1, 1][sample_axis(index, 5, 4)];
    let gap = 1 + sample_axis(index, 2, 3);
    let aisle = 2 + sample_axis(index, 3, 3);
    let rows = ((height - 2) / (pitch + 3) + delta).max(1);
    let mut seed = job.seed.wrapping_add(index as u32);
    seed = seed.wrapping_mul(0x9e3779b9);
    seed ^= seed >> 16;
    let f = &mut job.floor;
    f.insert("rows".into(), json!(rows));
    f.insert(
        "border".into(),
        json!(1 + usize::from(sample_axis(index, 7, 4) == 3)),
    );
    f.insert("gap".into(), json!(gap));
    f.insert("aisle".into(), json!(aisle));
    f.insert("seed".into(), json!(seed & 0x7fffffff));
    f.insert(
        "feed_ends".into(),
        json!(sample_axis(index * 17, 41, 4) != 2),
    );
    f.insert("align".into(), json!(sample_axis(index, 11, 2) == 0));
    f.insert("align_rows".into(), json!(sample_axis(index, 13, 4) != 2));
    f.insert("flow_rows".into(), json!(sample_axis(index, 17, 5) != 3));
    f.insert("squeeze".into(), json!(true));
    f.insert("stitch".into(), json!(true));
    f.insert("contour".into(), json!(sample_axis(index, 19, 4) != 1));
    if sample_axis(index * 19, 43, 5) == 4 {
        f.insert("balanced_inputs".into(), json!(true));
    }
    f.insert(
        "spatial_inputs".into(),
        json!(sample_axis(index, 23, 5) == 4),
    );
    f.insert(
        "recovery_share".into(),
        json!(sample_axis(index * 11, 29, 2) == 0),
    );
    f.insert(
        "beacon_bands".into(),
        json!(sample_axis(index * 13, 31, 2) == 1),
    );
}

fn adjacent(base: &Job, phase: usize) -> Vec<Job> {
    let mut edits = Vec::new();
    for key in [
        "beacon_bands",
        "sort_ports",
        "nest_inputs",
        "feed_ends",
        "recovery_share",
        "align_rows",
        "align",
        "flow_rows",
        "contour",
        "route_feedback",
        "balanced_inputs",
        "spatial_inputs",
    ] {
        let mut v = base.clone();
        let active = base
            .floor
            .get(key)
            .map_or(key == "feed_ends", |v| v == true);
        v.floor.insert(key.into(), json!(!active));
        edits.push(v);
    }
    for n in 1..=3 {
        if base.floor.get("pack_columns").is_none_or(|v| v != n) {
            let mut v = base.clone();
            v.floor.insert("pack_columns".into(), json!(n));
            edits.push(v);
        }
    }
    for value in ["nearest", "longest"] {
        let mut edit = base.clone();
        if base.floor.get("output_ends").is_some_and(|v| v == value) {
            edit.floor.remove("output_ends");
        } else {
            edit.floor.insert("output_ends".into(), json!(value));
        }
        edits.push(edit);
    }
    for key in ["rows", "gap", "aisle", "border"] {
        if let Some(n) = base.floor.get(key).and_then(Value::as_i64) {
            for m in [n - 1, n + 1] {
                if m < 1 || (m > n && key == "border") {
                    continue;
                }
                let mut v = base.clone();
                v.floor.insert(key.into(), json!(m));
                edits.push(v);
            }
        }
    }
    if let Some(cut) = base.floor.get("repack_pads").and_then(Value::as_u64) {
        for level in 1..=3 {
            for (key, value) in [
                ("repack_span", level),
                ("repack_pads", (cut + level).min(16)),
                ("repack_choice", ((phase as u64) + level) % 16),
            ] {
                if base.floor.get(key).is_some_and(|v| v == value) {
                    continue;
                }
                let mut edit = base.clone();
                edit.floor.insert(key.into(), json!(value));
                edits.push(edit);
            }
        }
    }
    if !edits.is_empty() {
        let n = edits.len();
        edits.rotate_left(phase.wrapping_mul(7) % n);
    }
    edits
}

/// The geometric bound needs no negotiated paths. Keep the full board
/// only while calculating the bound, then reconstruct the finalists from
/// their floor decisions. This also bounds peak memory on wasm32.
fn geometry(job: &Job, plant: &mut Plant<'_>, graph: &Graph, trial: usize) -> Answer<(Rank, P)> {
    let (g, p, _) = mount(job, plant, graph.clone(), trial, true)?;
    let level = crate::towers::coverage(job, &plant.net.factory, trial, &g, &p);
    let area = i64::from(p.size.0) * i64::from(p.size.1);
    let overflow = (p.size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0)
        + (p.size.0 - 2 - job.max_depth.unwrap_or(i32::MAX)).max(0);
    let length = p
        .links
        .iter()
        .map(|l| i64::from(l.from.p.distance(l.to.p)))
        .sum::<i64>();
    let deficit = (1. - level.minimum).max(0.);
    let miss = (area as f64 * deficit * 2.).ceil() as i64;
    let penalty = i64::from(overflow) * (area as f64).sqrt().ceil() as i64;
    let gaps = crate::report::hull::equipment_gaps(&p.b, P::default(), p.size, &level.pads);
    Ok((
        (
            deficit > EPS,
            area + length + gaps + miss + penalty,
            overflow,
            length,
        ),
        p.size,
    ))
}
/// Repack the dominant strip height against its lower depth quartile.
/// A tight requested edge may change the order of entire production rows
/// before the router or the column cut can reclaim any clearance.
fn working_edge(sizes: impl Iterator<Item = P>) -> Option<i32> {
    let mut groups = std::collections::BTreeMap::<i32, Vec<i32>>::new();
    for P(x, y) in sizes {
        if x > 2 {
            groups.entry(y).or_default().push(x - 2);
        }
    }
    let mut depths = groups.into_values().max_by_key(|v| v.len())?;
    if depths.len() < 4 {
        return None;
    }
    depths.sort_unstable();
    Some(depths[depths.len() / 4])
}

/// The ingress solver can recover columns independently of production
/// placement. Retain the natural aisle cut under a tighter outer boundary.
fn reductions(aisle: i32, requested: i32) -> BTreeSet<(i32, i32)> {
    let step = aisle.clamp(1, 16);
    let pressure = requested.max(step).min(16);
    let mut choices = BTreeSet::from([(step, 0), (pressure, 0), ((pressure - 1).max(1), 0)]);
    if pressure > step {
        // A broad reflow lets the next band of producers move with the edge.
        choices.insert((pressure, 2));
    }
    choices
}

fn spread(mut options: Vec<(Rank, P, Job)>, keep: usize) -> Vec<Job> {
    options.sort_by_key(|a| a.0);
    let mut sizes = BTreeSet::new();
    let mut ordered = Vec::new();
    let mut deferred = Vec::new();
    for (_, size, offer) in options {
        if sizes.insert(size) || ordered.len() < keep.div_ceil(2) {
            ordered.push(offer);
        } else {
            deferred.push(offer);
        }
    }
    ordered.into_iter().chain(deferred).take(keep).collect()
}

impl Screen {
    fn reject(&mut self, s: String) {
        let key = s.split(" P(").next().unwrap_or(&s).to_string();
        *self.errors.entry(key).or_default() += 1;
    }
    fn sample(&mut self, basis: &Job, plan: &Plan, k: usize, n: usize) -> Answer<()> {
        let cfg = family(basis, plan, k);
        self.visit(cfg, plan, k, n, false)
    }
    fn visit(&mut self, cfg: Job, plan: &Plan, k: usize, n: usize, refine: bool) -> Answer<()> {
        self.evaluate(cfg, plan, k, n, refine, false)
    }
    fn evaluate(
        &mut self,
        mut cfg: Job,
        plan: &Plan,
        k: usize,
        n: usize,
        refine: bool,
        service: bool,
    ) -> Answer<()> {
        cfg.floor.remove("resolved");
        let variant = cfg.floor["variant"].as_u64().unwrap_or(0) as usize;
        let (local, graph, mut plant) = assembly(&cfg, plan, variant, false)?;
        let (height, pitch) = dimensions(&graph, &plant, &cfg);
        let (lo, hi) = plant.rack.board.bounds();
        let station = (hi - lo).1 + 2;
        let begin = self.rows.len();
        let feed = plant.feed_state();
        let mut seen = BTreeSet::new();
        if refine {
            if let Ok((_, p, _)) = mount(&local, &mut plant, graph.clone(), variant, true) {
                seen.insert(routing_key(&local, &p));
            }
        }
        let mut candidates = Vec::new();
        if refine {
            for edit in adjacent(&cfg, k).into_iter().take(n) {
                candidates.push(edit);
            }
        } else {
            let span = if service { n * 3 } else { n * 2 };
            // A shared feed serving multiple recycler rows adds crossovers
            // at the station boundary. Reserve space in the adjoining band.
            let branches = if service && plant.rack.shared && cfg.first_route.is_some() {
                (plant.rack.slots.len() as i32 - plant.inlets).max(0)
            } else {
                0
            };
            let margin = i32::from(branches > 0);
            for i in 0..span {
                let mut offer = cfg.clone();
                let index = k.wrapping_mul(span) + i;
                let band = match sample_axis((index + 1) * 17, 37, 4) {
                    0 => station,
                    1 => height.max(station).min(station + pitch),
                    _ => height,
                };
                floor(&mut offer, band, pitch, index);
                if service {
                    let f = &mut offer.floor;
                    let gutter = 3;
                    let aisle = if i < n {
                        gutter + (i % 2) as i32
                    } else {
                        2 + sample_axis(index + 1, 7, 3) as i32
                    };
                    f.insert("feed_ends".into(), json!(i % 3 != 1));
                    f.insert("sort_ports".into(), json!(i % 3 == 2));
                    let rows = ((band - 2) / (pitch + gutter)).max(1);
                    f.insert("rows".into(), json!(rows));
                    f.insert(
                        "gap".into(),
                        json!(if i < n {
                            gutter
                        } else {
                            1 + sample_axis(index + 1, 5, 3) as i32
                        }),
                    );
                    f.insert("aisle".into(), json!(aisle + margin));
                    for key in ["contour", "align_rows", "flow_rows"] {
                        f.insert(key.into(), json!(true));
                    }
                    if i < n * 2 {
                        f.insert("border".into(), json!(1 + margin));
                    }
                    f.insert("balanced_inputs".into(), json!(false));
                    f.insert("spatial_inputs".into(), json!(false));
                }
                candidates.push(offer);
            }
            let mut options = Vec::new();
            let count = candidates.len();
            for (i, offer) in candidates.drain(..).enumerate() {
                if self.opening {
                    crate::progress::batch("估算回收与生产区占地", i + 1, count);
                }
                let mut proposal = local.clone();
                proposal.floor.clone_from(&offer.floor);
                plant.reset_feed(&feed);
                self.geometries += 1;
                match geometry(&proposal, &mut plant, &graph, variant) {
                    Ok((score, size)) => options.push((score, size, offer)),
                    Err(reason) => self.reject(reason),
                }
            }
            // Before spending time on routes, let the opening search try a
            // looser envelope if every sampled geometry exceeds this one.
            if cfg.first_route == Some(crate::plan::RouteBounds::Requested)
                && cfg.best_effort && (cfg.max_depth.is_some() || cfg.max_interface.is_some())
                && options.iter().all(|(rank, _, _)| rank.2 > 0)
            {
                return Ok(());
            }
            if self.opening {
                if let Some(edge) =
                    working_edge(options.iter().map(|v| v.1)).filter(|v| Some(*v) != cfg.max_depth)
                {
                    let mut alternate = Vec::new();
                    let adjustable = options
                        .iter()
                        .filter(|v| v.2.floor["beacon_bands"] == true)
                        .collect::<Vec<_>>();
                    let count = adjustable.len();
                    for (i, (_, _, basis)) in adjustable.into_iter().enumerate() {
                        crate::progress::batch("调整边缘生产排", i + 1, count);
                        let mut offer = basis.clone();
                        offer.floor.insert("packing_depth".into(), json!(edge));
                        let mut proposal = local.clone();
                        proposal.floor.clone_from(&offer.floor);
                        plant.reset_feed(&feed);
                        self.geometries += 1;
                        match geometry(&proposal, &mut plant, &graph, variant) {
                            Ok((rank, size)) => alternate.push((rank, size, offer)),
                            Err(reason) => self.reject(reason),
                        }
                    }
                    // Equal placements must not displace a different routing
                    // problem from the geometric shortlist.
                    for row in alternate {
                        if !options.iter().any(|r| {
                            r.0 == row.0 && r.1 == row.1 && r.2.floor["seed"] == row.2.floor["seed"]
                        }) {
                            options.push(row);
                        }
                    }
                }
            }
            let keep = if self.opening {
                n + 1
            } else if service {
                n.min(8)
            } else {
                n.div_ceil(2)
            };
            candidates = spread(options, keep);
            // Respect the original ordering of route variants at equal size.
            // Two mounts with the same footprint can expose different pins.
            if self.opening && cfg.first_route.is_some() {
                candidates.truncate(keep.isqrt().max(2) + 1);
            }
        }
        let mut probe = |screen: &mut Screen, offer: Job| {
            let mut proposal = local.clone();
            proposal.floor.clone_from(&offer.floor);
            plant.reset_feed(&feed);
            screen.tried += 1;
            match preview(&proposal, &mut plant, &graph, variant, &mut seen) {
                Ok(Some((key, stats))) => screen.rows.push((key, offer, stats)),
                Ok(None) => screen.equivalent += 1,
                Err(reason) => screen.reject(reason),
            }
        };
        let count = candidates.len();
        for (i, offer) in candidates.into_iter().enumerate() {
            if self.opening {
                crate::progress::batch("试排走线与塔位", i + 1, count);
            }
            probe(self, offer);
            // The opening only needs one complete route and a surviving
            // allocation of beacon pads. Other trials price the whole pool.
            if cfg.first_route.is_some() && self.rows[begin..].last().is_some_and(|(rank, _, stats)|
                !rank.0 && stats["hot"] == 0 && stats["available"].as_f64().is_some_and(|q| q + EPS >= 1.))
            {
                break;
            }
        }
        let pool = &self.rows[begin..];
        let tight = pool.iter().min_by_key(|v| v.0);
        self.families.push(
            json!({"variant":variant,"refined":refine,"service_rows":service,"service":cfg.design["towers"],"trunks":cfg.design["bus_rows"],
            "joined":cfg.design["contiguous_rows"],"free_drains":cfg.floor["free_drains"],
            "eligible":pool.len(),"best":tight.map(|v|&v.2)}),
        );
        let ready = self.rows[begin..]
            .iter()
            .filter(|(_, _, s)| s["initial"].as_f64().is_some_and(|v| v + EPS >= 1.))
            .min_by_key(|v| v.0)
            .map(|v| {
                (
                    v.1.clone(),
                    v.2["size"][0].as_i64().unwrap_or_default() as i32 - 2,
                )
            });
        if let Some((job, width)) = ready.filter(|_| !refine) {
            if job.first_route.is_some() {
                let mut matched = job;
                matched.floor.insert("sort_ports".into(), json!(true));
                probe(self, matched);
                return Ok(());
            }
            if self.opening {
                crate::progress::batch("比较接入位置", 1, 2);
            }
            let mut nested = job.clone();
            nested.floor.insert("nest_inputs".into(), json!(true));
            probe(self, nested);
            if self.opening {
                crate::progress::batch("比较接入位置", 2, 2);
            }
            let mut matched = job.clone();
            matched.floor.insert("sort_ports".into(), json!(true));
            probe(self, matched);
            for spacing in [1, 2] {
                let mut next = job.clone();
                next.floor.insert("pack_columns".into(), json!(spacing));
                probe(self, next);
            }
            if self.opening {
                let aisle = ["gap", "aisle"]
                    .iter()
                    .filter_map(|&k| job.floor.get(k).and_then(Value::as_i64))
                    .max()
                    .unwrap_or(1) as i32;
                let requested = job.max_depth.map_or(0, |depth| (width - depth).max(0));
                // Even an unconstrained floor can recover the width of a
                // service aisle by changing the contact face of its rows.
                if requested > 0 || job.effort != Some(crate::plan::Effort::First) {
                    let shifts = reductions(aisle, requested);
                    let poses = n.div_ceil(3).min(5);
                    let mut iteration = 0;
                    for &(cut, reach) in &shifts {
                        for choice in 0..poses {
                            iteration += 1;
                            crate::progress::batch(
                                "联动调整行距与接料端",
                                iteration,
                                poses * shifts.len(),
                            );
                            let mut next = job.clone();
                            next.floor.insert("pack_columns".into(), json!(1));
                            next.floor.insert("repack_pads".into(), json!(cut));
                            next.floor.insert("repack_choice".into(), json!(choice));
                            if reach > 0 {
                                next.floor.insert("repack_span".into(), json!(reach));
                            }
                            probe(self, next);
                        }
                    }
                }
                crate::progress::batch("比较出料端", 1, 1);
                for mode in ["nearest", "longest"] {
                    let mut next = job.clone();
                    next.floor.insert("output_ends".into(), json!(mode));
                    probe(self, next.clone());
                    next.floor.insert("pack_columns".into(), json!(2));
                    probe(self, next);
                }
            }
        }
        let repair = self.rows[begin..]
            .iter()
            .filter(|(_, _, stats)| stats["hot"] != 0 || stats["lost"] != 0)
            .min_by_key(|v| v.0)
            .map(|v| v.1.clone());
        if let Some(mut offer) =
            repair.filter(|o| o.floor.get("route_feedback").is_none_or(|v| v != true))
        {
            offer.floor.insert("route_feedback".into(), json!(true));
            probe(self, offer);
        }
        Ok(())
    }
    fn shortlist(mut self, count: usize) -> (Vec<Job>, Value) {
        // A reduced boundary changes several correlated pad choices.
        // Provisional routing conflicts are poor evidence for discarding a
        // whole boundary before negotiation. Compare its poses together.
        let opening = self.opening;
        let family = |job: &Job| {
            if !opening {
                0
            } else if job.floor.contains_key("repack_pads") {
                1
            } else if job.floor.contains_key("output_ends") {
                2
            } else {
                0
            }
        };
        self.rows.sort_by_key(|(rank, job, stats)| {
            let band = family(job);
            let integer = |v: &Value| v.as_i64().unwrap_or_default();
            let compact = if band == 1 {
                // A lost pad removes a 3x3 site. Prefer a tight equipment
                // hull over a short-lived conflict in an unnegotiated path.
                (
                    rank.2,
                    integer(&stats["size"][0]),
                    integer(&stats["gaps"]) + 9 * integer(&stats["lost"]),
                )
            } else {
                (0, 0, 0)
            };
            (band, rank.0, compact, *rank)
        });
        if opening {
            let first = self.rows.partition_point(|(_, job, _)| family(job) == 0);
            let last = self.rows.partition_point(|(_, job, _)| family(job) <= 1);
            // Retain a quick feasible baseline before negotiating reductions.
            if first > 1 && first < last {
                self.rows[1..last].rotate_left(first - 1);
            }
        }
        let reached = self.rows.len();
        let mut out = Vec::new();
        let mut reports = Vec::new();
        let mut seen = BTreeSet::new();
        let mut quotas = [count, count];
        for (rank, job, stats) in self.rows {
            if job.first_route.is_some() && rank.0 { continue; }
            let band = family(&job);
            if band != 1 {
                let left = &mut quotas[band / 2];
                if *left == 0 {
                    continue;
                }
                let signature = (stats["size"].to_string(), rank.3, stats["hot"].as_u64());
                if !seen.insert(signature) {
                    continue;
                }
                *left -= 1;
            }
            let mut info = stats;
            for (field, key) in [
                ("transfer_rows", "bus_rows"),
                ("contiguous", "contiguous_rows"),
                ("coverage", "towers"),
            ] {
                info[field] = job.design.get(key).cloned().unwrap_or_default();
            }
            for (field, key) in [
                ("drains", "free_drains"),
                ("variant", "variant"),
                ("pack_columns", "pack_columns"),
                ("sorted", "sort_ports"),
                ("output_ends", "output_ends"),
                ("repack_choice", "repack_choice"),
                ("repack_pads", "repack_pads"),
                ("repack_span", "repack_span"),
                ("packing_depth", "packing_depth"),
                ("paired", "beacon_bands"),
            ] {
                info[field] = job.floor.get(key).cloned().unwrap_or_default();
            }
            info["feedback"] = json!(job.floor.get("route_feedback").is_some_and(|v| v == true));
            reports.push(info);
            out.push(job);
        }
        let mut errors = self.errors.into_iter().collect::<Vec<_>>();
        errors.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        errors.truncate(4);
        (
            out,
            json!({"geometries":self.geometries,"evaluated":self.tried,"duplicates":self.equivalent,"routable":reached,"families":self.families,"candidates":reports,"rejected":errors}),
        )
    }
}

pub(crate) fn candidates(
    job: &Job,
    plan: &Plan,
    round: usize,
    parent: Option<&Job>,
    opening: bool,
) -> (Vec<Job>, Value) {
    if !job.recycle_overflow
        || !job.beacons
        || !job.inserters.contains(STACK)
        || !job.inserters.contains(BULK)
        || !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.layout_search.is_empty()
        || job.joint_search_steps == Some(0)
        || !job
            .rules()
            .allowed(crate::contacts::warehouse::SILO, &plan.surface)
    {
        return Default::default();
    }
    let mut screen = Screen {
        opening,
        ..Screen::default()
    };
    let steps = job.joint_search_steps.unwrap_or(3).clamp(1, 6);
    let cfg = job.for_surface(&plan.surface);
    let result = cfg.inserters.scope(|| {
        cfg.quality.build(cfg.modules, || {
            crate::inserters::dispatch(&cfg, plan, || {
                if super::super::production::unstacked() {
                    return Ok(());
                }
                // A shared group needs room for the service strip as well as
                // the long supply runs. Price one complete face with one
                // extra contact before competing for a second strip.
                let outside = face_budget(&cfg, plan, 3);
                if opening {
                    let mut profile = service(&cfg, plan, round, 0);
                    profile.design.insert("towers".into(), json!(outside));
                    profile.floor.insert("station_slack".into(), json!(3));
                    if cfg.max_interface.is_none() && cfg.max_depth.is_none() {
                        profile.floor.insert("balance_stations".into(), json!(true));
                    }
                    crate::progress::batch("组合共享供料与装货行", 1, 1);
                    return screen.evaluate(profile, plan, round, steps * 3 + 2, false, true);
                }
                let graphs = steps * 2;
                let stable = steps.min(3);
                let count = graphs + stable + usize::from(parent.is_some());
                if let Some(job) = parent {
                    crate::progress::batch("调整已接通的回收布局", 1, count);
                    if let Err(reason) = screen.visit(
                        job.for_surface(&plan.surface).into_owned(),
                        plan,
                        round,
                        steps * 4 + 2,
                        true,
                    ) {
                        screen.reject(reason);
                    }
                }
                for i in 0..stable {
                    if i == 0 && round == 0 && outside == face_budget(&cfg, plan, 2) {
                        continue;
                    }
                    crate::progress::batch(
                        "比较生产与接收行分组",
                        i + 1 + usize::from(parent.is_some()),
                        count,
                    );
                    let profile = service(&cfg, plan, round, i);
                    let k = round.wrapping_mul(stable) + i;
                    if let Err(reason) =
                        screen.evaluate(profile, plan, k, steps * 3 + 2, false, true)
                    {
                        screen.reject(reason);
                    }
                }
                for index in 0..graphs {
                    let k = round.wrapping_mul(graphs).wrapping_add(index);
                    crate::progress::batch(
                        "筛选回收与生产区排布",
                        index + 1 + stable + usize::from(parent.is_some()),
                        count,
                    );
                    if let Err(reason) = screen.sample(&cfg, plan, k, steps * 2 + 2) {
                        screen.reject(reason);
                    }
                }
                Ok(())
            })
        })
    });
    if let Err(reason) = result {
        screen.reject(reason);
    }
    screen.shortlist(if opening { steps.max(2) } else { steps * 4 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_recycling_yields_can_require_more_stations_than_raw_belt_banks() {
        let mut config: Value = serde_json::from_str(include_str!(
            "../../../examples/fulgora-orbit.json"
        )).unwrap();
        config["levels"]["scrap-recycling"] = json!(30);
        let job = Job::parse(&config.to_string()).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters.scope(|| job.quality.build(job.modules, || {
            crate::inserters::dispatch(&job, &plan, || {
                let mut profile = service(&job, &plan, 0, 0);
                profile.design.insert("towers".into(), json!(face_budget(&job, &plan, 3)));
                let trial = profile.floor["variant"].as_u64().unwrap() as usize;
                let (_, _, plant) = assembly(&profile, &plan, trial, false)?;
                let minimum = (plant.inlets + plant.rows - 1) / plant.rows;
                assert_eq!(plant.inlets, plant.net.input_belts());
                assert!(plant.rack.slots.len() as i32 > minimum * plant.rows);
                let banks = plant.rack.slots.len() / plant.rows as usize;
                let restart = plant.net.restart_inputs();
                assert!(!restart.is_empty());
                for item in restart {
                    assert_eq!(plant.rack.ports[&item].len(), banks, "{item}");
                }
                Ok(())
            })
        })).unwrap();
    }

    #[test]
    fn additional_pressure_does_not_exclude_recoverable_aisles() {
        assert_eq!(reductions(3, 0), BTreeSet::from([(2, 0), (3, 0)]));
        for requested in 4..25 {
            let cuts = reductions(3, requested);
            assert!(cuts.contains(&(3, 0)));
            assert!(cuts.contains(&(requested.min(16), 2)));
        }
    }

    #[test]
    fn contact_changes_survive_equal_preview_counts() {
        let mut screen = Screen {
            opening: true,
            ..Screen::default()
        };
        let mut cfg = Job::parse(r#"{"per_min":{"iron-plate":1}}"#).unwrap();
        let stats = json!({"size":[20, 10], "hot":3});
        let rank = (false, 120, 0, 42);
        screen.rows.push((rank, cfg.clone(), stats.clone()));
        cfg.floor.insert("output_ends".into(), json!("nearest"));
        screen
            .rows
            .push(((false, 80, 0, 39), cfg.clone(), stats.clone()));
        cfg.floor.remove("output_ends");
        cfg.floor.insert("repack_pads".into(), json!(2));
        for i in 0..3 {
            cfg.floor.insert("repack_choice".into(), json!(i));
            screen.rows.push((rank, cfg.clone(), stats.clone()));
        }
        let (kept, _) = screen.shortlist(1);
        assert_eq!(kept.len(), 5);
        assert!(!kept[0].floor.contains_key("repack_pads"));
        assert_eq!(kept[3].floor["repack_choice"], 2);
        assert!(kept[4].floor.contains_key("output_ends"));
    }

    #[test]
    fn working_edge_counts_only_comparable_strips() {
        let population = [
            P(62, 22),
            P(80, 22),
            P(63, 22),
            P(66, 22),
            P(48, 45),
            P(45, 45),
            P(78, 22),
            P(70, 22),
        ];
        assert_eq!(working_edge(population.into_iter()), Some(61));
        assert_eq!(working_edge(population[..3].iter().copied()), None);
    }

    #[test]
    fn edits_preserve_the_recovery_network() {
        let mut cfg = Job::parse(r#"{"per_min":{"iron-plate":1}}"#).unwrap();
        floor(&mut cfg, 64, 8, 7);
        let mut first = BTreeSet::new();
        for phase in 0..8 {
            let edits = adjacent(&cfg, phase);
            for e in &edits {
                assert_eq!(e.design, cfg.design);
                assert_eq!(e.allocation, cfg.allocation);
                assert_eq!(
                    e.floor
                        .iter()
                        .filter(|(k, v)| cfg.floor.get(*k) != Some(*v))
                        .count(),
                    1
                );
            }
            first.insert(serde_json::to_string(&edits[0].floor).unwrap());
        }
        assert!(first.len() > 1);
    }

    #[test]
    fn graph_axes_cover_the_complete_product() {
        let span = 128 * 24 * 4;
        let profiles = (0..span).map(Family::at).collect::<BTreeSet<_>>();
        assert_eq!(profiles.len(), span);
        assert_eq!(Family::at(0), Family::at(span));
    }

    #[test]
    fn contiguous_bands_and_floor_alignment_are_independent() {
        let mut combinations = BTreeSet::new();
        for i in 0..128 {
            let mut cfg = Job::parse(r#"{"per_min":{"iron-plate":1}}"#).unwrap();
            floor(&mut cfg, 48, 8, i);
            combinations.insert(
                ["align", "align_rows", "recovery_share", "beacon_bands"]
                    .map(|k| cfg.floor[k] == true),
            );
        }
        assert_eq!(combinations.len(), 16);
    }
}
