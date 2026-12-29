//! Opposite two-tile faces serve two parallel collectors. A long arm picks
//! one tile inside the machine and reaches over the near belt. Its short
//! neighbor owns the complementary output set and closes the chute.

use super::*;
use crate::inserters::{hand_capacity, throughput, LONG};
use std::collections::BTreeSet;

pub(super) struct Split {
    long: BTreeSet<String>,
    rest: BTreeSet<String>,
}

fn filters(include: &BTreeSet<String>, exclude: &BTreeSet<String>) -> Value {
    let (mode, keys) = if include.len() <= exclude.len() {
        ("whitelist", include)
    } else {
        ("blacklist", exclude)
    };
    let rows = keys
        .iter()
        .enumerate()
        .map(|(i, k)| json!({"name":k,"index":i+1,"quality":"normal","comparator":"="}))
        .collect::<Vec<_>>();
    json!({"use_filters":true,"filter_mode":mode,"filters":rows})
}

fn service(rate: f64, square: f64, name: &str) -> f64 {
    if rate < EPS {
        return 0.;
    }
    // Different item types cannot occupy the same hand. Allow a partial
    // batch on a change of type, using the probability of unlike draws.
    let mixed = 1. - square / (rate * rate);
    rate * (1. + mixed / hand_capacity(name) as f64) / throughput(name, "extract")
}

impl Split {
    fn choose(
        op: &Process,
        active: &Rates,
        far_sorted: bool,
        side: f64,
        peak: f64,
        pairs: i32,
    ) -> Answer<Self> {
        let outputs = op.outputs.iter().collect::<Vec<_>>();
        let slots = [BULK, LONG]
            .into_iter()
            .map(|k| crate::catalog::data().inserters[k].filters)
            .min()
            .unwrap_or_default();
        let long_limit = throughput(LONG, "extract");
        let short_limit = throughput(BULK, "extract");
        let total = op.outputs.values().sum::<f64>();
        let square = op.outputs.values().map(|q| q * q).sum::<f64>();
        let lane = super::super::super::production::lane_rate();
        let mut best = None;
        let mut choose = |ids: &[usize]| {
            let qty = ids.iter().map(|&i| *outputs[i].1).sum::<f64>();
            let sq = ids.iter().map(|&i| outputs[i].1.powi(2)).sum::<f64>();
            'orient: for negative in [false, true] {
                let long = if negative { total - qty } else { qty };
                let long_sq = if negative { square - sq } else { sq };
                let short = total - long;
                if long < EPS
                    || short < EPS
                    || side * long > long_limit + EPS
                    || side * short > short_limit + EPS
                    || side * long.max(short) * f64::from(pairs) > lane + EPS
                {
                    continue;
                }
                let mut cost = 0.;
                for (i, &(name, &rate)) in outputs.iter().enumerate() {
                    let sorted = (ids.contains(&i) != negative) == far_sorted;
                    if let Some(&draw) = active.get(name) {
                        if !sorted {
                            // Only the short face may own a one-sided draw.
                            if !far_sorted
                                || draw
                                    > rate
                                        * side
                                        * f64::from(pairs)
                                        * super::super::super::distribution::MIN_DRAW
                                        + EPS
                            {
                                continue 'orient;
                            }
                            cost += draw;
                        }
                    }
                }
                let duty =
                    service(long, long_sq, LONG).max(service(short, square - long_sq, BULK)) * peak;
                let pass = if far_sorted { long } else { short };
                let key = (
                    ((duty - 1.).max(0.) * 1e6).ceil() as i64,
                    (cost * 1e6).round() as i64,
                    (pass * 1e6).round() as i64,
                    (duty * 1e6).round() as i64,
                );
                if best.as_ref().is_none_or(|(score, _, _)| key < *score) {
                    best = Some((key, ids.to_vec(), negative));
                }
            }
        };
        fn visit(
            ids: &mut Vec<usize>,
            start: usize,
            n: usize,
            slots: usize,
            offer: &mut impl FnMut(&[usize]),
        ) {
            if ids.len() >= slots {
                return;
            }
            for i in start..n {
                ids.push(i);
                offer(ids);
                visit(ids, i + 1, n, slots, offer);
                ids.pop();
            }
        }
        visit(&mut Vec::new(), 0, outputs.len(), slots, &mut choose);
        let (_, ids, negative) = best.ok_or("回收机双臂分流的物品集合或摆动能力不足")?;
        let (long, rest) = outputs
            .iter()
            .enumerate()
            .partition::<Vec<_>, _>(|(i, _)| ids.contains(i) != negative);
        Ok(Self {
            long: long.iter().map(|(_, v)| v.0.clone()).collect(),
            rest: rest.iter().map(|(_, v)| v.0.clone()).collect(),
        })
    }

    pub(super) fn pair(
        net: &Network<'_>,
        groups: &[Vec<usize>],
        index: usize,
        spec: &Columns,
    ) -> Answer<[Self; 2]> {
        if spec.common_output {
            let shared = super::community(net, spec.dominant_output);
            let parts = || {
                let (long, rest) = net
                    .root
                    .outputs
                    .keys()
                    .cloned()
                    .partition::<BTreeSet<_>, _>(|k| shared.contains(k));
                let slots = [LONG, BULK]
                    .into_iter()
                    .map(|k| crate::catalog::data().inserters[k].filters)
                    .min()
                    .unwrap_or_default();
                if long.is_empty() || rest.is_empty() || long.len().min(rest.len()) > slots {
                    return Err("共用出料带无法分离所需的物品集合".to_string());
                }
                let split = Self { long, rest };
                if split.capacity(net.root) * 2. * groups.len() as f64 * f64::from(spec.pairs) + EPS
                    < net.root.runs_s
                {
                    return Err("共用出料带的直取臂吞吐不足".to_string());
                }
                Ok(split)
            };
            return Ok([parts()?, parts()?]);
        }
        let banks = groups.len() as f64;
        let mut draw = net
            .direct
            .iter()
            .map(|k| (k.clone(), net.factory.inputs_s[k] / banks))
            .collect::<Rates>();
        for &id in &groups[index] {
            let n = groups.iter().filter(|g| g.contains(&id)).count();
            let (item, op) = net.branches[id];
            draw.insert(item.into(), op.runs_s / n as f64);
        }
        let side = net.root.runs_s / (2. * banks * f64::from(spec.pairs));
        let peak = if spec.balance_feeds {
            net.root.capacity(spec.beacons)
        } else {
            pair_rate(net, spec.beacons, spec.pairs) / 2.
        };
        Ok([
            Self::choose(net.root, &draw, true, side, peak, spec.pairs)?,
            Self::choose(net.root, &draw, false, side, peak, spec.pairs)?,
        ])
    }

    pub(super) fn capacity(&self, op: &Process) -> f64 {
        [(&self.long, LONG), (&self.rest, BULK)]
            .into_iter()
            .map(|(set, name)| {
                let total = set.iter().map(|k| op.outputs[k]).sum();
                let square = set.iter().map(|k| op.outputs[k].powi(2)).sum();
                service(total, square, name).recip()
            })
            .fold(f64::INFINITY, f64::min)
    }

    pub(super) fn install(
        &self,
        b: &mut Board,
        pose: Machine,
        op: &Process,
        reverse: bool,
    ) -> Answer<()> {
        let point = pose.process(b, op)?;
        let dir = pose.direction;
        let mut free = pose
            .footprint()
            .map(|p| p.step(dir, 1))
            .filter(|p| b.get(*p).is_none())
            .collect::<Vec<_>>();
        free.sort();
        if reverse {
            free.reverse();
        }
        if free.len() != 2 || !free.contains(&point) {
            return Err("双臂分料需要两个可用的取料格".into());
        }
        for (at, (name, items, other)) in free.into_iter().zip([
            (LONG, &self.long, &self.rest),
            (BULK, &self.rest, &self.long),
        ]) {
            let id = b.add(name, at, dir ^ 2, filters(items, other))?;
            let arm = &b.entities[id];
            let stroke = arm.stroke().ok_or("出料臂没有取料范围")?;
            if b.get(stroke.pickup.tile).is_none_or(|r| r.pos != pose.pos) {
                return Err("出料臂未触及回收机输出库存".into());
            }
            for item in items {
                b.tag(at, item);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::N;
    use crate::contacts::recycling::extractions;
    use crate::plan::{for_layout, Job};
    use crate::salvage::array::columns::{decode, feeds, proposals, Rack};

    #[test]
    fn opposed_discharge_partitions_the_entire_recipe_across_live_arms() -> Answer<()> {
        let job = Job::parse(include_str!("../../../../examples/fulgora-recovery-1.json"))?;
        let plan = for_layout(&job)?;
        let net = Network::new(&plan)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    let options = proposals(&job, &net, 0);
                    assert!(options
                        .iter()
                        .any(|j| j.floor["recovery_columns"]["common_output"] == true));
                    assert!(options.iter().any(|j| j.floor["recovery_columns"]["split_banks"].is_array()));
                    assert!(options.iter().any(|j| j
                        .floor
                        .get("recovery_contacts")
                        .is_some_and(|m| m == "hybrid")));
                    let groups = (0..net.branches.len()).map(|i| vec![i]).collect::<Vec<_>>();
                    let op = &crate::catalog::data().recipes[&net.root.recipe];
                    for (common, banks) in [(false, None), (true, None), (false, Some(vec![0])), (false, Some(vec![1, 2]))] {
                        let spec = decode(&json!({"pairs":3,"beacons":1,"through_feeds":true,
                    "output_arms":true,"common_output":common,"balance_feeds":true,"split_banks":banks}))?;
                        let mut rack = Rack::default();
                        let (ends, _) =
                            feeds::place(&mut rack, &net, &spec, &groups, net.input_belts())?;
                        assert_eq!(ends.len(), groups.len() + usize::from(common));
                        let mut board = rack.board;
                        for turn in 0..4 {
                            let mut count = 0;
                            let mut covered = 0;
                            for e in board
                                .entities
                                .iter()
                                .filter(|e| e.recipe == net.root.recipe)
                            {
                                count += 1;
                                let mouth = board.get(e.recycler_drop()).ok_or("missing chute")?;
                                if banks.is_some() && mouth.name.ends_with("transport-belt") {
                                    assert_eq!(mouth.d,(crate::board::S+turn)%4);
                                    continue;
                                }
                                covered += 1;
                                let taps =
                                    extractions(&board, e, op, None).ok_or("missing output arm")?;
                                assert_eq!(taps.len(), 2);
                                assert_eq!(
                                    taps.iter().map(|a| a.products.len()).sum::<usize>(),
                                    op.outputs.len()
                                );
                                let far = taps.iter().find(|a| a.arm.name == LONG).unwrap();
                                let near = taps.iter().find(|a| a.arm.name == BULK).unwrap();
                                assert_ne!(far.destination.pos, near.destination.pos);
                                if common {
                                    assert_eq!(far.destination.d, (N + turn) % 4);
                                    assert_eq!(
                                        far.products.iter().copied().collect::<BTreeSet<_>>(),
                                        net.direct.iter().map(String::as_str).collect()
                                    );
                                }
                            }
                            assert_eq!(count, groups.len() * 6);
                            assert_eq!(covered,banks.as_ref().map_or(groups.len(), Vec::len) * 6);
                            let metrics = crate::report::metrics(&board);
                            assert_eq!(metrics["sorting_recyclers"],covered);
                            assert_eq!(metrics["multi_product_recyclers"],count);
                            let preference = crate::report::score(&metrics,"recycler_sorting")?;
                            assert!((preference + 100. * covered as f64 / count as f64).abs()<EPS);
                            board.rotate_cw();
                        }
                    }
                    Ok(())
                })
            })
        })
    }
}
