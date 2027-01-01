//! Local edits on routed boards. Beacon moves retain machine recipients,
//! copper networks and heat contacts.
use crate::{board::*, catalog::data, exchange, import, plan::Answer, report};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod pipes;
pub(crate) mod patterns;
#[cfg(not(target_arch = "wasm32"))]
mod alternatives;
#[cfg(not(target_arch = "wasm32"))]
pub use alternatives::beacon_choices;
pub(crate) mod periods;

pub(crate) fn board(doc: &Value) -> Answer<Board> {
    let bp = doc.get("blueprint").ok_or("请选择一个单独的蓝图")?;
    let mut b = import::read_board(bp, None)?;
    if !b.entities.iter().any(|e| !e.external() && e.name != POWER) {
        return Err("蓝图中缺少厂内设备".into());
    }
    let (lo, hi) = b.bounds();
    let P(w, h) = hi - lo;
    if w > 16384 || h > 16384 || i64::from(w) * i64::from(h) > 8_000_000 {
        return Err("蓝图外框超过预览范围".into());
    }
    import::annotate(&mut b);
    Ok(b)
}

#[derive(Default, PartialEq)]
pub(crate) struct Effects {
    pub machines: Vec<usize>,
    pub grids: BTreeSet<usize>,
    pub heat: Vec<usize>,
}

// Entity indices in the blueprint wire table are one-based.
fn networks(b: &Board) -> Vec<usize> {
    let mut edges = vec![Vec::new(); b.entities.len()];
    for &[a, k, z, j] in &b.wires {
        if (k, j) == (5, 5) {
            edges[a - 1].push(z - 1);
            edges[z - 1].push(a - 1);
        }
    }
    let mut ids = vec![usize::MAX; edges.len()];
    for start in 0..edges.len() {
        if ids[start] != usize::MAX {
            continue;
        }
        ids[start] = start;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            for &j in &edges[i] {
                if ids[j] == usize::MAX {
                    ids[j] = start;
                    stack.push(j);
                }
            }
        }
    }
    ids
}

pub(crate) fn fields(b: &Board) -> BTreeMap<P, Effects> {
    let grid = networks(b);
    let mut fields = BTreeMap::<P, Effects>::new();
    for (id, e) in b.entities.iter().enumerate() {
        let lo = e.pos - P(e.size.0 / 2, e.size.1 / 2);
        if data().machines.contains_key(&e.name) || !e.recipe.is_empty()
            || e.production_site() && crate::plan::nodes::data().devices.get(&e.name).is_some_and(|d|d.slots>0) {
            // Three tiles of effect radius beyond each 3×3 beacon footprint.
            for p in rect(lo - P(4, 4), lo + e.size + P(4, 4)) {
                fields.entry(p).or_default().machines.push(id);
            }
        }
        let q = e.attrs["quality"].as_str().unwrap_or("normal");
        if let Some(r) = crate::power::supply_radius(&e.name, q) {
            let (left, right) = (r as i32 + 1, (r * 2.) as i32 - r as i32 + 1);
            for p in rect(e.pos - P(left, left), e.pos + P(right, right)) {
                fields.entry(p).or_default().grids.insert(grid[id]);
            }
        }
        if matches!(e.name.as_str(), HEAT | TOWER) {
            // Device heat contacts include corners. The footprint test below
            // removes any anchor whose beacon would overlap the heater.
            for p in rect(lo - P(2, 2), lo + e.size + P(2, 2)) {
                fields.entry(p).or_default().heat.push(id);
            }
        }
    }
    fields
}

struct Beacon {
    id: usize,
    old: P,
    options: Vec<P>,
}

fn intersects(p: P, q: P) -> bool {
    (p.0 - q.0).abs() <= 2 && (p.1 - q.1).abs() <= 2
}

fn choices(b: &Board, radius: i32, platform: bool) -> Vec<Beacon> {
    let effects = fields(b);
    let (left, right) = b.bounds();
    let wired = b
        .wires
        .iter()
        .flat_map(|&[i, _, j, _]| [i - 1, j - 1])
        .collect::<BTreeSet<_>>();
    // Replays and imported blueprints share the final footprints and arm contacts.
    // Temporary routing reservations end when the factory has been wired.
    let mut occupied = BTreeSet::new();
    let mut arms = BTreeSet::new();
    for e in b.entities.iter().filter(|e| e.name != BEACON) {
        occupied.extend(e.tiles());
        if e.name.ends_with("inserter") {
            let n = if e.name == "long-handed-inserter" {
                2
            } else {
                1
            };
            arms.extend([e.pos.step(e.d, n), e.pos.step(e.d, -n)]);
        }
    }
    let mut beacons = Vec::new();
    for (id, e) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, e)| e.name == BEACON)
    {
        let old = e.pos;
        let mut options = vec![old];
        if !wired.contains(&id)
            && e.attrs.get("connections").is_none()
            && !e.tiles().any(|t| arms.contains(&t))
            && (platform || effects.get(&old).is_some_and(|f| !f.grids.is_empty()))
        {
            for p in square(old, 2 * radius + 1) {
                if p == old
                    || p.0 < left.0 + 2
                    || p.0 >= right.0 - 2
                    || p.1 < left.1 + 1
                    || p.1 >= right.1 - 1
                {
                    continue;
                }
                if effects.get(&old) == effects.get(&p)
                    && square(p, 3).all(|t| !occupied.contains(&t) && !arms.contains(&t))
                {
                    options.push(p);
                }
            }
        }
        beacons.push(Beacon { id, old, options });
    }
    beacons.sort_by_key(|e| e.old);
    // Removing an occupied site can make the last remaining site mandatory.
    let mut fixed = BTreeSet::new();
    loop {
        let n = fixed.len();
        for e in &beacons {
            if e.options.len() == 1 {
                fixed.extend(square(e.old, 3));
            }
        }
        if n == fixed.len() {
            break;
        }
        for e in &mut beacons {
            if e.options.len() > 1 {
                e.options
                    .retain(|&p| square(p, 3).all(|t| !fixed.contains(&t)));
            }
        }
    }
    beacons
}

// Each obstructed belt span still needs a surface occupant after a joint move.
pub(crate) fn spans(b: &Board) -> Vec<BTreeSet<P>> {
    b.tunnels
        .iter()
        .filter(|t| t.layer != 3)
        .filter_map(|t| {
            let inside = t.inside().collect::<Vec<_>>();
            if !inside.iter().any(|p| b.occ.contains_key(p))
                || inside
                    .iter()
                    .any(|&p| b.get(p).is_some_and(|e| e.name != BEACON))
            {
                return None;
            }
            Some(inside.into_iter().flat_map(|p| square(p, 3)).collect())
        })
        .collect()
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Score {
    run_score: i64,
    pub joins: i32,
    pub touching: i32,
    pub stagger: i32,
    distance: i32,
}
impl Score {
    pub(crate) fn pair(&mut self, p: P, q: P, sign: i32) {
        let (x, y) = ((p.0 - q.0).abs(), (p.1 - q.1).abs());
        if (3..=5).contains(&x.max(y)) && x.min(y) <= 2 {
            if x.min(y) == 0 {
                self.joins += sign;
                if x.max(y) == 3 {
                    self.touching += sign;
                }
            } else {
                self.stagger += sign;
            }
        }
    }
    fn value(self) -> (i64, i64) {
        (
            self.run_score,
            1000 * i64::from(2 * self.joins + self.touching - self.stagger)
                - i64::from(self.distance),
        )
    }
    fn update(&mut self, a: Self) {
        self.joins += a.joins;
        self.stagger += a.stagger;
        self.touching += a.touching;
        self.distance += a.distance;
    }
}

struct Exchange<'a> {
    options: Vec<Vec<(P, Score)>>,
    current: Vec<P>,
    fixed: BTreeSet<P>,
    spans: Vec<&'a BTreeSet<P>>,
    floor: Score,
    parallel: i32,
    best: Score,
    result: Vec<P>,
}

impl Exchange<'_> {
    fn search(&mut self, score: Score) {
        let i = self.current.len();
        if i == self.options.len() {
            if score.value() <= self.best.value()
                || score.joins < self.floor.joins
                || score.stagger > self.floor.stagger
                || self
                    .spans
                    .iter()
                    .any(|s| !self.current.iter().any(|p| s.contains(p)))
            {
                return;
            }
            let ok = report::physical::parallel(&self.fixed) <= self.parallel;
            if ok {
                self.best = score;
                self.result.clone_from(&self.current);
            }
            return;
        }
        for k in 0..self.options[i].len() {
            let (p, delta) = self.options[i][k];
            if self.current.iter().any(|&q| intersects(p, q)) {
                continue;
            }
            let mut next = score;
            next.update(delta);
            for &q in &self.current {
                next.pair(p, q, 1);
            }
            self.current.push(p);
            next.run_score += crate::regularity::join_gain(&self.fixed, p);
            self.fixed.insert(p);
            self.search(next);
            self.fixed.remove(&p);
            self.current.pop();
        }
    }
}

fn optimize(b: &Board, beacons: &[Beacon]) -> Vec<P> {
    let mut sites = beacons.iter().map(|e| e.old).collect::<Vec<_>>();
    let active = beacons
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (e.options.len() > 1).then_some(i))
        .collect::<Vec<_>>();
    if active.is_empty() || sites.len() < 2 {
        return sites;
    }
    let mut score = Score {
        run_score: crate::regularity::run_score(&sites.iter().copied().collect(), 3).0,
        ..Score::default()
    };
    for (i, &p) in sites.iter().enumerate() {
        for &q in sites[i + 1..].iter().take_while(|q| q.0 <= p.0 + 5) {
            score.pair(p, q, 1);
        }
    }
    let floor = score;
    let parallel = report::physical::parallel(&sites.iter().copied().collect());
    let tunnels = spans(b);

    // Enumerate complete assignments inside each bounded neighborhood. Alternating
    // the sweep direction lets an improvement propagate through long beacon runs.
    let mut groups = BTreeSet::new();
    for &i in &active {
        let mut nearby = active
            .iter()
            .copied()
            .filter(|&j| j != i && sites[j].distance(sites[i]) <= 16)
            .collect::<Vec<_>>();
        nearby.sort_by_key(|&j| sites[j].distance(sites[i]));
        let mut group = vec![i];
        let mut assignments = beacons[i].options.len();
        for j in nearby {
            let count = beacons[j].options.len();
            if assignments * count <= 16000 && group.len() < 7 {
                assignments *= count;
                group.push(j);
            }
        }
        group.sort_unstable();
        groups.insert(group);
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    for _ in 0..6 {
        let initial = score.value();
        for group in &groups {
            let fixed = sites
                .iter()
                .enumerate()
                .filter_map(|(i, &p)| (!group.contains(&i)).then_some(p))
                .collect::<BTreeSet<_>>();
            let spans = tunnels.iter().filter(|s| s.is_disjoint(&fixed)).collect();
            let mut options = Vec::new();
            let mut base = score;
            base.run_score = crate::regularity::run_score(&fixed, 3).0;
            for (i, &idx) in group.iter().enumerate() {
                let old = sites[idx];
                base.distance -= old.distance(beacons[idx].old);
                for &q in &fixed {
                    base.pair(old, q, -1);
                }
                for &j in &group[..i] {
                    base.pair(old, sites[j], -1);
                }
                let mut available = Vec::new();
                for &p in &beacons[idx].options {
                    let mut value = Score {
                        distance: p.distance(beacons[idx].old),
                        ..Score::default()
                    };
                    let mut occupied = false;
                    for &q in fixed.range(P(p.0 - 5, i32::MIN)..=P(p.0 + 5, i32::MAX)) {
                        if intersects(p, q) {
                            occupied = true;
                            break;
                        }
                        value.pair(p, q, 1);
                    }
                    if !occupied {
                        available.push((p, value));
                    }
                }
                options.push(available);
            }
            let mut exchange = Exchange {
                options,
                current: vec![],
                fixed,
                spans,
                floor,
                parallel,
                best: score,
                result: vec![],
            };
            exchange.search(base);
            score = exchange.best;
            for (&i, p) in group.iter().zip(exchange.result) {
                sites[i] = p;
            }
        }
        if score.value() == initial {
            break;
        }
        groups.reverse();
    }
    sites
}

fn shape(m: &Value) -> Value {
    json!({
        "beacon_run_score":m["beacon_run_score"],
        "beacon_joins":m["beacon_joins"],
        "beacon_touching":m["beacon_touching"],
        "beacon_stagger":m["beacon_stagger"],
        "parallel_columns":m["parallel_columns"]
    })
}

fn restore_cargo(b: &mut Board, layout: &Value) {
    let (lo, _) = b.bounds();
    let Some(rows) = layout["layout"]["entities"].as_array() else {
        return;
    };
    for (e, r) in b.entities.iter_mut().zip(rows) {
        let (x, y) = e.center();
        if r[5] == e.name
            && r[0].as_f64() == Some(x - lo.0 as f64)
            && r[1].as_f64() == Some(y - lo.1 as f64)
        {
            if let Ok(cargo) = serde_json::from_value::<Vec<String>>(r[10].clone()) {
                e.cargo = cargo;
            }
        }
    }
}

// An EE sink discards anything on its belt. Its product name belongs to
// the layout contract and is absent from the entity's blueprint filters.
pub(crate) fn restore_outlets(b: &mut Board, layout: &Value) {
    let (lo, _) = b.bounds();
    let declarations = layout["ports"].as_array();
    let mut outlets = b
        .ports
        .iter_mut()
        .filter(|(_, _, out)| *out)
        .collect::<Vec<_>>();
    outlets.sort_by_key(|(p, _, _)| p.1);
    for (i, (p, item, _)) in outlets.into_iter().enumerate() {
        if !item.is_empty() {
            continue;
        }
        let P(x, y) = *p - lo;
        let assigned = declarations
            .into_iter()
            .flatten()
            .find(|port| {
                port["role"] == "output"
                    && port["x"].as_f64() == Some(x as f64 + 0.5)
                    && port["y"].as_f64() == Some(y as f64 + 0.5)
            })
            .and_then(|port| port["item"].as_str())
            .or_else(|| layout["sinks"][i]["name"].as_str());
        if let Some(k) = assigned {
            *item = k.into();
        }
    }
}

pub(crate) fn validate_radius(radius: usize) -> Answer<()> {
    if radius > 16 {
        return Err("插件塔规整半径不能超过 16 格".into());
    }
    Ok(())
}

/// Each position has the same recipients, heat contacts and electrical
/// networks as its current anchor. Simultaneous moves may exchange tiles.
pub(crate) fn service_positions(b:&Board)->BTreeMap<usize,Vec<P>>{
    choices(b, 6, false).into_iter().filter(|e|e.options.len()>1)
        .map(|e|(e.id,e.options)).collect()
}

pub(crate) fn align(b: &mut Board, radius: usize, platform: bool) -> Vec<(usize, P)> {
    let beacons = choices(b, radius as i32, platform);
    let sites = optimize(b, &beacons);
    let moves = beacons
        .iter()
        .zip(sites)
        .filter_map(|(e, p)| (e.old != p).then_some((e.id, p)))
        .collect::<Vec<_>>();
    apply_moves(b,&moves);
    moves
}

pub(crate) fn apply_moves(b:&mut Board,moves:&[(usize,P)]){
    // Joint exchanges may occupy footprints released by another participant.
    for &(id, _) in moves {
        for q in b.entities[id].tiles() {
            b.occ.remove(&q);
        }
    }
    for &(id, p) in moves {
        b.entities[id].pos = p;
        for q in b.entities[id].tiles() {
            let old = b.occ.insert(q, id);
            debug_assert!(old.is_none());
        }
    }
}

/// Return a layout from a generated result, exchange string or decoded blueprint.
/// A changed exchange string requires a new physical measurement.
pub fn regularize(input: &Value, radius: usize) -> Answer<Value> {
    validate_radius(radius)?;
    let mut doc = if let Some(text) = input.as_str().or_else(|| input["blueprint"].as_str()) {
        exchange::decode(text)?
    } else if input["entities"].is_array() {
        json!({"blueprint":input})
    } else {
        input.clone()
    };
    let mut layout = if input["blueprint"].is_string() {
        input.clone()
    } else {
        json!({"label":doc["blueprint"]["label"],"source":"import","verified":false})
    };
    let mut b = board(&doc)?;
    restore_cargo(&mut b, &layout);
    restore_outlets(&mut b, &layout);
    let platform = layout["surface"] == "space-platform";
    let metrics = |b: &Board| report::body(b, &Default::default(), platform);
    let before = metrics(&b);
    let moves = align(&mut b, radius, platform);
    let moved = moves.len();
    for (id, q) in moves {
        doc["blueprint"]["entities"][id]["position"] =
            json!({"x":q.0 as f64+0.5,"y":q.1 as f64+0.5});
    }
    let mut metrics = if moved > 0 {
        if let Some(replay) = layout
            .get_mut("search")
            .and_then(|s| s.get_mut("replay"))
            .and_then(Value::as_object_mut)
        {
            replay
                .entry("beacon_passes")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or("插件塔规整记录需要数组")?
                .push(json!(radius));
        }
        let meta = layout.as_object_mut().ok_or("布局不是对象")?;
        for key in [
            "measurement",
            "verification",
            "proof",
            "benchmark",
            "array",
            "passed",
            "strict_passed",
            "timing",
            "construction_blueprint",
            "blueprint_sha256",
            "sha256",
            "validation",
            "strict_validation",
            "audit",
            "verified_at",
            "replicas",
            "repetitions",
            "options",
        ] {
            meta.remove(key);
        }
        layout["verified"] = json!(false);
        metrics(&b)
    } else {
        before.clone()
    };
    if moved > 0 || !layout["blueprint"].is_string() {
        let encoded = input
            .as_str()
            .filter(|_| moved == 0)
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|| exchange::encode(&doc));
        layout["blueprint"] = json!(encoded);
    }
    if layout["verified"].is_null() {
        layout["verified"] = json!(false);
    }
    if layout["metrics"]["bill"] == metrics["bill"] {
        for k in [
            "cost_index",
            "cost_breakdown",
            "input_index",
            "input_belt_minimum",
            "input_lane_bound",
            "reserve_cost",
            "coverage_step",
            "saturated_feeds",
        ] {
            if !layout["metrics"][k].is_null() {
                metrics[k] = layout["metrics"][k].clone();
            }
        }
    }
    report::archived_terms(&b,&layout,&mut metrics);
    layout["normalization"] =
        json!({"radius":radius,"moved":moved,"before":shape(&before),"after":shape(&metrics)});
    layout["layout"] = report::preview(&b);
    layout["ports"] = json!(report::ports(&b));
    layout["metrics"] = metrics;
    Ok(layout)
}

#[cfg(test)]
mod tests;
