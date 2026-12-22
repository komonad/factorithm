//! Alternate producers and receivers on one line. The overlap of their
//! cumulative shares sets each direct hand's load, including the two ends.
use super::*;

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let work = needs(plan, step, item, qty);
    let op = &plan.processes[step];
    if op.inputs.len() != 3
        || policy.contact.is_some()
        || policy.towers > 0
        || data().machines[&op.machine].size != 3
    {
        return None;
    }
    for (mid, q) in &op.inputs {
        let rate = q * work;
        let Some(src) = provider(plan, mid) else {
            continue;
        };
        let Some(a) = Line::new(plan, policy, src, needs(plan, src, mid, rate), "") else {
            continue;
        };
        let Some(z) = Line::new(plan, policy, step, work, mid) else {
            continue;
        };
        if a.side != 3
            || a.feeds.len() != 1
            || !plan.inputs_s.contains_key(a.feeds[0].0)
            || z.feeds.len() != 2
            || a.count + 1 != z.count
            || !(2..=5).contains(&z.count)
        {
            continue;
        }
        if let Some(block) = build(&Pair {
            plan,
            policy,
            name: item,
            qty,
            mid,
            rate,
            a,
            z,
        }) {
            return Some(block);
        }
    }
    None
}

fn build(pair: &Pair<'_>) -> Option<Block> {
    let (m, n) = (pair.a.count, pair.z.count);
    let (plan, policy) = (pair.plan, pair.policy);
    let mut b = Block::new("transfer", pair.z.step);
    let receivers = (0..n).map(|i| 8 * i as i32).collect::<Vec<_>>();
    let producers = (0..m).map(|i| 8 * i as i32 + 4).collect::<Vec<_>>();
    pair.a.install(&mut b, plan, &producers, 0)?;
    pair.z.install(&mut b, plan, &receivers, 0)?;
    let loads = pair
        .z
        .feeds
        .iter()
        .map(|&(k, q)| (k, q / n as f64))
        .collect::<Vec<_>>();
    let keys = loads.iter().map(|v| v.0).collect::<Vec<_>>();
    let input = hands::pickup(&loads, 3, policy)?;
    for (i, &(k, q)) in pair.z.feeds.iter().enumerate() {
        if q * 2. > data().belt_rate(k) + EPS {
            return None;
        }
        b.inlet(k, q, Pin::new(P(-2, -2), [S, N][i]), false);
    }
    let (raw, rate) = pair.a.feeds[0];
    let need = rate * policy.margin / (m as f64 * policy.hand_use);
    let count = (1..=3).find(|&j| inserters::long_feed(need / f64::from(j), data().stack(raw)))?;
    b.inlet(raw, rate, Pin::new(P(4, -3), E), false);
    let board = &mut b.cell.board;
    let tracks = [
        (-2, -2, *receivers.last()? + 3, keys.as_slice()),
        (-3, 4, *producers.last()? + 3, std::slice::from_ref(&raw)),
    ];
    for (y, start, end, names) in tracks {
        for x in start..end {
            board.belt(P(x, y), E).ok()?;
            for &k in names {
                board.tag(P(x, y), k);
            }
        }
        board.reserved.insert(P(end, y));
    }
    let mut drops = vec![];
    for &x in &receivers {
        let pads = crate::weave::pads(board, x..x + 3, x + 1, -1);
        hands::place(board, &pads, S, &input, &keys)?;
        let pads = crate::weave::pads(board, x..x + 3, x + 1, 3);
        let used = hands::transfer(
            board,
            &pads,
            S,
            pair.name,
            pair.qty / n as f64,
            policy,
            Some(plan),
        )?;
        drops.extend(pads[..used].iter().map(|p| p.0));
    }
    for (i, &x) in producers.iter().enumerate() {
        for p in crate::weave::pads(board, x..x + 3, x + 1, -1)
            .into_iter()
            .take(count as usize)
        {
            board.add(LONG, p, N, json!({})).ok()?;
            board.tag(p, raw);
        }
        for (j, axis, d) in [(i, x - 1, W), (i + 1, x + 3, E)] {
            let share = ((i + 1) * n).min((j + 1) * m) - (i * n).max(j * m);
            let q = pair.rate * share as f64 / (m * n) as f64;
            hands::transfer(
                board,
                &[P(axis, 1), P(axis, 0), P(axis, 2)],
                d,
                pair.mid,
                q,
                policy,
                None,
            )?;
        }
    }
    let end = crate::weave::collect(board, 4, pair.name, drops).ok()?;
    b.outlet(pair.name, pair.qty, Pin::new(end, E));
    b.details = json!({"item":pair.name,"rate":pair.qty,"interleaved":pair.mid,"ratio":[m,n]});
    b.finish().ok()
}
