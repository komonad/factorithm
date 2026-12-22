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

// A separate feeder on each face can share a belt with the matching
// discharge row of its supplier. Locate the common mixed intake beyond
// both rows so its lateral approaches remain free.
fn sources<'a>(
    plan: &'a Plan,
    policy: &Policy,
    rows: &[Line<'_>; 2],
    index: usize,
) -> Option<[Line<'a>; 2]> {
    if policy.variant.is_multiple_of(2) {
        return None;
    }
    let item = rows[0].feeds[index].0;
    let step = provider(plan, item)?;
    let line = |i: usize| {
        let qty = rows[i].feeds[index].1;
        let r = Line::new(plan, policy, step, needs(plan, step, item, qty), "")?;
        if r.side != 3
            || r.count > 5
            || r.feeds.len() != 1
            || !plan.inputs_s.contains_key(r.feeds[0].0)
            || qty * 2. > data().belt_rate(item) + EPS
        {
            return None;
        }
        Some(r)
    };
    Some([line(0)?, line(1)?])
}

fn append(
    b: &mut Block,
    plan: &Plan,
    policy: &Policy,
    line: &Line<'_>,
    sign: i32,
    ingredient: (&str, f64),
) -> Option<i32> {
    let (name, qty) = ingredient;
    let (raw, need) = line.feeds[0];
    let n = line.count as f64;
    let travel = if sign < 0 { S } else { N };
    let west = -3 * line.count as i32;
    let starts = (west..0).step_by(3).collect::<Vec<_>>();
    line.install(b, plan, &starts, sign * 4 - 1)?;
    let pickup = hands::pickup(&[(raw, need / n)], 3, policy)?;
    let mut left = 0;
    for x in starts {
        let board = &mut b.cell.board;
        let pads = crate::weave::pads(board, x..x + 3, x + 1, sign * 6);
        hands::place(board, &pads, travel, &pickup, &[raw])?;
        let pads = crate::weave::pads(board, x..x + 3, x + 1, sign * 2);
        let count = hands::transfer(board, &pads, travel, name, qty / n, policy, Some(plan))?;
        left = left.min(pads[..count].iter().map(|p| p.0).min()?);
    }
    let y = sign * 7;
    b.inlet(raw, need, Pin::new(P(west, y), E), false);
    for x in west..0 {
        let p = P(x, y);
        b.cell.board.belt(p, E).ok()?;
        b.cell.board.tag(p, raw);
    }
    b.cell.board.reserved.insert(P(0, y));
    Some(left)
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
    let supply = sources(plan, policy, rows, separate);
    let origin = supply
        .as_ref()
        .map_or(-2, |[a, z]| -2 - 3 * a.count.max(z.count) as i32);
    for (j, &i) in shared.iter().enumerate() {
        let k = names[j];
        let q = rows.iter().map(|r| r.feeds[i].1).sum::<f64>();
        if q > policy.lane.min(data().belt_rate(k) * 0.5) + EPS {
            return None;
        }
        b.inlet(k, q, Pin::new(P(origin, 0), [S, N][j]), false);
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
        let left = if let Some(lines) = &supply {
            append(&mut b, plan, policy, &lines[index], sign, (name, qty))?
        } else {
            b.inlet(name, qty, Pin::new(P(0, sign), E), false);
            0
        };
        for x in left..length {
            let p = P(x, sign);
            b.cell.board.belt(p, E).ok()?;
            b.cell.board.tag(p, name);
        }
        b.cell.board.reserved.insert(P(length, sign));
    }
    for x in origin..width {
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
