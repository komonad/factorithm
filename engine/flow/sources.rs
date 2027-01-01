//! Collect adjacent supply pins before allocating long-distance shipments.

use super::*;

// Equal supply and demand multisets admit one straight shipment per pin.
pub(super) fn independent(sources: &[Flow], sinks: &[Flow]) -> bool {
    if sources.len() != sinks.len() {
        return false;
    }
    let rates = |flows: &[Flow]| {
        let mut v = flows.iter().map(|s| s.rate).collect::<Vec<_>>();
        v.sort_by(f64::total_cmp);
        v
    };
    rates(sources)
        .into_iter()
        .zip(rates(sinks))
        .all(|(a, b)| (a - b).abs() <= EPS)
}

/// Split a row of interchangeable collectors into contiguous groups. Each
/// group serves one whole draw. The lower bound is the minimum withdrawal
/// needed to keep the residue within disposal capacity.
fn dedicated(
    count: usize,
    targets: &[&Flow],
    limits: &std::ops::RangeInclusive<f64>,
) -> Option<Vec<usize>> {
    let (&low, &high) = (limits.start(), limits.end());
    if low <= EPS || high < low || targets.len() < 2 || count < targets.len() {
        return None;
    }
    let mut lower = 0;
    let mut upper = 0;
    let mut counts = Vec::with_capacity(targets.len());
    for sink in targets {
        let min = ((sink.rate - EPS) / high).ceil().max(1.) as usize;
        let max = (((sink.rate + EPS) / low).floor() as usize).min(count);
        if min > max {
            return None;
        }
        lower += min;
        upper += max;
        counts.push((min, max));
    }
    if !(lower..=upper).contains(&count) {
        return None;
    }
    let total = targets.iter().map(|f| f.rate).sum::<f64>();
    let mut share = 0.;
    let mut used = 0;
    let mut result = Vec::with_capacity(targets.len());
    for (sink, (min, max)) in targets.iter().zip(counts) {
        lower -= min;
        upper -= max;
        share += sink.rate * count as f64 / total;
        let next = (share.round() as usize).clamp(
            (used + min).max(count.saturating_sub(upper)),
            (used + max).min(count - lower),
        );
        result.push(next - used);
        used = next;
    }
    Some(result)
}

/// Each group joins adjacent collectors to consecutive consumers on one belt.
/// Each extra group saves a merge and a fork. At equal group counts, prefer
/// smaller deviations from the average withdrawal per collector.
fn grouped(
    count: usize,
    targets: &[&Flow],
    limits: &std::ops::RangeInclusive<f64>,
    cap: f64,
) -> Option<Vec<(usize, usize)>> {
    let (&low, &high) = (limits.start(), limits.end());
    if low <= EPS || high < low || targets.len() < 2 || count < 2 {
        return None;
    }
    let mut sums = vec![0.];
    for v in targets {
        sums.push(sums.last().unwrap() + v.rate);
    }
    let total = sums[targets.len()];
    // A prefix ends at (sinks, sources). At that cut only the score of
    // the best prefix matters since every collector has the same bounds.
    #[derive(Clone, Default)]
    struct Prefix {
        groups: usize,
        deviation: f64,
        previous: (usize, usize),
    }
    let mut states = vec![std::collections::BTreeMap::new(); targets.len() + 1];
    states[0].insert(0usize, Prefix::default());
    for j in 1..=targets.len() {
        let (before, after) = states.split_at_mut(j);
        for i in (0..j).rev() {
            let q = sums[j] - sums[i];
            if q > cap + EPS {
                break;
            }
            let min = ((q - EPS) / high).ceil().max(1.) as usize;
            let max = (((q + EPS) / low).floor() as usize).min(count);
            for (&start, prefix) in &before[i] {
                for width in min..=max.min(count - start) {
                    let end = start + width;
                    let rest = (count - end) as f64;
                    let left = total - sums[j];
                    if left < low * rest - EPS || left > high * rest + EPS {
                        continue;
                    }
                    let error = q / width as f64 - total / count as f64;
                    let groups = prefix.groups + 1;
                    let deviation = prefix.deviation + error * error * width as f64;
                    let best = after[0].entry(end).or_default();
                    if groups > best.groups || (groups == best.groups && deviation < best.deviation)
                    {
                        *best = Prefix {
                            groups,
                            deviation,
                            previous: (i, start),
                        };
                    }
                }
            }
        }
    }
    let mut cursor = (targets.len(), count);
    let mut groups = Vec::new();
    while cursor.0 > 0 {
        let (i, start) = states[cursor.0].get(&cursor.1)?.previous;
        groups.push((cursor.1 - start, cursor.0 - i));
        cursor = (i, start);
    }
    groups.reverse();
    (groups.len() > 1).then_some(groups)
}

fn cut(sources: &[Flow], target: i32, lane: f64) -> usize {
    let total = sources.iter().map(|v| v.rate).sum::<f64>();
    let mut left = 0.;
    let mut best = None;
    for i in 1..sources.len() {
        left += sources[i - 1].rate;
        let right = total - left;
        let a = sources[i - 1].pin.p.0;
        let b = sources[i].pin.p.0;
        let dist = (target - target.clamp(a.min(b), a.max(b))).abs();
        let key = (
            left.max(right) > lane + EPS,
            dist,
            i.abs_diff(sources.len() / 2),
            i,
        );
        if best.is_none_or(|k| key < k) {
            best = Some(key);
        }
    }
    best.unwrap().3
}

pub(super) struct Pool {
    ordered: Vec<Flow>,
    split: usize,
    target: i32,
}

/// A shared two-input splitter lets a draw use spare material on either
/// trunk. Both source and demand partitions must fit before releasing any
/// dedicated draws. A split across several shelf heights is allowed.
pub(super) fn pool(k: &str, sources: &[Flow], sinks: &[Flow]) -> Option<Pool> {
    if sources.len() < 3 {
        return None;
    }
    let cap = data().belt_rate(k);
    if sources.iter().map(|s| s.rate).sum::<f64>() <= cap + EPS
        && sources
            .iter()
            .map(|s| s.pin.p.1)
            .collect::<BTreeSet<_>>()
            .len()
            <= 2
    {
        return None;
    }
    partition(k, sinks)?;
    let mut targets = sinks.iter().map(|s| s.pin.p.0).collect::<Vec<_>>();
    let i = targets.len() / 2;
    let target = *targets.select_nth_unstable(i).1;
    let mut ordered = sources.to_owned();
    ordered.sort_by_key(|s| s.pin.p);
    let split = cut(&ordered, target, cap);
    let (a, b) = ordered.split_at(split);
    if [a, b]
        .iter()
        .any(|v| v.iter().map(|s| s.rate).sum::<f64>() > cap + EPS)
    {
        return None;
    }
    Some(Pool {
        ordered,
        split,
        target,
    })
}

impl Hubs<'_> {
    fn gather_pair(&mut self, k: &str, sources: &[Flow], target: i32) -> Answer<Flow> {
        if let [single] = sources {
            return Ok(single.clone());
        }
        let mid = cut(sources, target, data().belt_rate(k) * 0.5);
        let left = self.gather_pair(k, &sources[..mid], target)?;
        let right = self.gather_pair(k, &sources[mid..], target)?;
        let lanes = left.rate.max(right.rate) <= data().belt_rate(k) * 0.5 + EPS;
        let a = left.pin.next();
        let z = right.pin.next();
        let center = P(target.clamp(a.0.min(z.0), a.0.max(z.0)), (a.1 + z.1) / 2);
        let d = if a.1 == z.1 {
            left.pin.d
        } else if target < center.0 {
            W
        } else {
            E
        };
        let node = self.junction(Pin::new(center, d), [a, z], false, lanes)?;
        for (input, to) in [&left, &right].into_iter().zip(node.pair) {
            self.links.push(Link {
                item: k.into(),
                rate: input.rate,
                from: input.pin,
                to,
            });
        }
        Ok(Flow {
            name: k.into(),
            pin: node.trunk,
            rate: left.rate + right.rate,
        })
    }
    pub(super) fn grouped_draws(
        &mut self,
        k: &str,
        sources: &mut Vec<Flow>,
        sinks: &[Flow],
        limits: &std::ops::RangeInclusive<f64>,
        connected: bool,
    ) -> Answer<Option<Vec<Shipment>>> {
        let mut order: Vec<_> = (0..sinks.len()).collect();
        order.sort_by_key(|&i| sinks[i].pin.p.0);
        let targets: Vec<_> = order.iter().map(|&i| &sinks[i]).collect();
        let cap = data().belt_rate(k);
        let Some(counts) = dedicated(sources.len(), &targets, limits)
            .map(|v| v.into_iter().map(|n| (n, 1)).collect())
            .or_else(|| grouped(sources.len(), &targets, limits, cap))
        else {
            return Ok(None);
        };
        let supply = sources.iter().map(|v| v.rate).sum::<f64>();
        let demand = sinks.iter().map(|v| v.rate).sum::<f64>();
        if (supply - demand).abs() > EPS {
            return Err(format!("{} 的端口供需不平衡", label(k)));
        }
        if connected && counts.len() > 2 && supply > cap + EPS {
            return Ok(None);
        }
        sources.sort_by_key(|v| v.pin.p.0);
        let mut origins = sources.as_mut_slice();
        let mut draws = order.as_slice();
        let mut trunks = Vec::with_capacity(counts.len());
        let mut ships = Vec::with_capacity(sinks.len());
        for (n, m) in counts {
            let (group, remaining) = origins.split_at_mut(n);
            let (served, pending) = draws.split_at(m);
            let target = sinks[served[m / 2]].pin.p.0;
            let rate = served.iter().map(|&i| sinks[i].rate).sum::<f64>() / n as f64;
            for src in group.iter_mut() {
                src.rate = rate;
            }
            let trunk = self.gather_pair(k, group, target)?;
            for &z in served {
                ships.push(Shipment {
                    a: trunks.len(),
                    z,
                    q: sinks[z].rate,
                    start: trunk.pin,
                    end: sinks[z].pin,
                });
            }
            trunks.push(trunk);
            origins = remaining;
            draws = pending;
        }
        ships.sort_by_key(|s| s.z);
        *sources = trunks;
        Ok(Some(ships))
    }

    pub(super) fn gather(
        &mut self,
        k: &str,
        mut sources: Vec<Flow>,
        sinks: &[Flow],
        pool: Option<Pool>,
    ) -> Answer<Vec<Flow>> {
        if let Some(Pool {
            ordered,
            split,
            target,
        }) = pool
        {
            let (a, b) = ordered.split_at(split);
            return Ok(vec![
                self.gather_pair(k, a, target)?,
                self.gather_pair(k, b, target)?,
            ]);
        }
        if sources.is_empty() || sinks.is_empty() {
            return Ok(sources);
        }
        sources.sort_by_key(|f| (f.pin.p.1, f.pin.p.0));
        let mut targets = sinks.iter().collect::<Vec<_>>();
        targets.sort_by_key(|v| v.pin.p.0);
        let cap = data().belt_rate(k);
        let mut result = Vec::new();
        let mut load = 0.;
        for side in sources.chunk_by(|a, b| a.pin.p.1 == b.pin.p.1) {
            let rate = side.iter().map(|v| v.rate).sum::<f64>();
            let n = ((rate / cap - EPS).ceil().max(1.) as usize).min(side.len());
            for group in side.chunks(side.len().div_ceil(n)) {
                if group.iter().map(|v| v.rate).sum::<f64>() > cap + EPS {
                    result.extend_from_slice(group);
                    continue;
                }
                let half = load + group.iter().map(|v| v.rate).sum::<f64>() / 2.;
                let mut q = 0.;
                let x = targets
                    .iter()
                    .find(|v| {
                        q += v.rate;
                        q >= half
                    })
                    .unwrap_or(targets.last().unwrap())
                    .pin
                    .p
                    .0;
                // When the last merge requires a splitter and the next
                // fork needs both outputs, one 2×2 exchange serves both.
                if group.len() == sources.len() && group.len() > 1 && sinks.len() > 1 {
                    let cut_at = cut(group, x, cap / 2.);
                    let (a, b) = group.split_at(cut_at);
                    let over_lane =
                        |s: &[Flow]| s.iter().map(|v| v.rate).sum::<f64>() > cap / 2. + EPS;
                    if over_lane(a) || over_lane(b) {
                        return Ok(vec![self.gather_pair(k, a, x)?, self.gather_pair(k, b, x)?]);
                    }
                }
                let trunk = self.gather_pair(k, group, x)?;
                load += trunk.rate;
                result.push(trunk);
            }
        }
        Ok(result)
    }
}
/// An active second input lets either supply cover a temporary deficit on
/// either output. A fork followed by a lane merge would isolate one route.
fn partition(k: &str, sinks: &[Flow]) -> Option<(Vec<usize>, [f64; 2])> {
    let cap = data().belt_rate(k);
    let total = sinks.iter().map(|s| s.rate).sum::<f64>();
    let mut ids: Vec<_> = (0..sinks.len()).collect();
    ids.sort_by_key(|&i| sinks[i].pin.p);
    let mut left = 0.;
    let mut best = None;
    for split in 1..ids.len() {
        left += sinks[ids[split - 1]].rate;
        let right = total - left;
        if left.max(right) > cap + EPS {
            continue;
        }
        let loss = (left - right).abs();
        if best.is_none_or(|(_, d, _)| loss < d) {
            best = Some((split, loss, [left, right]));
        }
    }
    let (i, _, rates) = best?;
    Some((ids[..i].to_vec(), rates))
}

// A branch with its own producer can consume more shared stock than its
// residual draw. Protect the other branch when it needs over half the supply.
fn preferred_output(
    sinks: &[Flow],
    left: &[usize],
    rates: [f64; 2],
    supplemented: &BTreeSet<P>,
) -> Option<usize> {
    let mut backup = [false; 2];
    for (i, flow) in sinks.iter().enumerate() {
        if supplemented.contains(&flow.pin.p) {
            backup[usize::from(!left.contains(&i))] = true;
        }
    }
    (0..2).find(|&i| !backup[i] && backup[1 - i] && rates[i] > rates[1 - i] + EPS)
}

/// A fork can supply both a lane merge and exclusive consumers. If the
/// merge has first access to recovered stock on the near lane it can
/// consume the other branch's allocation before its local line drains.
fn priority(
    board: &Board,
    links: &[Link],
    sinks: &[Flow],
    left: &[usize],
    rates: [f64; 2],
    supplemented: &BTreeSet<P>,
) -> Option<usize> {
    let mut independent = [0.; 2];
    let mut overdraw = [0.; 2];
    let mut mixed = [0.; 2];
    let mut balanced = [true; 2];
    for (i, sink) in sinks.iter().enumerate() {
        let side = usize::from(!left.contains(&i));
        if let Some(excess) = lanes::excess(board, links, sink) {
            overdraw[side] += excess;
        } else if !supplemented.contains(&sink.pin.p) {
            independent[side] += sink.rate;
        } else if let Some(draw) = lanes::shared_draw(board, links, sink) {
            mixed[side] += draw;
        } else {
            balanced[side] = false;
        }
    }
    for i in 0..2 {
        if independent[i] > EPS && independent[1 - i] <= EPS && overdraw[1 - i] > EPS {
            // A local producer can already protect this branch. Giving it
            // priority twice starves the larger lane on the opposite side.
            if balanced[i] && mixed[i] > EPS
                && independent[i] + mixed[i] <= (rates[0] + rates[1]) * 0.5 + EPS
            {
                return None;
            }
            return Some(i);
        }
    }
    preferred_output(sinks, left, rates, supplemented)
}

impl Hubs<'_> {
    pub(super) fn exchange(
        &mut self,
        k: &str,
        sources: &mut [Flow],
        sinks: &[Flow],
        supplemented: &BTreeSet<P>,
        fixed: &[Link],
    ) -> Answer<Option<Vec<Shipment>>> {
        let [a, b] = sources else { return Ok(None) };
        let Some((left, rates)) = partition(k, sinks) else {
            return Ok(None);
        };
        lanes::align(self.b, &mut self.links, [a, b], sinks);
        let p = a.pin.next();
        let q = b.pin.next();
        let mid = P((p.0 + q.0) / 2, (p.1 + q.1) / 2);
        let targets = [0, 1].map(|n| {
            let mut v = sinks
                .iter()
                .enumerate()
                .filter(|(idx, _)| usize::from(!left.contains(idx)) == n)
                .map(|(_, s)| s.pin.before())
                .collect::<Vec<_>>();
            v.sort();
            v[v.len() / 2]
        });
        let node = self.junction(Pin::new(mid, a.pin.d), targets, true, false)?;
        if let Some(index) = priority(self.b, fixed, sinks, &left, rates, supplemented) {
            let side = if node.pair[index].p == node.trunk.p {
                "left"
            } else {
                "right"
            };
            let owner = self.b.occ[&node.trunk.p];
            self.b.entities[owner].attrs["output_priority"] = json!(side);
        }
        let back = node.close.unwrap();
        self.b.reserved.remove(&back);
        self.guard.insert(back);
        self.guard.insert(back.step(node.d, -1));
        let mut inlets = node.pair;
        if p.distance(inlets[0].before()) + q.distance(inlets[1].before())
            > p.distance(inlets[1].before()) + q.distance(inlets[0].before())
        {
            inlets.swap(0, 1)
        }
        for (v, pin) in sources.iter().zip(inlets) {
            self.links.push(Link {
                from: v.pin,
                to: pin,
                item: k.into(),
                rate: v.rate,
            });
        }
        for (i, src) in sources.iter_mut().enumerate() {
            src.pin = node.pair[i];
            src.rate = rates[i];
        }
        Ok(Some(
            sinks
                .iter()
                .enumerate()
                .map(|(z, end)| {
                    let a = usize::from(!left.contains(&z));
                    Shipment {
                        a,
                        z,
                        q: end.rate,
                        start: sources[a].pin,
                        end: end.pin,
                    }
                })
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staggered_sources_can_share_one_capacity_checked_exchange() -> Answer<()> {
        let name = "iron-plate";
        let cap = data().belt_rate(name);
        let rows = [P(10, 35), P(27, 31), P(43, 33), P(58, 35), P(70, 33)];
        let supply = rows.map(|p| Flow::new(name, 0.28 * cap, p, N));
        let sink = [0.33, 0.37, 0.34, 0.36]
            .into_iter()
            .enumerate()
            .map(|(i, q)| Flow::new(name, q * cap, P(12 + i as i32 * 16, 3), N))
            .collect::<Vec<_>>();
        let pool = pool(name, &supply, &sink).unwrap();
        let (a, b) = pool.ordered.split_at(pool.split);
        for side in [a, b] {
            assert!(side.iter().map(|s| s.rate).sum::<f64>() <= cap + EPS);
        }
        let mut bus = Bus::default();
        let mut board = Board::default();
        for src in &supply {
            board.belt(src.pin.p, N)?;
            bus.add(src.clone(), P::default(), true);
        }
        for z in &sink {
            board.belt(z.pin.p, N)?;
            bus.add(z.clone(), P::default(), false);
        }
        bus.draw_limits.insert(name.into(), 0.20 * cap..=0.40 * cap);
        let links = distributed(bus, &mut board, P(82, 42), &[])?;
        let output = |p| {
            links
                .iter()
                .filter(|l| l.from.p == p)
                .map(|l| l.rate)
                .sum::<f64>()
        };
        for src in &supply {
            assert!((output(src.pin.p) - src.rate).abs() < EPS);
        }
        assert!(board
            .entities
            .iter()
            .filter(|e| e.name.ends_with("splitter"))
            .any(|e| {
                let trunk = e.tiles().collect::<BTreeSet<_>>();
                links.iter().filter(|l| trunk.contains(&l.to.p)).count() == 2
                    && links.iter().filter(|l| trunk.contains(&l.from.p)).count() == 2
            }));
        Ok(())
    }

    #[test]
    fn local_lane_orientation_controls_access_to_the_exclusive_tap() {
        let k = "iron-plate";
        let rate = data().belt_rate(k);
        let origin = P(10, 6);
        let inputs = [
            Flow::new(k, rate * 0.4, origin, S),
            Flow::new(k, rate * 0.12, P(16, 2), E),
            Flow::new(k, rate * 0.09, P(24, 6), E),
        ];
        let supplemental = BTreeSet::from([inputs[1].pin.p]);
        let target = P(18, 10);
        let links = [
            Link {
                item: k.into(),
                from: Pin::new(P(10, 9), N),
                to: Pin::new(origin, N),
                rate: rate * 0.4,
            },
            Link {
                item: k.into(),
                from: Pin::new(origin, E),
                to: Pin::new(target, E),
                rate: rate * 0.8,
            },
        ];
        for (face, index) in [(N, 1), (S, 0)] {
            let mut b = Board::default();
            b.belt(origin, E).unwrap();
            b.belt(target, E).unwrap();
            b.add(BULK, target.step(face, 1), face ^ 2, json!({}))
                .unwrap();
            let rates = [rate * 0.4, rate * 0.21];
            assert_eq!(
                priority(&b, &links, &inputs, &[0], rates, &supplemental),
                Some(index)
            );
            assert_eq!(
                priority(
                    &b,
                    &links,
                    &inputs,
                    &[1, 2],
                    [rates[1], rates[0]],
                    &supplemental
                ),
                Some(1 - index)
            );
        }
    }

    #[test]
    fn upstream_fairness_accounts_for_the_downstream_merge() -> Answer<()> {
        let k = "iron-plate";
        let rate = data().belt_rate(k);
        let mut board = Board::default();
        let pin = P(4, 3);
        let end = P(8, 3);
        let join = P(5, 9);
        board.belt(pin, E)?;
        board.belt(end, E)?;
        board.add(BULK, end.step(N, 1), S, json!({}))?;
        let mixer = board.add("turbo-splitter", join, E, json!({}))?;
        let sinks = [
            Flow::new(k, 0.4 * rate, pin, S),
            Flow::new(k, 0.12 * rate, join, E),
            Flow::new(k, 0.09 * rate, P(5, 13), E),
        ];
        let feeds = BTreeSet::from([join]);
        let fixed = [
            Link { item: k.into(), from: Pin::new(P(4, 6), N), to: Pin::new(pin, N), rate: 0.4 * rate },
            Link { item: k.into(), from: Pin::new(pin, E), to: Pin::new(end, E), rate: 0.8 * rate },
            Link { item: k.into(), from: Pin::new(P(2, 8), E), to: Pin::new(join.step(N, 1), E), rate: 0.2 * rate },
        ];
        let side = |b: &Board| priority(b, &fixed, &sinks, &[0], [0.4 * rate, 0.21 * rate], &feeds);
        assert_eq!(side(&board), None);
        board.entities[mixer].attrs["input_priority"] = json!("right");
        assert_eq!(side(&board), Some(1));
        Ok(())
    }

    #[test]
    fn shared_supply_protects_the_larger_draw_without_a_local_producer() {
        let sinks =
            [(9, 22.), (13, 73.), (16, 29.)].map(|(x, q)| Flow::new("stone", q, P(x, 1), N));
        let ports = |v: &[usize]| v.iter().map(|&i| sinks[i].pin.p).collect();
        assert_eq!(
            preferred_output(&sinks, &[0], [22., 102.], &ports(&[0])),
            Some(1)
        );
        assert_eq!(
            preferred_output(&sinks, &[1, 2], [102., 22.], &ports(&[0])),
            Some(0)
        );
        for s in [ports(&[]), ports(&[2]), ports(&[0, 1])] {
            assert_eq!(preferred_output(&sinks, &[0], [22., 102.], &s), None);
        }
    }

    #[test]
    fn exchange_requires_two_legal_cuts() {
        let k = "iron-plate";
        let row = |i, q| Flow::new(k, q * data().belt_rate(k), P(i, 10), N);
        let uneven = [row(1, 0.6), row(4, 0.6), row(7, 0.6)];
        let paired = [row(2, 0.9), row(3, 0.9)];
        let split = [row(2, 0.6), row(5, 0.4), row(8, 0.8)];
        assert!(pool(k, &uneven, &paired).is_none());
        assert!(pool(k, &split, &uneven).is_none());
        assert!(pool(k, &split, &paired).is_some());
    }

    #[test]
    fn independent_routes_require_a_bijection_of_rates() {
        let supply = |q| Flow::new("stone", q, P(0, 0), E);
        let pins = [supply(24.), supply(34.), supply(34.)];
        assert!(independent(&pins, &[supply(34.), supply(34.), supply(24.)]));
        assert!(!independent(
            &pins,
            &[supply(34.), supply(29.), supply(29.)]
        ));
        assert!(!independent(&pins, &[supply(58.), supply(34.)]));
    }

    #[test]
    fn supply_cut_prefers_two_lanes_then_the_nearest_gap() {
        let sources = [0, 1, 2, 3].map(|x| Flow::new("stone", 45., P(x, 0), N));
        assert_eq!(cut(&sources, 5, 120.), 2);
        assert_eq!(cut(&sources, 5, 140.), 3);
        assert_eq!(cut(&sources, -3, 140.), 1);
    }

    #[test]
    fn collector_counts_respect_each_draw_and_leave_enough_for_the_suffix() {
        let taps = [40., 100., 40.].map(|q| Flow::new("iron-plate", q, P(0, 0), E));
        let ports = taps.iter().collect::<Vec<_>>();
        assert_eq!(dedicated(6, &ports, &(20.0..=40.0)), Some(vec![1, 4, 1]));
        assert_eq!(dedicated(5, &ports, &(20.0..=40.0)), Some(vec![1, 3, 1]));
        assert_eq!(dedicated(4, &ports, &(20.0..=40.0)), None);
        assert_eq!(dedicated(6, &ports, &(32.0..=40.0)), None);
        assert_eq!(dedicated(5, &ports, &(41.0..=45.0)), None);
    }

    #[test]
    fn grouped_draws_preserve_the_belt_capacity_and_per_collector_limits() {
        let flows = [8., 28., 44., 75., 45.].map(|q| Flow::new("stone", q, P(0, 0), N));
        let taps = flows.iter().collect::<Vec<_>>();
        let limits = 39.0..=41.0;
        assert_eq!(grouped(5, &taps, &limits, 120.), Some(vec![(2, 3), (3, 2)]));
        assert_eq!(grouped(5, &taps, &limits, 119.), None);
        assert_eq!(grouped(4, &taps, &limits, 240.), None);
        assert_eq!(grouped(6, &taps, &limits, 240.), None);
    }

    #[test]
    fn two_groups_of_small_consumers_need_only_one_fork_each() -> Answer<()> {
        let k = "stone";
        let mut b = Board::default();
        let mut bus = Bus::default();
        for x in [15, 45] {
            let p = P(x, 35);
            b.belt(p, N)?;
            bus.add(Flow::new(k, 50., p, N), P(0, 0), true);
        }
        for (x, rate) in [(50, 28.), (10, 20.), (40, 20.), (20, 32.)] {
            let p = P(x, 3);
            b.belt(p, N)?;
            bus.add(Flow::new(k, rate, p, N), P(0, 0), false);
        }
        bus.draw_limits.insert(k.into(), 45.0..=55.0);
        let links = distributed(bus, &mut b, P(60, 40), &[])?;
        for (x, rate) in [(15, 52.), (45, 48.)] {
            let link = links.iter().find(|l| l.from.p == P(x, 35)).unwrap();
            assert!((link.rate - rate).abs() < EPS);
        }
        assert_eq!(
            b.entities
                .iter()
                .filter(|e| e.name.ends_with("splitter"))
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn flexible_ports_serve_whole_draws_within_residue_and_pickup_bounds() -> Answer<()> {
        let k = "iron-plate";
        let cap = data().belt_rate(k);
        for (flexible, splitters) in [(false, 1), (true, 0)] {
            let mut b = Board::default();
            let mut bus = Bus::default();
            let origins = [10, 20, 30, 40, 50].map(|x| P(x, 35));
            for p in origins {
                b.belt(p, N)?;
                bus.add(Flow::new(k, cap * 0.18, p, N), P(0, 0), true);
            }
            for (x, part) in [(10, 0.74), (45, 0.16)] {
                let p = P(x, 3);
                b.belt(p, N)?;
                bus.add(Flow::new(k, cap * part, p, N), P(0, 0), false);
            }
            if flexible {
                bus.draw_limits.insert(k.into(), cap * 0.16..=cap * 0.20);
            }
            let links = distributed(bus, &mut b, P(60, 40), &[])?;
            assert_eq!(
                b.entities
                    .iter()
                    .filter(|e| e.name.ends_with("splitter"))
                    .count(),
                splitters
            );
            let supplied = links
                .iter()
                .filter(|l| origins.contains(&l.from.p))
                .map(|l| l.rate)
                .collect::<Vec<_>>();
            assert_eq!(supplied.len(), 5);
            assert!((supplied.iter().sum::<f64>() - cap * 0.90).abs() < EPS);
            if flexible {
                assert!(links.iter().any(|l| l.from.p == P(50, 35)
                    && l.to.p == P(45, 3)
                    && (l.rate - cap * 0.16).abs() < EPS));
                assert!(supplied
                    .iter()
                    .all(|&q| (cap * 0.16..=cap * 0.20).contains(&q)));
            }
        }
        Ok(())
    }
}
