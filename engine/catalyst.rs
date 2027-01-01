//! A circulating inventory has its own throughput, distinct from the
//! net input and output at the two belt interfaces.

use crate::board::{Board, BULK, E, N, P};
use crate::catalog::data;
use crate::inserters::{belt_service, hand_capacity, throughput};
use crate::plan::{Answer, Job, Plan, Process, EPS};
use crate::report::{self, Candidate};
use serde_json::{json, Value};

mod coverage;
mod geometry;
#[cfg(test)]
mod tests;
use geometry::{Bounds, Loop};

pub(crate) const RECIPE: &str = "kovarex-enrichment-process";
pub(crate) const SURFACE: &str = "nauvis";
pub(crate) const PRODUCT: &str = "uranium-235";
pub(crate) const FEED: &str = "uranium-238";
pub(crate) const SEED: usize = 40;

pub(crate) fn initial_stock(b: &Board) -> Option<Value> {
    let count = b
        .entities
        .iter()
        .filter(|e| e.name == "centrifuge" && e.recipe == RECIPE)
        .count();
    (count > 0).then(|| {
        json!({"recipe":RECIPE, "item":PRODUCT, "per_machine":SEED,
            "machines":count, "total":SEED*count})
    })
}

fn gate(item: &str, comparison: &str, amount: usize) -> Value {
    json!({"use_filters":true,"filters":[{"index":1,"name":item,"quality":"normal","comparator":"="}],
       "control_behavior":{"circuit_enabled":true,"circuit_condition":{
         "first_signal":{"type":"item","name":item},"constant":amount,"comparator":comparison}}})
}

fn cell(b: &mut Board, op: &Process, p: P, shape: Loop) -> Answer<()> {
    let machine = b.machine(op, p, N)?;
    b.entities[machine].attrs["control_behavior"] = json!({"read_contents":true});
    let take = shape.from;
    let back = shape.to;
    b.add(BULK, p + take.hand, take.dir ^ 2, json!({}))?;
    b.add(BULK, p + back.hand, back.dir, json!({}))?;
    let stock=crate::contacts::storage::working_stock(op.outputs.iter().map(|(k,q)|{
        (k.as_str(),2*(*q).ceil() as usize+hand_capacity(BULK))
    }));
    b.add("steel-chest", p + take.outer, N, stock.clone())?;
    b.add("steel-chest", p + back.outer, N, stock)?;
    let bridge = take.outer.step(shape.transfer, 1);
    b.add(BULK, p + bridge, shape.transfer ^ 2, json!({}))?;
    let feed = shape.supply;
    let fresh = b.add(
        BULK,
        p + feed.hand,
        feed.dir,
        gate(FEED, "<", 2 * op.inputs[FEED] as usize),
    )?;
    let release = shape.release;
    // Keep a working batch and the next charge before exporting surplus.
    let mut surplus = gate(PRODUCT, ">", 2 * SEED);
    surplus["override_stack_size"] = json!(1);
    let export = b.add(BULK, p + release.hand, release.dir ^ 2, surplus)?;
    b.wire(machine, fresh, 1);
    b.wire(machine, export, 1);
    for item in [FEED, PRODUCT] {
        for point in [take.hand, take.outer, bridge, back.outer, back.hand] {
            b.tag(p + point, item);
        }
    }
    b.tag(p + feed.hand, FEED);
    b.tag(p + release.hand, PRODUCT);
    Ok(())
}

fn rate(op: &Process, towers: usize) -> f64 {
    let hand = hand_capacity(BULK);
    // A hand carrying one product cannot use its remaining slots for another.
    let swings = op
        .outputs
        .values()
        .map(|q| (q / hand as f64).ceil())
        .sum::<f64>();
    let direct = throughput(BULK, "direct") / hand as f64 / swings;
    let fresh = belt_service(BULK, FEED, true, hand) / (op.inputs[FEED] - op.outputs[FEED]);
    let surplus =
        belt_service(BULK, PRODUCT, false, 1) / (op.outputs[PRODUCT] - op.inputs[PRODUCT]);
    op.capacity(towers).min(direct).min(fresh).min(surplus)
}

struct Design {
    shape: Loop,
    machines: i32,
    pitch: i32,
    bounds: Bounds,
    beacons: Vec<P>,
}

impl Design {
    fn place(&self, job: &Job, plan: &Plan, trial: usize, pad: P) -> Answer<Candidate> {
        let op = &plan.processes[0];
        let mut b = Board::default();
        let size = self.bounds.size() + P(2, 0) + pad;
        if i64::from(size.0) * i64::from(size.1) > crate::fabric::GRID_TILES {
            return Err("回流布局超出单区网格".into());
        }
        let origin = P(1, 0) - self.bounds.lo;
        let centers = (0..self.machines).map(|i| origin + P(i * self.pitch, 0));
        for pos in centers.clone() {
            cell(&mut b, op, pos, self.shape)?;
        }
        for &at in &self.beacons {
            b.beacon(at + origin)?;
        }
        let input = origin + self.shape.supply.outer + P((self.machines - 1) * self.pitch, 0);
        let output = origin + self.shape.release.outer;
        for (item, y, start, end, out) in [
            (FEED, input.1, 1, input.0, false),
            (PRODUCT, output.1, output.0, size.0 - 2, true),
        ] {
            for x in start..=end {
                b.belt(P(x, y), E)?;
                b.tag(P(x, y), item);
            }
            b.port(P(if out { size.0 - 1 } else { 0 }, y), item, out)?;
        }
        if job.connected() {
            crate::power::construction(&mut b, size, job)?;
        }
        crate::power::install(&mut b, size, job, &plan.surface)?;
        let mut total = 0.;
        let mut coverage = Vec::new();
        for p in centers {
            let towers = crate::towers::coverage_at(&b, p, 3);
            total += rate(op, towers);
            coverage.push(towers);
        }
        if total * job.utilization + EPS < op.runs_s {
            return Err("离心机回流能力不足".into());
        }
        let heating = Value::Null;
        let metrics = report::estimate(&b, job, plan, &heating);
        let loads = json!([{"recipe":RECIPE,"machines":self.machines,"coverage":coverage,
            "capacity_s":total,"runs_s":op.runs_s,"fraction":op.runs_s/total}]);
        Ok(Candidate {
            compaction_sites: None,
            dispatch: None,
            b,
            metrics,
            loads,
            trial,
            rounds: 0,
            heating,
            replay: Value::Null,
        })
    }
}

fn designs(machines: i32, need: usize, trial: usize) -> Vec<Design> {
    let mut designs = Vec::new();
    // Two machines beyond ten tiles cannot share a beacon.
    let strides = if machines == 1 { 0..=0 } else { 3..=11 };
    for &shape in geometry::layouts() {
        for pitch in strides.clone() {
            if machines > 2 && shape.row(2, pitch).is_none() {
                continue;
            }
            let Some(row) = shape.row(machines, pitch) else {
                continue;
            };
            if let Some((bounds, beacons)) = coverage::cover(&row, need, !trial.is_multiple_of(2)) {
                designs.push(Design {
                    shape: row.shape,
                    machines,
                    pitch,
                    bounds,
                    beacons,
                });
            }
        }
    }
    designs.sort_by_key(|row| {
        let size = row.bounds.size();
        (size.area(), row.beacons.len(), size.0.max(size.1))
    });
    designs
}

pub(crate) fn build(job: &Job, plan: &Plan, trial: usize) -> Answer<Candidate> {
    let op = &plan.processes[0];
    let db = data();
    let belts = plan.belts;
    let speed = db.belts[belts.allowed.primary().key].speed * 480.;
    let input = belts
        .input
        .rate(db, FEED)
        .min(speed * belts.input.layers(db, FEED) as f64);
    let output = belts.output.speed(db).min(speed) / 2.;
    if plan.inputs_s[FEED] > input + EPS || plan.outputs_s[PRODUCT] > output + EPS {
        return Err("铀浓缩单排的进料带或单侧出料带能力不足".into());
    }
    let mut best: Answer<Candidate> = Err("缺少兼容进出料、回流和供电的离心机排列".into());
    let mut sizes = std::collections::BTreeMap::new();
    // At most four disjoint beacon centers fit along either axis of
    // an eleven-tile coverage square.
    for need in 0..=job.towers.min(16) {
        let machines = (op.runs_s / (rate(op, need) * job.utilization) - EPS)
            .ceil()
            .max(1.) as i32;
        sizes.entry(machines).or_insert(need);
    }
    let mut area_limit = job
        .constraints
        .get("max_area")
        .and_then(Value::as_f64)
        .map_or(crate::fabric::GRID_TILES, |v| {
            (v as i64).min(crate::fabric::GRID_TILES)
        });
    for (machines, need) in sizes {
        // Each cell has nine machine tiles, two chests and five arms.
        // Both belt rays span all center intervals, each at least three tiles.
        let lower = 22 * i64::from(machines) - 4;
        if lower > area_limit
            || job
                .max_depth
                .is_some_and(|w| 3 * i64::from(machines) > i64::from(w))
            || job.max_arms.is_some_and(|n| 5 * machines as usize > n)
        {
            break;
        }
        if let Some(current) = best
            .as_ref()
            .ok()
            .filter(|c| job.optimize.is_empty() && c.check(job, plan).is_ok())
        {
            let bounded = match job.objective.as_str() {
                "machines" | "arms" => true,
                "balanced" => {
                    (lower + 30 * 5 * i64::from(machines)) as f64
                        > report::score(&current.metrics, "balanced")?
                }
                _ => false,
            };
            if bounded {
                break;
            }
        }
        let rows = designs(machines, need, trial);
        if rows.is_empty() {
            continue;
        }
        let start = (trial / 2) % rows.len();
        let mut found = false;
        for pad in [
            P(0, 0),
            P(0, 1),
            P(1, 0),
            P(0, 2),
            P(2, 0),
            P(2, 2),
            P(0, 4),
        ] {
            for row in rows.iter().cycle().skip(start).take(rows.len()) {
                let size = row.bounds.size();
                if i64::from(size.area()) > area_limit
                    || job.max_depth.is_some_and(|n| size.0 > n)
                    || job.max_interface.is_some_and(|n| size.1 > n)
                {
                    continue;
                }
                let candidate = row.place(job, plan, trial, pad);
                let feasible = candidate.as_ref().is_ok_and(|v| v.check(job, plan).is_ok());
                best = if best.is_err() {
                    candidate
                } else {
                    crate::search::choose(job, plan, best, candidate)
                };
                if feasible
                    && job.optimize.is_empty()
                    && matches!(job.objective.as_str(), "inputs" | "area")
                {
                    if let Ok(v) = &best {
                        area_limit =
                            area_limit.min(v.metrics["area"].as_i64().unwrap_or(area_limit));
                    }
                }
                if feasible {
                    found = true;
                    break;
                }
            }
            if found {
                break;
            }
        }
    }
    best
}
