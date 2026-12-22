//! Align a one-fluid receiver and a dry supplier across a continuous
//! header. A long hand reaches across the pipe into the paired receiver.
use super::*;

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    name: &str,
    qty: f64,
) -> Option<Block> {
    let z = &plan.processes[step];
    if policy.towers > 0
        || z.beacons
        || data().machines[&z.machine].size != 3
        || z.inputs.len() != 3
        || z.outputs.len() != 1
        || z.inputs.keys().filter(|k| data().is_fluid(k)).count() != 1
    {
        return None;
    }
    let work = needs(plan, step, name, qty);
    let n = (work * policy.margin / z.capacity(0) - EPS).ceil() as usize;
    if !(2..=20).contains(&n) {
        return None;
    }
    let dry = z
        .inputs
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, &q)| (k.as_str(), q * work))
        .collect::<Vec<_>>();
    for (i, &(mid, rate)) in dry.iter().enumerate() {
        let Some(src) = provider(plan, mid) else {
            continue;
        };
        let Some(a) = Line::new(plan, policy, src, needs(plan, src, mid, rate), "") else {
            continue;
        };
        if a.side != 3 || a.count.abs_diff(n) > 1 || a.feeds.len() != 3 {
            continue;
        }
        let z = Line {
            step,
            side: 3,
            work,
            count: n,
            feeds: vec![dry[1 - i]],
        };
        if let Some(b) = build(&Pair {
            plan,
            policy,
            name,
            qty,
            mid,
            rate,
            a,
            z,
        }) {
            return Some(b);
        }
    }
    None
}

fn build(pair: &Pair<'_>) -> Option<Block> {
    let mut block = Block::new("transfer", pair.z.step);
    let n = pair.a.count.max(pair.z.count);
    let (extra, load) = pair.z.feeds[0];
    if load > data().belt_rate(extra).min(pair.policy.lane) + EPS {
        return None;
    }
    for (k, q) in [(extra, load), (pair.mid, pair.rate)] {
        if !inserters::long_feed(
            q * pair.policy.margin / (n as f64 * pair.policy.hand_use),
            data().stack(k),
        ) {
            return None;
        }
    }
    let starts = (0..n).map(|i| 3 * i as i32).collect::<Vec<_>>();
    pair.a.install(&mut block, pair.plan, &starts, 0)?;
    local::supply(&mut block, pair.plan, pair.policy, &pair.a, &starts, 11)?;
    block.inlet(extra, load, Pin::new(P(0, 10), E), false);
    let mut centers = Vec::new();
    let mut drops = Vec::new();
    let b = &mut block.cell.board;
    for &x in &starts {
        let p = P(x + 1, 6);
        rows::fluid_machine(b, pair.plan, pair.z.step, p, N, false)?;
        centers.push(p);
        for (anchor, d, k) in [(P(x + 1, 3), N, pair.mid), (P(x, 8), S, extra)] {
            b.add(LONG, anchor, d, json!({})).ok()?;
            b.tag(anchor, k);
        }
        hands::transfer(
            b,
            &[P(x + 1, 8)],
            S,
            pair.name,
            pair.qty / n as f64,
            pair.policy,
            Some(pair.plan),
        )?;
        drops.push(x + 1);
    }
    let (key, ports) = b.terminals.first_key_value()?;
    if ports.len() != n || ports.iter().any(|p| p.1 != 4) {
        return None;
    }
    let fluid = key.clone();
    let w = 3 * n as i32;
    for x in 1..w - 1 {
        b.pipe(P(x, 4), &fluid).ok()?;
    }
    for x in 0..w - 2 {
        b.belt(P(x, 10), E).ok()?;
        b.tag(P(x, 10), extra);
    }
    b.reserved.insert(P(w - 2, 10));
    let end = crate::weave::collect(b, 9, pair.name, drops).ok()?;
    block.cell.services.push(Service {
        step: pair.z.step,
        centers,
        required: pair.z.work,
    });
    block.outlet(pair.name, pair.qty, Pin::new(end, E));
    block.details = json!({"item":pair.name,"rate":pair.qty,"over_header":pair.mid,"repeat":n});
    block.finish().ok()
}
