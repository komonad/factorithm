//! Synthesize a short supply line at a receiver's intake. Two local
//! conversions of one raw item can fill opposite lanes from facing hands.
//! Only the common raw belt and the unconverted ingredients cross the block.
use super::*;

struct Part<'a> {
    name: &'a str,
    qty: f64,
    line: Line<'a>,
}

fn part<'a>(plan: &'a Plan, policy: &Policy, feed: (&'a str, f64)) -> Option<Part<'a>> {
    let (name, qty) = feed;
    if data().is_fluid(name) || qty * 2. > data().belt_rate(name) + EPS {
        return None;
    }
    let step = provider(plan, name)?;
    let line = Line::new(plan, policy, step, needs(plan, step, name, qty), "")?;
    if line.side != 3
        || line.feeds.len() != 1
        || line.count > 3
        || !plan.inputs_s.contains_key(line.feeds[0].0)
    {
        return None;
    }
    Some(Part { name, qty, line })
}

fn lay(b: &mut Board, p: P, d: u8, items: &[&str]) -> Option<()> {
    b.belt(p, d).ok()?;
    for item in items {
        b.tag(p, item);
    }
    Some(())
}

impl Part<'_> {
    fn mount(&self, b: &mut Block, plan: &Plan, policy: &Policy, starts: &[i32]) -> Option<()> {
        self.line.install(b, plan, starts, 0)?;
        let (raw, rate) = self.line.feeds[0];
        let group = hands::pickup(&[(raw, rate / starts.len() as f64)], 3, policy)?;
        for &x in starts {
            let board = &mut b.cell.board;
            let pts = crate::weave::pads(board, x..x + 3, x + 1, 3);
            hands::place(board, &pts, N, &group, &[raw])?;
        }
        Some(())
    }
}

fn common(
    b: &mut Block,
    plan: &Plan,
    policy: &Policy,
    left: &Part<'_>,
    right: &Part<'_>,
) -> Option<i32> {
    let (a, q) = left.line.feeds[0];
    let (z, p) = right.line.feeds[0];
    if a != z || left.line.count != 1 || q + p > data().belt_rate(a).min(policy.lane) + EPS {
        return None;
    }
    let first = -3 * right.line.count as i32;
    let west = first - 6;
    let positions = (first..0).step_by(3).collect::<Vec<_>>();
    left.mount(b, plan, policy, &[west])?;
    right.mount(b, plan, policy, &positions)?;
    b.inlet(a, q + p, Pin::new(P(west, 4), E), false);
    let board = &mut b.cell.board;
    for x in west..0 {
        lay(board, P(x, 4), E, &[a])?;
    }
    if board.get(P(0, 4)).is_none() {
        board.reserved.insert(P(0, 4));
    }
    let axis = first - 2;
    let rate = right.qty / positions.len() as f64;
    hands::transfer(
        board,
        &[P(axis - 1, 1)],
        E,
        left.name,
        left.qty,
        policy,
        Some(plan),
    )?;
    hands::transfer(
        board,
        &[P(axis + 1, 1)],
        W,
        right.name,
        rate,
        policy,
        Some(plan),
    )?;
    for y in -1..=1 {
        lay(board, P(axis, y), N, &[left.name, right.name])?;
    }
    // An eastbound lane receiving from the south carries the stream
    // deposited from the east on the incoming northbound segment.
    for &x in &positions[1..] {
        hands::transfer(
            board,
            &[P(x + 1, -1)],
            N,
            right.name,
            rate,
            policy,
            Some(plan),
        )?;
    }
    Some(axis)
}

// Two rows share both the stock belt and the discharge belt. The long
// hands cross the intervening line, so each product occupies its own lane.
fn facing(
    b: &mut Block,
    plan: &Plan,
    policy: &Policy,
    below: &Part<'_>,
    above: &Part<'_>,
) -> Option<i32> {
    let (raw, q) = below.line.feeds[0];
    let (other, p) = above.line.feeds[0];
    if raw != other
        || below.line.count != 1
        || q + p > data().belt_rate(raw).min(policy.lane) + EPS
        || !inserters::allowed(LONG)
    {
        return None;
    }
    let west = -1 - 3 * above.line.count as i32;
    let starts = (west..-1).step_by(3).collect::<Vec<_>>();
    let n = starts.len() as f64;
    let take = (1..=2).find(|&i| {
        inserters::long_feed(
            p * policy.margin / (n * i as f64 * policy.hand_use),
            data().stack(raw),
        )
    })?;
    let batch = inserters::hand_capacity(LONG).min(data().stack(below.name));
    let rate = inserters::belt_service(LONG, below.name, false, batch) * policy.hand_use;
    let give = (1..=2).find(|&i| below.qty * policy.margin <= rate * i as f64 + EPS)?;
    let group = hands::pickup(&[(raw, q)], 3 - give, policy)?;
    above.line.install(b, plan, &starts, 0)?;
    below.line.install(b, plan, &[-4], 7)?;
    b.inlet(raw, p + q, Pin::new(P(west, 5), E), false);
    let board = &mut b.cell.board;
    let goods = [above.name, below.name];
    for x in west..-1 {
        lay(board, P(x, 5), E, &[raw])?;
        lay(board, P(x, 4), E, &goods)?;
    }
    board.reserved.insert(P(-1, 5));
    for y in -1..=4 {
        lay(board, P(-1, y), N, &goods)?;
    }
    for x in starts {
        let pads = [P(x + 1, 3), P(x, 3), P(x + 2, 3)];
        for &pos in &pads[..take] {
            board.add(LONG, pos, S, json!({})).ok()?;
            board.tag(pos, raw);
        }
        hands::transfer(
            board,
            &pads[take..],
            S,
            above.name,
            above.qty / n,
            policy,
            Some(plan),
        )?;
    }
    let pads = [P(-3, 6), P(-4, 6), P(-2, 6)];
    for &pos in &pads[..give] {
        board.add(LONG, pos, S, json!({})).ok()?;
        board.tag(pos, below.name);
    }
    hands::place(board, &pads[give..], S, &group, &[raw])?;
    Some(-1)
}

fn mixed(
    b: &mut Block,
    r: &Line<'_>,
    policy: &Policy,
    starts: &[i32],
    near: &[(&str, f64)],
    far: Option<(&str, f64)>,
    x0: i32,
) -> Option<()> {
    let n = starts.len() as f64;
    let loads = near.iter().map(|&(k, q)| (k, q / n)).collect::<Vec<_>>();
    let keys = near.iter().map(|&(k, _)| k).collect::<Vec<_>>();
    let group = hands::pickup(&loads, 3 - usize::from(far.is_some()), policy)?;
    let width = *starts.last()? + r.side;
    if let Some((k, rate)) = far {
        if !inserters::long_feed(
            rate * policy.margin / (n * policy.hand_use),
            data().stack(k),
        ) {
            return None;
        }
        b.inlet(k, rate, Pin::new(P(0, -3), E), false);
        for x in 0..width {
            lay(&mut b.cell.board, P(x, -3), E, &[k])?;
        }
        b.cell.board.reserved.insert(P(width, -3));
    }
    let board = &mut b.cell.board;
    for x in x0..width {
        lay(board, P(x, -2), E, &keys)?;
    }
    board.reserved.insert(P(width, -2));
    for &x in starts {
        let pads = crate::weave::pads(board, x..x + 3, x + 1, -1);
        hands::place(board, &pads, S, &group, &keys)?;
        if let Some((k, _)) = far {
            let p = pads[group.hands.len()];
            board.add(LONG, p, N, json!({})).ok()?;
            board.tag(p, k);
        }
    }
    Some(())
}

pub(super) fn supply(
    b: &mut Block,
    plan: &Plan,
    policy: &Policy,
    r: &Line<'_>,
    starts: &[i32],
    depth: i32,
) -> Option<()> {
    if r.side != 3 || r.feeds.len() != 3 || starts.len() < 3 || policy.contact.is_some() {
        return None;
    }
    for i in 0..3 {
        let Some(left) = part(plan, policy, r.feeds[i]).filter(|v| v.line.count == 1) else {
            continue;
        };
        for j in 0..3 {
            if i == j {
                continue;
            }
            let Some(right) = part(plan, policy, r.feeds[j]) else {
                continue;
            };
            let folded = policy.facing_suppliers && depth >= 10;
            for fold in [true, false] {
                if fold && !folded {
                    continue;
                }
                let place = if fold { facing } else { common };
                let mut copy = b.clone();
                let Some(x) = place(&mut copy, plan, policy, &left, &right) else {
                    continue;
                };
                let near = [r.feeds[i], r.feeds[j]];
                if mixed(
                    &mut copy,
                    r,
                    policy,
                    starts,
                    &near,
                    Some(r.feeds[3 - i - j]),
                    x,
                )
                .is_some()
                {
                    *b = copy;
                    return Some(());
                }
            }
        }
    }
    None
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let r = Line::new(plan, policy, step, needs(plan, step, item, qty), "")?;
    if r.side != 3 || !(3..=24).contains(&r.count) || policy.contact.is_some() {
        return None;
    }
    let starts = (0..r.count).map(|i| 3 * i as i32).collect::<Vec<_>>();
    let mut b = Block::new("transfer", step);
    r.install(&mut b, plan, &starts, 0)?;
    match r.feeds.len() {
        3 => supply(&mut b, plan, policy, &r, &starts, 5)?,
        2 => {
            let (i, s) = r
                .feeds
                .iter()
                .enumerate()
                .find_map(|(i, &f)| part(plan, policy, f).map(|s| (i, s)))?;
            let (k, rate) = r.feeds[1 - i];
            if !plan.outputs_s.contains_key(item)
                || !plan.inputs_s.contains_key(k)
                || rate * 2. > data().belt_rate(k) + EPS
                || s.line.count != 1
            {
                return None;
            }
            s.mount(&mut b, plan, policy, &[-3])?;
            let (raw, q) = s.line.feeds[0];
            b.inlet(raw, q, Pin::new(P(-3, 4), E), false);
            b.inlet(k, rate, Pin::new(P(-4, -2), N), false);
            for x in -3..0 {
                lay(&mut b.cell.board, P(x, 4), E, &[raw])?;
            }
            b.cell.board.reserved.insert(P(0, 4));
            b.cell.board.reserved.insert(P(-6, -2));
            hands::transfer(
                &mut b.cell.board,
                &[P(-2, -1)],
                N,
                s.name,
                s.qty,
                policy,
                Some(plan),
            )?;
            mixed(&mut b, &r, policy, &starts, &r.feeds, None, -5)?;
        }
        _ => return None,
    }
    let board = &mut b.cell.board;
    let mut drops = Vec::new();
    for &x in &starts {
        let pads = crate::weave::pads(board, x..x + 3, x + 1, 3);
        let count = hands::transfer(
            board,
            &pads,
            S,
            item,
            qty / r.count as f64,
            policy,
            Some(plan),
        )?;
        drops.extend(pads[..count].iter().map(|p| p.0));
    }
    let end = crate::weave::collect(board, 4, item, drops).ok()?;
    b.outlet(item, qty, Pin::new(end, E));
    b.details = json!({"item":item,"rate":qty,"local_sources":b.cell.services.len()-1});
    b.finish().ok()
}
