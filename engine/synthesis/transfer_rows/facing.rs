//! Two lines of a three-input recipe draw from the same mixed belt.
//! Independent discharges keep the two downstream demand groups intact.
use super::*;

pub(in crate::synthesis) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    rates: [f64; 2],
) -> Option<Block> {
    let op = &plan.processes[step];
    if op.inputs.len() != 3
        || policy.towers != 0
        || policy.contact.is_some()
        || !policy.shared
        || !policy.direct
        || plan.belts.input.stacked
        || inserters::allowed(STACK)
        || !inserters::allowed(LONG)
        || data().is_fluid(item)
        || plan.outputs_s.contains_key(item)
        || data().machines[&op.machine].size != 3
        || rates
            .iter()
            .any(|&q| q > data().belt_rate(item) * 0.5 + EPS)
    {
        return None;
    }
    let line = |q| Line::new(plan, policy, step, needs(plan, step, item, q), "");
    let rows = [line(rates[0])?, line(rates[1])?];
    let high = rows[0].count.max(rows[1].count);
    let low = rows[0].count.min(rows[1].count);
    if low < 3 || low * 3 < high * 2 || high > 64 {
        return None;
    }
    let mut choices = (0..3).collect::<Vec<_>>();
    choices.sort_by(|&a, &b| rows[0].feeds[b].1.total_cmp(&rows[0].feeds[a].1));
    choices
        .into_iter()
        .find_map(|separate| build(plan, policy, item, rates, &rows, separate))
}

fn build(
    plan: &Plan,
    policy: &Policy,
    item: &str,
    rates: [f64; 2],
    rows: &[Line<'_>; 2],
    separate: usize,
) -> Option<Block> {
    let mut b = Block::new("transfer", rows[0].step);
    let shared = [(separate + 1) % 3, (separate + 2) % 3];
    let mut width = 0;
    let names = shared.map(|i| rows[0].feeds[i].0);
    let stack = names.iter().map(|k| data().stack(k)).min()?;
    for (j, &i) in shared.iter().enumerate() {
        let k = names[j];
        let q = rows.iter().map(|r| r.feeds[i].1).sum::<f64>();
        if q > policy.lane.min(data().belt_rate(k) * 0.5) + EPS {
            return None;
        }
        b.inlet(k, q, Pin::new(P(-2, 0), [S, N][j]), false);
    }
    for (index, r) in rows.iter().enumerate() {
        let (sign, travel) = if index == 0 { (-1, N) } else { (1, S) };
        let n = r.count as f64;
        let (name, qty) = r.feeds[separate];
        let load = shared.iter().map(|&i| r.feeds[i].1).sum::<f64>() / n;
        if !inserters::long_feed(load * policy.margin / (policy.hand_use * 0.70), stack) {
            return None;
        }
        let pickup = hands::pickup(&[(name, qty / n)], 2, policy)?;
        let starts = (0..r.count).map(|i| 3 * i as i32).collect::<Vec<_>>();
        r.install(&mut b, plan, &starts, sign * 4 - 1)?;
        let mut drops = Vec::new();
        let mut length = 0;
        for x in starts {
            let board = &mut b.cell.board;
            let pads = [P(x + 1, sign * 2), P(x + 2, sign * 2)];
            hands::place(board, &pads, travel, &pickup, &[name])?;
            length = x + 1 + pickup.hands.len() as i32;
            let p = P(x, sign * 2);
            board.add(LONG, p, travel ^ 2, json!({})).ok()?;
            for k in names {
                board.tag(p, k);
            }
            width = width.max(x + 1);
            let places = crate::weave::pads(board, x..x + 3, x + 1, sign * 6);
            let count = hands::transfer(
                board,
                &places,
                travel,
                item,
                rates[index] / n,
                policy,
                Some(plan),
            )?;
            drops.extend(places[..count].iter().map(|p| p.0));
        }
        let last = crate::weave::collect(&mut b.cell.board, sign * 7, item, drops).ok()?;
        b.outlet(item, rates[index], Pin::new(last, E));
        b.inlet(name, qty, Pin::new(P(0, sign), E), false);
        for x in 0..length {
            let p = P(x, sign);
            b.cell.board.belt(p, E).ok()?;
            b.cell.board.tag(p, name);
        }
        b.cell.board.reserved.insert(P(length, sign));
    }
    for x in -2..width {
        let p = P(x, 0);
        b.cell.board.belt(p, E).ok()?;
        for k in names {
            b.cell.board.tag(p, k);
        }
    }
    b.cell.board.reserved.insert(P(width, 0));
    b.details = json!({"item":item,"rates":rates,"shared_ingredients":names,"rows":[rows[0].count,rows[1].count]});
    b.finish().ok()
}
