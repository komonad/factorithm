//! With a two-to-one direct row the free width alongside each receiver
//! can hold a second producer. Its four inputs pass behind the receiver.
//! The discharge uses the opposite lane to the remaining ingredient.
use super::*;

fn run(b: &mut Board, y: i32, xs: std::ops::Range<i32>, items: &[&str]) -> Option<()> {
    for x in xs {
        b.belt(P(x, y), E).ok()?;
        for &k in items {
            b.tag(P(x, y), k);
        }
    }
    Some(())
}
fn span(b: &mut Board, a: P, z: P, d: u8, items: &[&str]) -> Option<()> {
    b.underground(a, z, d, 1).ok()?;
    for &k in items {
        b.tag(a, k);
        b.tag(z, k);
    }
    Some(())
}
fn long(b: &mut Board, p: P, items: &[&str]) -> Option<()> {
    b.add(LONG, p, S, json!({})).ok()?;
    for &k in items {
        b.tag(p, k);
    }
    Some(())
}
pub(super) fn select(pair: &Pair<'_>) -> Option<Block> {
    if pair.a.side != 3
        || pair.z.side != 3
        || pair.z.feeds.len() != 2
        || inserters::tiers().primary().reach() < 5
    {
        return None;
    }
    for j in 0..2 {
        let (k, qty) = pair.z.feeds[j];
        let Some(step) = provider(pair.plan, k) else {
            continue;
        };
        let op = &pair.plan.processes[step];
        if op.beacons
            || op.inputs.len() != 4
            || op.outputs.len() != 1
            || op.inputs.keys().any(|s| data().is_fluid(s))
            || data().machines[&op.machine].size != 3
        {
            continue;
        }
        let work = needs(pair.plan, step, k, qty);
        let count = (pair.policy.margin * work / op.capacity(0) - EPS).ceil() as usize;
        let m = pair.a.count.div_ceil(2).max(pair.z.count).max(count);
        if !(2..=14).contains(&m) || 4 * m > pair.a.count + count + pair.z.count + 2 {
            continue;
        }
        let aux = Line {
            step,
            side: 3,
            count: m,
            work,
            feeds: op
                .inputs
                .iter()
                .map(|(s, q)| (s.as_str(), q * work))
                .collect(),
        };
        if let Some(b) = build(pair, aux, k, qty, pair.z.feeds[1 - j]) {
            return Some(b);
        }
    }
    None
}
fn build(
    pair: &Pair<'_>,
    aux: Line<'_>,
    k: &str,
    qty: f64,
    final_feed: (&str, f64),
) -> Option<Block> {
    let count = aux.count;
    let n = count as i32;
    let w = n * 7;
    let per = |q: f64| q / count as f64;
    let policy = pair.policy;
    let mut block = Block::new("transfer", pair.z.step);
    let a = (0..n)
        .flat_map(|i| [i * 7 + 2, i * 7 + 5])
        .collect::<Vec<_>>();
    let s = (0..n).map(|i| i * 7).collect::<Vec<_>>();
    let z = (0..n).map(|i| i * 7 + 4).collect::<Vec<_>>();
    pair.a.install(&mut block, pair.plan, &a, 0)?;
    aux.install(&mut block, pair.plan, &s, 4)?;
    pair.z.install(&mut block, pair.plan, &z, 4)?;
    pair.a.inlet(&mut block, w + 1, a.len(), policy, &a)?;
    for (j, feeds) in aux.feeds.chunks_exact(2).enumerate() {
        let y = 9 + j as i32;
        let x = if j == 0 { -5 } else { -1 };
        let end = if j == 0 { w - 6 } else { w - 5 };
        let names = [feeds[0].0, feeds[1].0];
        let stack = names.iter().map(|k| data().stack(k)).min()?;
        let rate = per(feeds[0].1 + feeds[1].1);
        if !inserters::long_feed(rate * policy.margin / (policy.hand_use * 0.70), stack) {
            return None;
        }
        for (i, &(item, q)) in feeds.iter().enumerate() {
            if q > data().belt_rate(item) * 0.5 + EPS {
                return None;
            }
            block.inlet(item, q, Pin::new(P(x, y), [S, N][i]), false);
        }
        let b = &mut block.cell.board;
        if j == 0 {
            run(b, y, x..x + 1, &names)?;
            span(b, P(x + 1, y), P(0, y), E, &names)?;
        }
        run(b, y, if j == 0 { 1 } else { x }..end, &names)?;
        b.reserved.insert(P(end, y));
        for &u in &s {
            long(b, P(u + j as i32, 7 + j as i32), &names)?;
        }
    }
    let (last, rate) = final_feed;
    if rate > data().belt_rate(last) * 0.5 + EPS {
        return None;
    }
    block.inlet(last, rate, Pin::new(P(-2, 8), S), false);
    let pickup = hands::pickup(&[(last, per(rate))], 1, policy)?;
    let b = &mut block.cell.board;
    let lane = [last, pair.name];
    run(b, 8, -3..0, &lane)?;
    b.reserved.insert(P(-4, 8));
    for &x in &s {
        for dx in [4, 5] {
            hands::transfer(
                b,
                &[P(x + dx, 3)],
                S,
                pair.mid,
                per(pair.rate) * 0.5,
                policy,
                None,
            )?;
        }
        hands::transfer(b, &[P(x + 3, 5)], E, k, per(qty), policy, None)?;
        hands::place(b, &[P(x + 4, 7)], N, &pickup, &[last])?;
        hands::transfer(
            b,
            &[P(x + 5, 7)],
            S,
            pair.name,
            per(pair.qty),
            policy,
            Some(pair.plan),
        )?;
        span(b, P(x, 8), P(x + 2, 8), E, &lane)?;
        run(b, 8, x + 3..(x + 7).min(w - 1), &lane)?;
    }
    // The mouth at the south end admits the discharge lane only. The
    // upstream belt stub fixes the heading at the ingredient side load.
    let end = P(w - 1, 8);
    span(b, P(w - 1, 3), end, S, &[pair.name])?;
    block.outlet(pair.name, pair.qty, Pin::new(end, S));
    block.details = json!({"item":pair.name,"rate":pair.qty,"transfer":pair.mid,"side_supplier":k,"repeat":count});
    block.finish().ok()
}
