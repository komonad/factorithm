//! A stationary wagon combines automatic drops without a common belt.
//! Every open slot has a filter. The accepting set covers every possible
//! product, including infrequent co-products of a probabilistic recipe.
use super::*;
use crate::inserters::{belt_service, hand_capacity};
use crate::synthesis::Block as Processor;

fn berth(board: &mut Board, demand: &Map<usize>) -> Option<()> {
    let car = stock::car(P(0, 0), S, demand)?;
    for y in [-1, 1] {
        let mut rail = Entity::new("straight-rail", P(0, y), N, json!({}));
        // The stock collision footprint includes both supporting segments.
        rail.size = P(0, 0);
        board.insert(rail).ok()?;
    }
    board.insert(car).ok()?;
    Some(())
}

fn discharge(board: &mut Board, loc: P, op: &Process) -> Option<()> {
    Machine::outlets(loc, E)
        .filter(|m| {
            board
                .get(m.drop_tile())
                .is_some_and(|e| e.name == stock::CAR)
        })
        .min_by_key(|m| m.drop_tile().1.abs())?
        .process(board, op)
        .ok()?;
    Some(())
}

pub(in crate::salvage::array) fn combine(
    job: &Job,
    origin_count: usize,
    k: &str,
    op: &Process,
    needed: &Rates,
) -> Option<Processor> {
    if origin_count < 2
        || !job.inserters.contains(STACK)
        || !job.inserters.contains(BULK)
        || !job.rules().allowed(stock::CAR, &job.surface)
        || !job.rules().allowed("straight-rail", &job.surface)
        || op.runs_s > job.rules().belt_rate(k) + EPS
    {
        return None;
    }
    let intake = belt_service(BULK, k, true, hand_capacity(BULK).min(job.rules().stack(k)));
    let count =
        (op.runs_s / (intake.min(op.capacity(0)) * job.utilization.min(0.92))).ceil() as i32;
    if !(2..=3).contains(&count) || count as usize > origin_count {
        return None;
    }
    let mut inventory = Map::new();
    let mut main = Vec::new();
    let mut residues = Rates::new();
    for (item, &amount) in &op.outputs {
        let q = op.runs_s * amount;
        let speed = super::super::contacts::single_capacity(item) * job.utilization.min(0.92);
        if !(speed > 0.) {
            return None;
        }
        let n = (q / speed).ceil().max(1.) as usize;
        if n > 4 {
            return None;
        }
        let hand = hand_capacity(STACK);
        inventory.insert(
            item.clone(),
            n * hand + (amount.ceil() as usize) * count as usize,
        );
        if let Some(rate) = needed.get(item) {
            if (q - rate).abs() > EPS {
                return None;
            }
            for _ in 0..n {
                main.push((item, *rate / n as f64));
            }
        } else {
            if n != 1 {
                return None;
            }
            residues.insert(item.clone(), q);
        }
    }
    if main.is_empty() || residues.len() > 1 || main.len() + residues.len() > 5 {
        return None;
    }
    let mut block = Processor::new("recovery", 0);
    let b = &mut block.cell.board;
    berth(b, &inventory)?;
    let top = 1 - count;
    for n in 0..count {
        let y = top + 2 * n;
        discharge(b, P(-3, y), op)?;
        b.add(BULK, P(-6, y - 1), W, json!({})).ok()?;
        b.tag(P(-6, y - 1), k);
    }
    let first = P(-8, top - 1);
    b.belt(first, E).ok()?;
    for y in top - 1..count - 1 {
        let p = P(-7, y);
        b.belt(p, S).ok()?;
        b.tag(p, k);
    }
    b.reserved.insert(P(-7, count - 1));
    let mut contacts = Vec::new();
    if main.len() > 2 {
        return None;
    }
    for ((item, rate), (y, dir)) in main.into_iter().zip([(-1, N), (1, S)]) {
        let arm = P(1, y);
        b.add(STACK, arm, W, filter(item)).ok()?;
        b.tag(arm, item);
        b.belt(P(2, y), dir).ok()?;
        contacts.push((item, rate, Pin::new(P(2, y), dir)));
    }
    let row = 0;
    if let Some((item, _)) = residues.first_key_value() {
        let hand = P(1, row);
        b.add(STACK, hand, W, filter(item)).ok()?;
        b.tag(hand, item);
        b.belt(P(2, row), E).ok()?;
        b.tag(P(2, row), item);
        let mut sinks = Sinks::with_pitch(11);
        sinks.prepare(&residues, job).ok()?;
        sinks.install(b, P(3, row), &residues, &residues).ok()?;
        for e in &b.entities {
            if e.emits_belt() && e.pos.0 >= 3 {
                for tile in e.tiles() {
                    let end = tile.step(e.d, 1);
                    if !b.occ.contains_key(&end) {
                        b.reserved.insert(end);
                    }
                }
            }
        }
    }
    if contacts
        .iter()
        .any(|(_, _, p)| b.get(p.next()).is_some() || b.reserved.contains(&p.next()))
    {
        return None;
    }
    block.inlet(k, op.runs_s, Pin::new(first, E), true);
    for (item, rate, pin) in contacts {
        block.outlet(item, rate, pin);
    }
    block.finish().ok()
}

/// Give the long faces to two families of automatic chutes. The ends
/// serve full-rate products. Split a partial draw before joining its
/// overflow to the common residual lane.
/// A filtered hand can carry only one of the arriving materials per
/// swing. Approximate the mean run of like arrivals by a truncated
/// geometric distribution, then charge the measured swing and drop time.
fn mixed_outlet(rates: &[f64], hand: usize, direct: f64, belt: f64) -> f64 {
    let total = rates.iter().sum::<f64>();
    if total <= EPS || hand == 0 || direct <= EPS || belt <= EPS {
        return 0.;
    }
    let same = rates.iter().map(|q| (q / total).powi(2)).sum::<f64>();
    let batch = (0..hand).fold(0., |n, _| 1. + same * n);
    let swing = hand as f64 / direct;
    let deposit = (1. / belt - 1. / direct).max(0.);
    batch / (swing + batch * deposit)
}

/// The production outlet uses the open end of the wagon. Two independent
/// hands feed the return belt so a short stack cannot hold the other item.
fn divided(b: &mut Board, items: &[String], out: &str) -> Option<()> {
    for (i, k) in items.iter().enumerate() {
        let p = P(1, 1 + i as i32);
        b.add(STACK, p, W, filter(k)).ok()?;
        b.tag(p, k);
    }
    b.belt(P(2, 2), N).ok()?;
    b.tag(P(2, 2), &items[1]);
    let p = P(0, 3);
    b.add(STACK, p, N, filter(out)).ok()?;
    b.tag(p, out);
    for (p, d) in [(P(0, 4), E), (P(1, 4), N), (P(1, 3), E), (P(2, 3), E)] {
        b.belt(p, d).ok()?;
        b.tag(p, out);
    }
    Some(())
}

pub(in crate::salvage::array) fn shared(
    job: &Job,
    net: &Network<'_>,
) -> Option<(Processor, Vec<usize>)> {
    if !job.inserters.contains(STACK)
        || !job.inserters.contains(BULK)
        || !job.rules().allowed(stock::CAR, &job.surface)
        || !job.rules().allowed("straight-rail", &job.surface)
    {
        return None;
    }
    let mut feeds = net
        .branches
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| p.outputs.len() > 1)
        .map(|(i, &(k, op))| {
            let rate = belt_service(BULK, k, true, hand_capacity(BULK).min(job.rules().stack(k)));
            let n =
                (op.runs_s / (op.capacity(0).min(rate) * job.utilization.min(0.92))).ceil() as i32;
            (n, i, k, op)
        })
        .collect::<Vec<_>>();
    if feeds.len() != 2 {
        return None;
    }
    feeds.sort_by_key(|q| std::cmp::Reverse(q.0));
    if !(1..=3).contains(&feeds[0].0) || !(1..=2).contains(&feeds[1].0) {
        return None;
    }
    let mut rates = Rates::new();
    let mut slots = Map::new();
    for &(count, _, _, op) in &feeds {
        for (k, &yield_each) in &op.outputs {
            *rates.entry(k.clone()).or_default() += yield_each * op.runs_s;
            *slots.entry(k.clone()).or_default() += count as usize * yield_each.ceil() as usize;
        }
    }
    let mut direct = Vec::new();
    let mut partial = None;
    let mut mix = Rates::new();
    let mut discard = Vec::new();
    let allowance = job.utilization.min(0.92);
    for (k, &supply) in &rates {
        let q = net.factory.inputs_s.get(k).copied().unwrap_or_default();
        let limit = super::super::contacts::single_capacity(k) * allowance;
        if q > supply + EPS || limit <= EPS {
            return None;
        }
        let pickups = (supply / limit).ceil() as usize;
        *slots.get_mut(k)? += pickups * hand_capacity(STACK);
        if (supply - q).abs() <= EPS {
            if pickups > 3 {
                return None;
            }
            for _ in 0..pickups {
                direct.push((k, q / pickups as f64));
            }
        } else {
            if pickups > 1 {
                return None;
            }
            mix.insert(k.clone(), supply - q);
            if q > EPS {
                if partial.replace((k, q)).is_some() {
                    return None;
                }
            } else {
                discard.push(k.clone());
            }
        }
    }
    // A stack hand waits for a complete stack of its held item. Co-products
    // sharing a hand must be able to drain an incomplete stack independently.
    let residue_arm = if discard.len() > 1 { BULK } else { STACK };
    let residue_rate = crate::inserters::throughput(residue_arm, "extract").min(
        super::super::super::production::lane_rate()
            * if residue_arm == STACK {
                crate::inserters::stack_height() as f64
            } else {
                1.
            },
    );
    let rates_s = discard.iter().map(|k| rates[k]).collect::<Vec<_>>();
    let demand = rates_s.iter().sum::<f64>();
    let mixed = mixed_outlet(
        &rates_s,
        hand_capacity(residue_arm),
        crate::inserters::throughput(residue_arm, "direct"),
        residue_rate,
    );
    let split = discard.len() == 2
        && direct.len() < 4
        && demand > mixed * allowance
        && demand
            <= super::super::super::production::lane_rate()
                * crate::inserters::stack_height() as f64
                * allowance
        && discard
            .iter()
            .all(|k| rates[k] <= crate::inserters::drop_limit(k) * allowance);
    if direct.is_empty()
        || direct.len() > 4
        || discard.is_empty()
        || discard.len() > job.rules().inserters[residue_arm].filters
        || !split && demand > residue_rate * allowance
    {
        return None;
    }
    let (graded, used) = partial?;
    let mut block = Processor::new("recovery", 0);
    let b = &mut block.cell.board;
    berth(b, &slots)?;
    let mut inlets = Vec::new();
    let mut outputs = Vec::new();
    for (j, &(count, _, raw, op)) in feeds.iter().enumerate() {
        let sign = if j == 0 { -1 } else { 1 };
        let dir = if j == 0 { E } else { W };
        let x = if j == 0 { -7 } else { 6 };
        let top = -3;
        for z in 0..count {
            let base = top + 2 * z;
            let pose = Machine::outlets(P(3 * sign, base + 1), dir)
                .filter(|m| b.get(m.drop_tile()).is_some_and(|e| e.name == stock::CAR))
                .min_by_key(|m| m.drop_tile().1.abs())?;
            pose.process(b, op).ok()?;
            let p = P(x - sign, base);
            b.add(BULK, p, dir ^ 2, json!({})).ok()?;
            b.tag(p, raw);
        }
        let first = P(x + sign, top);
        b.belt(first, dir).ok()?;
        for y in top..=top + 2 * (count - 1) {
            b.belt(P(x, y), S).ok()?;
            b.tag(P(x, y), raw);
        }
        b.reserved.insert(P(x, top + 2 * count - 1));
        inlets.push((raw, op.runs_s, Pin::new(first, dir)));
    }
    for ((k, q), (x, y, dir)) in
        direct
            .into_iter()
            .zip([(-1, -4, N), (0, -4, N), (-1, 3, S), (0, 3, S)])
    {
        let arm = P(x, y);
        b.add(STACK, arm, dir ^ 2, filter(k)).ok()?;
        b.tag(arm, k);
        let outlet = arm.step(dir, 1);
        b.belt(outlet, dir).ok()?;
        outputs.push((k, q, Pin::new(outlet, dir)));
    }
    if split {
        divided(b, &discard, &graded)?;
    } else {
        let filters = discard
            .iter()
            .enumerate()
            .map(|(i, k)| json!({"index":i+1,"name":k,"quality":"normal","comparator":"="}))
            .collect::<Vec<_>>();
        b.add(
            residue_arm,
            P(1, 1),
            W,
            json!({"use_filters":true,"filters":filters}),
        )
        .ok()?;
        for k in &discard {
            b.tag(P(1, 1), k);
        }
        b.add(STACK, P(1, 2), W, filter(graded)).ok()?;
        b.tag(P(1, 2), graded);
        b.belt(P(2, 2), E).ok()?;
        b.tag(P(2, 2), graded);
        b.reserved.insert(P(2, 3));
    }
    for x in 2..=4 {
        b.belt(P(x, 1), if x == 4 { S } else { E }).ok()?;
        for k in &discard {
            b.tag(P(x, 1), k);
        }
    }
    b.add(
        crate::salvage::junction::SPLITTER,
        P(3, 3),
        E,
        json!({"output_priority":"right"}),
    )
    .ok()?;
    b.tag(P(3, 3), graded);
    b.belt(P(4, 3), S).ok()?;
    outputs.push((graded, used, Pin::new(P(4, 3), S)));
    let mut sinks = Sinks::with_pitch(11);
    sinks.prepare(&mix, job).ok()?;
    let mut tail = Board::default();
    sinks.install(&mut tail, P::default(), &mix, &mix).ok()?;
    let mut chosen = None;
    for x in 5..=10 {
        let at = P(x, 2);
        if tail.occ.keys().all(|&p| {
            b.get(p + at).is_none()
                && !b.reserved.contains(&(p + at))
                && outputs.iter().all(|(_, _, v)| v.next() != p + at)
                && inlets.iter().all(|(_, _, v)| v.before() != p + at)
        }) {
            chosen = Some(at);
            break;
        }
    }
    let at = chosen?;
    for x in 4..at.0 {
        b.belt(P(x, 2), E).ok()?;
        for k in mix.keys() {
            b.tag(P(x, 2), k);
        }
    }
    b.append(&tail, at).ok()?;
    for e in &tail.entities {
        if e.emits_belt() {
            for tile in e.tiles() {
                let next = tile.step(e.d, 1) + at;
                if b.get(next).is_none() {
                    b.reserved.insert(next);
                }
            }
        }
    }
    for (k, q, p) in inlets {
        block.inlet(k, q, p, true);
    }
    for (k, q, p) in outputs {
        block.outlet(k, q, p);
    }
    Some((
        block.finish().ok()?,
        feeds.into_iter().map(|v| v.1).collect(),
    ))
}

#[cfg(test)]
mod outlet_tests {
    use super::*;
    #[test]
    fn unlike_residues_reduce_the_shared_hand_rate() {
        let full = mixed_outlet(&[20.], 12, 90., 25.);
        let pair = mixed_outlet(&[13., 7.], 12, 90., 25.);
        assert!((full - 25.).abs() < EPS);
        assert!(pair < 20. && pair > 0.);
        assert!(mixed_outlet(&[10., 10.], 12, 90., 25.) < pair);
    }
}
