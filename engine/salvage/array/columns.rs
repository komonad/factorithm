//! Opposing banks discharge directly onto the two lanes of a collector.
//! Raw feeds enter the short edge. The intervals of mixed-flow collectors
//! and surplus processors are independent of the incoming belt pitch.
use super::*;
mod feeds;
mod regulation;
pub(in crate::salvage) use regulation::balance;
mod output;
mod shared;
mod shelves;
mod trunks;
use crate::plan::EPS;
use crate::recovery::pairs::Machine;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Columns {
    pairs: i32,
    beacons: usize,
    #[serde(default)]
    phase: usize,
    #[serde(default)]
    inset: bool,
    #[serde(default)]
    independent: bool,
    #[serde(default)]
    through_feeds: bool,
    #[serde(default)]
    output_arms: bool,
    #[serde(default)]
    split_banks: Option<std::collections::BTreeSet<usize>>,
    #[serde(default)]
    separation: Map<sorting::branches::Path>,
    #[serde(default)]
    common_output: bool,
    #[serde(default)]
    dominant_output: bool,
    #[serde(default)]
    balance_feeds: bool,
    #[serde(default)]
    flanks: bool,
    #[serde(default)]
    spacing: Option<i32>,
    #[serde(default)]
    underpass: bool,
    #[serde(default)]
    trunks: bool,
    #[serde(default)]
    by_consumer: bool,
    #[serde(default)]
    upstream: bool,
    #[serde(default)]
    matrix: bool,
    #[serde(default)]
    shared_tail: bool,
}

pub(super) fn community(net: &Network<'_>, dominant: bool) -> Vec<String> {
    if dominant {
        net.root
            .outputs
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(k, _)| k.clone())
            .into_iter()
            .collect()
    } else {
        net.direct.clone()
    }
}

impl Columns {
    fn check_collectors(&self, rack: &Rack) -> Answer<()> {
        for (item, path) in &self.separation {
            if *path == sorting::branches::Path::Collector
                && rack.ports.get(item).is_none_or(|pins| pins.len() != 1)
            {
                return Err(format!("筛选出口未接入同一汇流带 · {item}"));
            }
        }
        Ok(())
    }

    fn separates(&self, index: usize) -> bool {
        self.output_arms
            && self
                .split_banks
                .as_ref()
                .is_none_or(|banks| banks.contains(&index))
    }
    fn pitch(&self) -> i32 {
        self.pairs * 2 + 3 - i32::from(self.inset) - i32::from(self.underpass)
    }
}

fn decode(raw: &Value) -> Answer<Columns> {
    let spec: Columns = serde_json::from_value(raw.clone())
        .map_err(|_| "回收机列需要指定配对数量和插件塔数量".to_string())?;
    if spec.pairs < 1 || i64::from(spec.pairs) * 16 > crate::fabric::GRID_TILES || spec.beacons > 1
    {
        return Err("回收机列的长度或塔数超出范围".into());
    }
    if spec
        .split_banks
        .as_ref()
        .is_some_and(|ids| ids.is_empty() || !spec.output_arms || spec.common_output)
    {
        return Err("局部分料需要指定非空的并行出料列".into());
    }
    if !spec.separation.is_empty() && spec.output_arms {
        return Err("单带分流需要自动出料的回收列".into());
    }
    if !spec.trunks && spec.separation.values().any(|p| *p == sorting::branches::Path::Collector) {
        return Err("起点分流需要共用分拣主干".into());
    }
    if spec.dominant_output && !spec.common_output {
        return Err("高频产物单独汇流需要共用出料带".into());
    }
    if spec.common_output && !spec.output_arms {
        return Err("共用出料带需要双臂分料".into());
    }
    if (spec.output_arms || spec.balance_feeds) && !spec.through_feeds {
        return Err("双臂分料需要跨排进料带".into());
    }
    if spec.shared_tail && spec.matrix {
        return Err("共享余料带和并行回收阵列不能同时使用".into());
    }
    if spec.through_feeds && (spec.underpass || spec.independent) {
        return Err("跨排进料与独立进料或末排侧装互斥".into());
    }
    if spec.by_consumer && !spec.trunks {
        return Err("按消费端排布需要可合并的分拣主干".into());
    }
    if spec
        .spacing
        .is_some_and(|pitch| pitch < 4 || i64::from(pitch) > crate::fabric::GRID_TILES)
    {
        return Err("混料带间距超出可用范围".into());
    }
    Ok(spec)
}

pub(crate) fn validate_columns(raw: &Value) -> Answer<()> {
    decode(raw).map(|_| ())
}

/// Each side has its own feed and discharges to just one collector
/// lane. The final pair may run part time as the collector fills.
fn throughput(rate: f64, pairs: i32, intake: f64, discharge: f64, yield_all: f64) -> f64 {
    let side = intake.min(discharge / yield_all);
    rate.min(2. * side / f64::from(pairs))
}

pub(super) fn pair_rate(net: &Network<'_>, beacons: usize, pairs: i32) -> f64 {
    let db = crate::catalog::data();
    let height = db.machines[&net.root.machine].size_at(E).1;
    let rate = super::super::production::pickups(net.root, beacons, height).rate;
    throughput(
        rate,
        pairs,
        db.belt_rate(net.feed),
        super::super::production::lane_rate(),
        net.root.outputs.values().sum(),
    )
}

#[test]
fn the_last_pair_can_fill_the_remaining_collector_capacity() {
    let rate = throughput(15.5, 3, 30., 15., 0.66);
    assert!(rate < 15.5);
    assert!((rate * 3. * 0.66 - 30.).abs() < EPS);
    assert_eq!(throughput(15.5, 2, 30., 15., 0.66), 15.5);
    assert_eq!(throughput(15.5, 3, 15., 15., 0.25), 10.);
}

pub(super) fn shape(
    raw: &Value,
    job: &Job,
    net: &Network<'_>,
    trial: usize,
    detached: bool,
) -> Answer<Shape> {
    let spec = decode(raw)?;
    let Columns { pairs, beacons, .. } = spec;
    if detached
        || !super::super::production::unstacked()
        || !Mode::select(job).mixed()
        || beacons > 0 && !job.beacons
    {
        return Err("对向出料需要独立进料带和单层混料带".into());
    }
    if spec.output_arms && !crate::inserters::allowed(crate::inserters::LONG) {
        return Err("并行分料带缺少长臂机械臂".into());
    }
    let rate = pair_rate(net, beacons, pairs) * f64::from(pairs);
    if !rate.is_finite() || rate <= EPS {
        return Err("回收列缺少有效吞吐能力".into());
    }
    let banks = (net.root.runs_s / (rate * job.utilization.min(0.95)) - EPS)
        .ceil()
        .max(1.) as i32;
    if spec
        .split_banks
        .as_ref()
        .is_some_and(|ids| ids.iter().any(|&i| i >= banks as usize))
    {
        return Err("双臂分流列超出回收阵列范围".into());
    }
    let available = net.inlets(job, 2, banks);
    if banks > (crate::fabric::GRID_TILES / (16 * i64::from(pairs))) as i32
        || available > 2 * banks
        || spec.independent
            && job
                .constraints
                .get("minimum_input_belts")
                .is_some_and(|v| v == true)
            && net.input_belts() != 2 * banks
    {
        return Err("对向回收列的进料接口不足".into());
    }
    let pitch = spec.pitch();
    Ok(Shape {
        banks,
        rows: pairs,
        body: pitch,
        detached: false,
        beacons,
        pass: 0,
        trial,
        shape_height: pitch,
    })
}

#[derive(Clone, Copy)]
enum Collector {
    Eject,
    Bypass,
    Partial,
    Factory,
    Dominant,
}

/// Build a frontier from simultaneous inlet, per-lane discharge and
/// beacon reach limits. Same-bank alternatives retain their own pitch.
pub(crate) fn proposals(job: &Job, net: &Network<'_>, round: usize) -> Vec<Job> {
    if !Mode::select(job).mixed() || !super::super::production::unstacked() {
        return Vec::new();
    }
    let db = job.rules();
    let P(w, h) = db.machines[&net.root.machine].size_at(E);
    let yield_all = net.root.outputs.values().sum::<f64>();
    let max_feed = db
        .belt_rate(net.feed)
        .min(super::super::production::lane_rate() / yield_all);
    if net.branches.is_empty() && net.root.runs_s <= 2. * max_feed * job.utilization.min(0.95) + EPS
    {
        return Vec::new();
    }
    let mut shapes = Vec::new();
    for beacons in 0..=usize::from(job.beacons) {
        let rate = super::super::production::pickups(net.root, beacons, h).rate / 2.;
        if !rate.is_finite() || rate <= EPS {
            continue;
        }
        let mut limit = ((max_feed - EPS) / rate).ceil() as i32;
        if beacons > 0 {
            let coverage = 3 + 2 * db.beacon.reach;
            limit = limit.min((coverage + 2 * (h - 1)) / h);
        }
        let mut last = i32::MAX;
        for pairs in 1..=limit.min((crate::fabric::GRID_TILES / 16) as i32) {
            let request = json!({"pairs":pairs, "beacons":beacons, "inset":true});
            let Ok(v) = shape(&request, job, net, round, false) else {
                continue;
            };
            if v.banks >= last {
                continue;
            }
            last = v.banks;
            let face = 2 * (w + 2 + 3 * beacons as i32) + 1;
            let n = v.banks;
            let depth = v.body * n;
            let gates = (net.direct.len() + net.branches.len()) as i32;
            let span = face + gates + 1;
            let excess = (depth - job.max_interface.unwrap_or(i32::MAX)).max(0);
            shapes.push(((excess, depth * span, n, pairs * n), pairs, beacons));
        }
    }
    shapes.sort_unstable();
    let Some(&((_, _, count, _), _, _)) = shapes.first() else {
        return Vec::new();
    };
    let dedicated = !job
        .constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true);
    let mut proposals = Vec::new();
    // A rotation puts a different outlet group at the manufacturing edge.
    // A reflection also changes the order in which the other belts enter.
    let cycle = 2 * count as usize;
    let families = match job.surplus_strategy {
        crate::plan::SurplusStrategy::Direct => &["priority"][..],
        crate::plan::SurplusStrategy::Manufacture => &["joint"][..],
        crate::plan::SurplusStrategy::Auto => &["priority", "joint"][..],
    };
    let mut indices = std::collections::BTreeSet::from([0, round / cycle % shapes.len()]);
    // Tower coverage changes integer bank counts independently of the
    // area estimate. Retain a representative of each reachable profile.
    for boost in 0..=usize::from(job.beacons) {
        if let Some(i) = shapes.iter().position(|q| q.2 == boost) {
            indices.insert(i);
        }
    }
    let policies = ["parallel", "reserve", "mixed", "splitters"];
    for supply in families {
        for &index in &indices {
            let ((_, _, banks, _), pairs, beacons) = shapes[index];
            let phases = 2 * banks as usize;
            let count = phases.min(cycle).min(2 * (net.branches.len() + 1));
            let feeds = net.inlets(job, 2, banks);
            for i in 0..count {
                let phase = (i + round) % phases;
                let mut offer = |through: bool,
                                 underpass: bool,
                                 pooled: bool,
                                 policy: &str,
                                 contacts: &str,
                                 collector: Collector| {
                    let mut peer = job.clone();
                    let independent = !through && dedicated && 2 * banks >= net.input_belts();
                    let mut geometry = json!({
                        "pairs":pairs, "beacons":beacons, "phase":phase,
                        "independent":independent, "inset":true, "flanks":true,
                        "trunks":true, "underpass":underpass, "upstream":true
                    });
                    if through {
                        geometry["through_feeds"] = json!(true);
                    }
                    if pooled {
                        geometry["shared_tail"] = json!(true);
                    }
                    if !contacts.is_empty() {
                        peer.floor
                            .entry("recovery_contacts".into())
                            .or_insert(json!(contacts));
                        if through {
                            geometry["balance_feeds"] = json!(true);
                        }
                    }
                    if !matches!(collector, Collector::Eject) {
                        geometry["output_arms"] = json!(true);
                    }
                    if matches!(collector, Collector::Partial) {
                        // Rotate the span of banks with a separate bypass.
                        // Other banks keep both automatic discharge lanes.
                        let n = banks as usize;
                        let span = 1 + (round + phase / n) % (n - 1);
                        geometry["split_banks"] =
                            json!((0..span).map(|j| (phase + j) % n).collect::<Vec<_>>());
                    }
                    if matches!(collector, Collector::Factory | Collector::Dominant) {
                        geometry["common_output"] = json!(true);
                        if matches!(collector, Collector::Dominant) {
                            geometry["dominant_output"] = json!(true);
                        }
                    }
                    if job.objective == "inputs"
                        && matches!(collector, Collector::Dominant | Collector::Partial)
                        && !pooled
                    {
                        let margin = net.reserve_fraction(job.seconds as u64);
                        peer.floor
                            .entry("recovery_reserve".into())
                            .or_insert(json!(margin));
                    }
                    peer.floor.insert("recovery_columns".into(), geometry);
                    peer.floor.insert("variant".into(), json!(round));
                    peer.floor
                        .entry("recovery_sort".into())
                        .or_insert(json!(policy));
                    peer.floor
                        .entry("recovery_supply".into())
                        .or_insert(json!(supply));
                    proposals.push(peer);
                };
                // Rotate the filter strategy independently of the bank that
                // receives a secondary recipe. The short outlet needs a
                // free approach below each tower.
                let policy = policies[(i + 2 * round) % policies.len()];
                let short = pairs >= 2 && (beacons == 0 || pairs >= 3);
                let shareable = feeds < 2 * banks;
                offer(false, short, false, "parallel", "", Collector::Eject);
                offer(
                    false,
                    false,
                    false,
                    if short {
                        policy
                    } else {
                        policies[1 + (i + round) % 3]
                    },
                    "",
                    Collector::Eject,
                );
                if shareable {
                    offer(true, false, false, "parallel", "", Collector::Eject);
                    if policy != "parallel" {
                        offer(true, false, false, policy, "", Collector::Eject);
                    }
                }
                if i == 0 && banks >= 2 {
                    offer(
                        shareable,
                        !shareable && short,
                        true,
                        policies[round % policies.len()],
                        "",
                        Collector::Eject,
                    );
                }
                // Rebuild the intake allocation for each output contract.
                // A blocked branch retains a spill path at its upstream tap.
                let kind = match (round + i) % 3 {
                    0 => "hybrid",
                    1 => "chute",
                    _ => "pickup",
                };
                let pooled = banks > 1 && (i + round) % 2 == 1;
                if !net.branches.is_empty() {
                    offer(true, false, pooled, "parallel", kind, Collector::Eject);
                    // Sharing a return and choosing the pickup type are
                    // independent. Keep the unshared outlet at every phase.
                    if pooled {
                        offer(true, false, false, "parallel", kind, Collector::Eject);
                    }
                    if kind != "hybrid" {
                        offer(true, false, false, "parallel", "hybrid", Collector::Eject);
                    }
                }
                if crate::inserters::allowed(crate::inserters::LONG) && net.root.outputs.len() > 1 {
                    let method = if net.branches.is_empty() {
                        "belt"
                    } else {
                        "hybrid"
                    };
                    offer(true, false, pooled, "parallel", method, Collector::Bypass);
                    if banks > 1 {
                        offer(true, false, pooled, "parallel", method, Collector::Partial);
                    }
                    if !net.direct.is_empty() {
                        offer(
                            true,
                            false,
                            !pooled && banks > 1,
                            "reserve",
                            method,
                            Collector::Factory,
                        );
                    }
                    offer(true, false, pooled, "parallel", method, Collector::Dominant);
                }
            }
        }
    }
    proposals
}

fn down(b: &mut Board, x: i32, start: i32, end: i32, material: &str) -> Answer<()> {
    let direction = if end >= start { S } else { N };
    for i in 0..(end - start).abs() {
        let p = P(x, start).step(direction, i);
        b.belt(p, direction)?;
        if !material.is_empty() {
            b.tag(p, material);
        }
    }
    Ok(())
}

/// A shared belt tile can receive two discharges if the contacts lie
/// on opposite lanes. Minimize the upstream extent of the collector.
fn opposed(b: &Board, left: P, right: P, tip: P, row: i32) -> Option<[Machine; 2]> {
    let clear = |m: &Machine| {
        let p = m.drop_tile();
        p.0 == tip.0
            && (row..tip.1).contains(&p.1)
            && (p.1..tip.1).all(|y| {
                let at = P(tip.0, y);
                b.get(at).is_none() && !b.reserved.contains(&at)
            })
    };
    Machine::outlets(left, E)
        .filter(clear)
        .flat_map(|a| {
            Machine::outlets(right, W)
                .filter(clear)
                .map(move |z| [a, z])
        })
        .filter(|[a, z]| a.outlet().lane(S) != z.outlet().lane(S))
        .min_by_key(|[a, z]| {
            let run = [a.drop_tile().distance(tip), z.drop_tile().distance(tip)];
            (run[0].max(run[1]), run[0] + run[1])
        })
}

fn receiver(b: &mut Board, net: &Network<'_>, spec: &Columns, y: i32) -> Answer<P> {
    let op = net.root;
    let P(width, height) = crate::catalog::data().machines[&op.machine].size_at(E);
    if height != 2 || width != 4 {
        return Err("对向回收列需要四格长、两格宽的回收机".into());
    }
    let center = width + 2 + if spec.beacons > 0 { 3 } else { 0 };
    let hands = super::super::production::pickups(op, spec.beacons, height).count;
    let top = y + 2 - i32::from(spec.inset);
    let end = top + height * spec.pairs;
    let mut mouths = std::collections::BTreeSet::new();
    let tip = P(center, end - i32::from(spec.underpass));
    let turn = end - height - 1;
    if spec.underpass && (hands != 1 || turn <= y || spec.beacons > 0 && turn - 3 < y) {
        return Err("末端回收机没有为进料带转弯和插件塔留下空间".into());
    }
    for i in 0..spec.pairs {
        let row = top + height * i;
        let left = P(center - width / 2, row + height / 2);
        let right = left + P(width + 1, 0);
        let mut pair = opposed(b, left, right, tip, row).ok_or("对向回收列无法分道出料")?;
        if spec.underpass && i + 1 == spec.pairs {
            // The last discharge enters from the side, freeing a straight
            // entrance immediately downstream of the collector's elbow.
            pair[1].pos.0 += 1;
            let branch = pair[1].drop_tile();
            if crate::contacts::Lane::deposited(S, W) == Some(pair[0].outlet().lane(S))
                || branch != pair[0].drop_tile() + P(1, 0)
            {
                return Err("回收列末端侧装与对向出料冲突".into());
            }
            b.belt(branch, W)?;
        }
        for pose in pair {
            mouths.insert(pose.process(b, op)?);
        }
    }
    for side in [-1, 1] {
        let x = center + side * (width + 2);
        let lead = y + i32::from(side < 0);
        east(b, lead, -1, x, net.feed)?;
        let offset = spec.underpass && side > 0;
        let domains = (0..spec.pairs)
            .flat_map(|i| {
                let row = top + height * i;
                (0..hands).map(move |j| {
                    let last = i + 1 == spec.pairs;
                    let spare = if last { 0 } else { height - hands };
                    let pivot = x - side + i32::from(offset && last);
                    (0..=spare)
                        .map(|u| P(pivot, row + j + u))
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        let pivots = crate::inserters::adjacent(&domains);
        let bottom = pivots.last().ok_or("回收列没有进料臂")?.1 + 1;
        if offset {
            down(b, x, lead, turn, net.feed)?;
            // Terminate against the pickup so raw material cannot side-load
            // onto the mixed line emerging from the tunnel one row below.
            for (p, d) in [
                (P(x, turn), E),
                (P(x + 1, turn), S),
                (P(x + 1, turn + 1), W),
            ] {
                b.belt(p, d)?;
                b.tag(p, net.feed);
            }
        } else {
            down(b, x, lead, bottom, net.feed)?;
            b.reserved.insert(P(x, bottom));
        }
        if spec.beacons > 0 {
            let mut level = top + height * spec.pairs / 2;
            if offset {
                level = level.min(turn - 2);
            }
            b.beacon(P(x + side * 2, level))?;
        }
        let facing = if side < 0 { E } else { W };
        for p in pivots {
            b.add(BULK, p, facing ^ 2, json!({}))?;
            b.tag(p, net.feed);
        }
    }
    let first = mouths.first().ok_or("对向回收列缺少出料口")?.1;
    down(b, center, first, tip.1, "")?;
    for p in mouths {
        for k in op.outputs.keys() {
            b.tag(p, k);
        }
    }
    for e in b.entities.iter().filter(|e| e.recipe == op.recipe) {
        if crate::towers::coverage_on(b, e.pos, e.size) < spec.beacons {
            return Err("回收列的插件塔没有覆盖全部工作面".into());
        }
    }
    if spec.underpass {
        b.belt(tip, E)?;
        let exit = tip.step(E, width + 2);
        b.underground(tip.step(E, 1), exit, E, 1)?;
        return Ok(exit.step(E, 1));
    }
    Ok(tip)
}

impl Plant<'_> {
    pub(super) fn stack_columns(&mut self, job: &Job, active: &[Vec<usize>]) -> Answer<()> {
        let spec=decode(&job.floor["recovery_columns"])?;
        if !spec.separation.is_empty(){
            sorting::branches::apply(&mut self.sorters,&self.net,&self.branches,&spec.separation,active.len())?;
            for row in self.sorters.values() {
                let mix=&row.residue;
                self.sinks.provision(&mix.peak,&mix.available,job)?;
            }
        }
        let (rack, blocks, pitch) = self.columns(job, active, None)?;
        if !spec.by_consumer {
            spec.check_collectors(&rack)?;
        }
        self.rack = rack;
        self.blocks = blocks;
        self.pitch = pitch;
        self.column_groups = active.to_vec();
        Ok(())
    }

    /// Once the manufacturing floor has a pose, the destination of a
    /// filtered item is known. Rebuild only its source rack and headers.
    pub(in crate::salvage) fn by_consumer(
        &self,
        job: &Job,
        graph: &crate::synthesis::Graph,
        at: &[P],
    ) -> Answer<Option<Rack>> {
        if self.column_groups.is_empty()
            || !job
                .floor
                .get("recovery_columns")
                .is_some_and(|c| c["by_consumer"] == true)
        {
            return Ok(None);
        }
        let mut targets = Map::<Vec<i32>>::new();
        for &z in &graph.external {
            let sink = graph.sink(z);
            targets
                .entry(sink.name.clone())
                .or_default()
                .push((sink.pin.p + at[z.owner]).0);
        }
        let middle: Map<i32> = targets
            .into_iter()
            .map(|(name, mut xs)| {
                xs.sort_unstable();
                let n = xs.len();
                (name, xs[(n - 1) / 2] + xs[n / 2])
            })
            .collect();
        // Sorting depends only on weak order, including ties, not absolute
        // consumer coordinates. Share the rack across equivalent shelf gaps.
        let mut order = middle
            .iter()
            .map(|(item, &x)| (x, item.clone()))
            .collect::<Vec<_>>();
        order.sort();
        let mut last = None;
        let mut rank = 0;
        for (x, _) in &mut order {
            if Some(*x) != last {
                last = Some(*x);
                rank += 1;
            }
            *x = rank;
        }
        if let Some(known) = self.routed_columns.borrow().get(&order) {
            return known.clone().map(Some);
        }
        let result = self
            .columns(job, &self.column_groups, Some(&middle))
            .and_then(|(rack, _, _)| {
                decode(&job.floor["recovery_columns"])?.check_collectors(&rack)?;
                Ok(rack)
            });
        self.routed_columns
            .borrow_mut()
            .insert(order, result.clone());
        result.map(Some)
    }

    fn columns(
        &self,
        job: &Job,
        active: &[Vec<usize>],
        targets: Option<&Map<i32>>,
    ) -> Answer<(Rack, Vec<Block>, i32)> {
        let spec = decode(&job.floor["recovery_columns"])?;
        let pitch = spec.pitch();
        let count = active.len() as i32;
        let mut rack = Rack::default();
        let mut groups = active.to_vec();
        let shift = spec.phase % groups.len();
        groups.rotate_left(shift);
        if spec.phase / groups.len() % 2 == 1 {
            groups.reverse();
        }
        // Sorting order changes with the consumer poses. Inlet geometry and
        // the ownership of each recovery product stay fixed for this plant.
        let (ends, height) = if let Some((head, ends, height)) = self.column_head.get() {
            rack = head.clone();
            (ends.clone(), *height)
        } else if spec.through_feeds {
            feeds::place(&mut rack, &self.net, &spec, &groups, self.inlets)?
        } else {
            let mut ends = Vec::new();
            for i in 0..count {
                let y = pitch * i;
                ends.push(receiver(&mut rack.board, &self.net, &spec, y)?);
                rack.slots.extend([y, y + 1]);
            }
            (ends, pitch * count)
        };
        self.column_head
            .get_or_init(|| (rack.clone(), ends.clone(), height));
        let channels = self
            .common
            .iter()
            .chain(groups.iter().map(|g| &self.sorters[g]))
            .collect::<Vec<_>>();
        let mut tails = Vec::new();
        for row in &channels {
            let mix = &row.residue;
            let mut tail = Board::default();
            self.sinks
                .install(&mut tail, P(0, 0), &mix.peak, &mix.available)?;
            tails.push(tail);
        }
        let sorters = channels
            .iter()
            .map(|row| row.sorter.as_ref().ok_or("混料带没有分拣出口".to_string()))
            .collect::<Answer<Vec<_>>>()?;
        let ordered;
        let mut sorters = if let Some(targets) = targets {
            ordered = Sorter::ordered(&sorters, targets);
            ordered.iter().collect::<Vec<_>>()
        } else {
            sorters
        };
        let origin;
        if spec.separation.values().any(|p| *p == sorting::branches::Path::Collector) {
            let upstream = sorters.last_mut().ok_or("缺少汇流带起点")?;
            origin = sorting::branches::at_origin(upstream, &spec.separation)?;
            *upstream = &origin;
        }
        if spec.shared_tail {
            let mixes = channels.iter().map(|row| &row.residue).collect::<Vec<_>>();
            let (next, blocks) = shared::pack(&rack, &ends, &sorters, &mixes, height, &spec, job)?;
            return Ok((next, blocks, pitch));
        }
        let mut options = Vec::new();
        if spec.flanks {
            for row in &channels {
                options.push(self.sinks.flanks(&row.residue, job)?);
            }
        }
        if spec.matrix {
            let mixes = channels.iter().map(|row| &row.residue).collect::<Vec<_>>();
            let depth = tails
                .iter()
                .map(|t| {
                    let (lo, hi) = t.bounds();
                    (-lo.1).max(hi.1 - 1)
                })
                .max()
                .unwrap_or(0);
            let step = spec.spacing.unwrap_or(depth + 1);
            let (mut next, blocks, queues) =
                route(&rack, &ends, &sorters, depth, step, spec.trunks)?;
            self.sinks
                .matrix(&mixes, &mut next.board, &queues, job)
                .ok_or("回收机矩阵没有同时满足处理量和插件塔覆盖的排法")?;
            next.width = next.board.bounds().1 .0;
            return Ok((next, blocks, pitch));
        }
        let spread = |b: &mut Board, end: P| {
            let group = groups.last()?;
            let mix = &self.sorters[group].residue;
            self.sinks.upstream(mix, job, b, end)
        };
        let (next, blocks) = pack(
            &rack, &ends, &sorters, &tails, &options, height, &spec, job, spread,
        )?;
        Ok((next, blocks, pitch))
    }
}

/// The relative order of mixed belts is fixed. Overlapping vertical
/// approaches turn in different columns so each elbow has a clear exit.
fn transitions(ends: &[P], first: i32, step: i32) -> Vec<i32> {
    let mut turn = vec![0; ends.len()];
    let row = |i: usize| first + step * i as i32;
    for i in 1..ends.len() {
        if row(i) <= ends[i - 1].1 {
            turn[i] = turn[i - 1] + 1;
        }
    }
    for i in (1..ends.len()).rev() {
        if row(i - 1) >= ends[i].1 {
            turn[i - 1] = turn[i] + 1;
        }
    }
    turn
}

fn route(
    base: &Rack,
    ends: &[P],
    sorters: &[&Sorter],
    first: i32,
    step: i32,
    aligned: bool,
) -> Answer<(Rack, Vec<Block>, Vec<P>)> {
    let mut rack = base.clone();
    let b = &mut rack.board;
    let entry = b.bounds().1 .0;
    let mut queues = Vec::new();
    let mut branches = Vec::new();
    let span = if rack.bypass.is_empty() { 1 } else { 2 };
    let mut turns = transitions(ends, first, step);
    if span == 2 {
        for x in &mut turns {
            *x *= span;
        }
    }
    let selectors = if aligned {
        trunks::align(sorters, &turns)?
    } else {
        turns.clone()
    };
    for (i, (&start, sorter)) in ends.iter().zip(sorters).enumerate() {
        let y = first + step * i as i32;
        let lanes = 1 + i32::from(rack.bypass.contains(&start.1));
        let next = entry + selectors[i] + span;
        // A paired elbow turns its inner track first. The material rejected
        // at the machines passes the entire pickup row without crossing it.
        for line in 0..lanes {
            let inner = if y > start.1 { lanes - 1 - line } else { line };
            let x = entry + turns[i] + inner;
            east(b, start.1 + line, start.0, x, "")?;
            down(b, x, start.1 + line, y + line, "")?;
            east(b, y + line, x, next, "")?;
        }
        let mut exits = Map::new();
        let mut end = sorter.place(b, P(next, y), N, &mut exits)?;
        if lanes > 1 {
            east(b, y + 1, next, end.0, "")?;
            b.add(
                super::super::junction::SPLITTER,
                end.step(S, 1),
                E,
                json!({"output_priority":"left"}),
            )?;
            end = end.step(E, 1);
            b.belt(end, E)?;
            b.reserved.insert(end.step(S, 1));
            end = end.step(E, 1);
        }
        for (item, &p) in &exits {
            rack.ports.entry(item.clone()).or_default().push(p);
        }
        branches.push(Block {
            exits,
            ..Default::default()
        });
        queues.push(end);
    }
    if aligned {
        trunks::collect(&mut rack)?;
    }
    // Ports are routed after the processors are installed. Keep one
    // departure tile clear for every exposed output, including filters.
    for &p in rack.ports.values().flatten() {
        let head = p.step(N, 1);
        if rack.board.get(head).is_some() {
            return Err("分拣主干出口被相邻的混料带占用".into());
        }
        rack.board.reserved.insert(head);
    }
    Ok((rack, branches, queues))
}

fn place_tails(rack: &Rack, queues: &[P], tails: &[Board], order: &[usize]) -> Option<Board> {
    let mut board = rack.board.clone();
    for (j, &i) in order.iter().enumerate() {
        let q = queues[i];
        let tail = &tails[i];
        let edge = board.bounds().1 .0.max(q.0);
        let mut pos = None;
        for x in q.0..=edge + 1 {
            let by = P(x, q.1);
            if order[j + 1..]
                .iter()
                .any(|&k| tail.get(queues[k] - by).is_some())
                || tail
                    .occ
                    .keys()
                    .any(|p| board.get(*p + by).is_some() || board.reserved.contains(&(*p + by)))
                || tail.reserved.iter().any(|p| board.get(*p + by).is_some())
            {
                if board.get(by).is_some() || board.reserved.contains(&by) {
                    break;
                }
                continue;
            }
            pos = Some(by);
            break;
        }
        let by = pos?;
        east(&mut board, q.1, q.0, by.0, "").ok()?;
        board.append(tail, by).ok()?;
    }
    Some(board)
}

/// Try each interleaving up to the first pitch where all terminal
/// footprints fit independently. The first three rows of a selector
/// contain its through belt, its arm and the outgoing pickup line.
fn pack(
    base: &Rack,
    ends: &[P],
    sorters: &[&Sorter],
    tails: &[Board],
    options: &[Vec<Board>],
    height: i32,
    spec: &Columns,
    job: &Job,
    spread: impl Fn(&mut Board, P) -> Option<(Board, Vec<Board>)>,
) -> Answer<(Rack, Vec<Block>)> {
    let spacing = spec.spacing;
    let n = tails.len();
    let bounds = tails.iter().map(Board::bounds).collect::<Vec<_>>();
    let half = bounds
        .iter()
        .map(|(a, z)| (-a.1).max(z.1 - 1))
        .max()
        .unwrap_or(0);
    let gap = (n as i32 - 1).max(1);
    let preferred = spacing.unwrap_or_else(|| ((height - 1 - 2 * half) / gap).max(4));
    if i64::from(preferred) * i64::from(gap) > crate::fabric::GRID_TILES {
        return Err("混料带阵列超出可用范围".into());
    }
    let mut orders = Vec::new();
    for parity in [0, 1] {
        let mut order = (0..n).collect::<Vec<_>>();
        order.sort_by_key(|&i| (i + parity) % 2);
        if !orders.contains(&order) {
            orders.push(order);
        }
    }
    let mut longest = (0..n).collect::<Vec<_>>();
    longest.sort_by_key(|&i| std::cmp::Reverse(bounds[i].1 .0));
    if !orders.contains(&longest) {
        orders.push(longest);
    }
    let mut best = None;
    let steps = std::iter::once(preferred)
        .chain((4..=2 * half + 1).filter(|&v| spacing.is_none() && n > 1 && v != preferred));
    for step in steps {
        let top = bounds
            .iter()
            .enumerate()
            .map(|(i, (a, _))| -a.1 - step * i as i32)
            .max()
            .unwrap_or(0)
            .max(3);
        let last = bounds
            .iter()
            .enumerate()
            .map(|(i, (_, z))| z.1 + step * i as i32)
            .max()
            .unwrap_or(0);
        let first = half.clamp(top, (height - last).max(top));
        let Ok((mut rack, branches, queues)) = route(base, ends, sorters, first, step, spec.trunks)
        else {
            continue;
        };
        let (mut changed, mut forms);
        let (tails, options) = if let Some((last, variants)) = spec
            .upstream
            .then(|| spread(&mut rack.board, queues[n - 1]))
            .flatten()
        {
            changed = tails.to_vec();
            changed[n - 1] = last;
            forms = options.to_vec();
            if !forms.is_empty() {
                forms[n - 1] = variants;
            }
            (changed.as_slice(), forms.as_slice())
        } else {
            (tails, options)
        };
        let mut winner = None;
        let aligned = if !options.is_empty() && step > half {
            shelves::solve(&rack, &queues, tails, options, step)
        } else {
            None
        };
        for board in aligned.into_iter().chain(
            orders
                .iter()
                .filter_map(|order| place_tails(&rack, &queues, tails, order)),
        ) {
            let (lo, hi) = board.bounds();
            let span = hi - lo;
            let excess = (span.1 - job.max_interface.unwrap_or(i32::MAX)).max(0)
                + (span.0 - job.max_depth.unwrap_or(i32::MAX)).max(0);
            let key = (
                excess,
                (span.1 - height).max(0),
                i64::from(span.0) * i64::from(span.1),
                board.entities.len(),
                span.0,
            );
            if best.as_ref().is_none_or(|(value, _, _)| key < *value)
                && winner.as_ref().is_none_or(|(value, _, _)| key < *value)
            {
                winner = Some((key, board, hi.0));
                if options.is_empty() && key.0 == 0 {
                    break;
                }
            }
        }
        if let Some((key, board, width)) = winner {
            rack.width = width;
            rack.board = board;
            best = Some((key, rack, branches));
            if step == preferred && key.0 == 0 {
                break;
            }
        }
    }
    best.map(|(_, rack, blocks)| (rack, blocks))
        .ok_or_else(|| "混料带无法到达尾端处理器".into())
}
