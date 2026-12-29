//! Two independent feeds serve one contiguous machine face. At their
//! boundary the first collector side-loads the near lane, leaving the
//! far lane available for discharges from the second half.
use super::*;
pub(super) mod collector;

fn join_feeds(b: &mut Board, split: i32, y: i32) -> Option<()> {
    let left = P(split - 1, y);
    let right = P(split, y);
    let terminal = |p, d| {
        b.get(p).is_some_and(|e| {
            e.d == d
                && (e.name.ends_with("transport-belt")
                    || e.name.ends_with("underground-belt") && e.attrs["type"] == "output")
        })
    };
    // Only the two opposed feed ends may occupy each other's stop tile.
    if terminal(left, E) && terminal(right, W) {
        b.reserved.remove(&left);
        b.reserved.remove(&right);
    }
    b.reserved
        .iter()
        .all(|p| !b.occ.contains_key(p))
        .then_some(())
}

fn seam(b: &mut Board, split: i32, y: i32, item: &str) -> Option<Pin> {
    let mut pads = [Vec::new(), Vec::new()];
    for (id, e) in b.entities.iter().enumerate() {
        if e.pos.1 == y - 1 && e.name.ends_with("inserter") {
            if e.d != N
                || e.name == crate::inserters::LONG
                || e.attrs.get("control_behavior").is_some()
            {
                return None;
            }
            pads[usize::from(e.pos.0 >= split)].push(id);
        }
    }
    for group in &mut pads {
        group.sort_by_key(|&i| b.entities[i].pos.0);
        if group.len() < 2 {
            return None;
        }
    }
    let n = pads[0].len();
    let hands = pads.concat();
    // A buffered drop needs two clear tiles on each side. The first
    // merge also needs two tiles to turn onto the near lane.
    let clearance = |j: usize| {
        if j == n {
            5
        } else if j + 1 == n || j + 1 == hands.len() {
            3
        } else {
            1
        }
    };
    let mut limits = Vec::new();
    let mut next = i32::MAX;
    for (j, &id) in hands.iter().enumerate().rev() {
        let src = b.entities[id].pos;
        let machine = b.get(src.step(N, 1))?;
        let left = machine.pos.0 - machine.size.0 / 2;
        let right = (left + machine.size.0 - 1).min(next);
        if left > right {
            return None;
        }
        limits.push((left, right));
        next = right - clearance(j);
    }
    let mut contacts = Vec::new();
    let mut prior = i32::MIN;
    for (j, (&id, (left, right))) in hands.iter().zip(limits.into_iter().rev()).enumerate() {
        let src = b.entities[id].pos;
        let min = left.max(prior + clearance(j));
        if min > right {
            return None;
        }
        let x = src.0.clamp(min, right);
        b.occ.remove(&src);
        contacts.push(x);
        prior = x;
    }
    for (&id, &x) in hands.iter().zip(&contacts) {
        let p = P(x, y - 1);
        if b.occ.insert(p, id).is_some() {
            return None;
        }
        b.entities[id].pos = p;
    }
    let x = contacts[n - 1];
    let last = *contacts.last()?;
    for u in (contacts[0]..=x).chain(x + 3..=last) {
        let p = P(u, y);
        b.belt(p, E).ok()?;
        b.tag(p, item);
    }
    let buffer = |b: &mut Board, u| {
        crate::discharge::Tail::find(b, Pin::new(P(u, y), E))?
            .inside(b, item)
            .ok()
    };
    buffer(b, x)?;
    // The straight lead-in at x+3 holds the receiving belt straight.
    // A bend here would keep the first stream on the discharge lane.
    for (u, d) in [(x + 3, E), (x + 4, S)] {
        let p = P(u, y - 1);
        b.belt(p, d).ok()?;
        b.tag(p, item);
    }
    buffer(b, last)
}

pub(super) fn build(plan: &Plan, policy: &Policy, item: &str, rate: f64) -> Option<Block> {
    orient(plan, policy, item, rate, 0)
}

pub(super) fn orient(
    plan: &Plan,
    policy: &Policy,
    item: &str,
    rate: f64,
    mode: u8,
) -> Option<Block> {
    let step = provider(plan, item)?;
    let op = &plan.processes[step];
    if !policy.allow_spur
        || op.outputs.len() != 1
        || op.inputs.is_empty()
        || policy.row_limit.is_some_and(|max| rate * 0.5 > max + EPS)
        || policy.contact.is_some()
    {
        return None;
    }
    let mut local = policy.clone();
    local.counter = mode & 4 != 0;
    local.direct = false;
    if op.inputs.keys().any(|k| data().is_fluid(k)) {
        local.duplex = true;
        local.variant = local.variant.wrapping_add(mode as usize);
        return rows::select(plan, &local, step, item, rate).filter(|b| b.kind == "duplex");
    }
    let mut left = rows::select(plan, &local, step, item, rate * 0.5)?;
    let [work] = left.cell.services.as_slice() else {
        return None;
    };
    let first = left.cell.board.get(*work.centers.first()?)?;
    let side = first.size.0;
    let width = side * i32::try_from(work.centers.len()).ok()?;
    if side < 3
        || first.size.1 != side
        || work
            .centers
            .iter()
            .enumerate()
            .any(|(i, &p)| p != P(i as i32 * side + side / 2, side / 2))
    {
        return None;
    }
    let y = side + 1;
    let [product] = left.cell.outputs.as_slice() else {
        return None;
    };
    if product.pin.p.1 != y || product.pin.d != E || !left.cell.board.wires.is_empty() {
        return None;
    }
    let mirrored = crate::placement::orientation::reflect(&left, true, false)?.0;
    let right = if mode & 2 == 0 {
        mirrored.clone()
    } else {
        left.clone()
    };
    if mode & 1 != 0 {
        left = mirrored;
    }
    let clear = |x| {
        let (a, b) = (&left.cell.board, &right.cell.board);
        let offset = P(x, 0);
        !b.occ.keys().any(|&p| a.occ.contains_key(&(p + offset)))
            && !left
                .cell
                .inputs
                .iter()
                .any(|f| b.occ.contains_key(&(f.pin.before() - offset)))
            && !right
                .cell
                .inputs
                .iter()
                .any(|f| a.occ.contains_key(&(f.pin.before() + offset)))
            && !a
                .reserved
                .iter()
                .any(|&p| b.occ.contains_key(&(p - offset)))
            && !b
                .reserved
                .iter()
                .any(|&p| a.occ.contains_key(&(p + offset)))
    };
    let join = if mode == 0 {
        width
    } else {
        (width..=width + 12).find(|&x| clear(x))?
    };
    let offset = P(join, 0);
    for mut inlet in right.cell.inputs.iter().cloned() {
        inlet.pin = inlet.pin.shift(offset);
        left.cell.inputs.push(inlet);
    }
    let n = right.cell.inputs.len();
    left.full.extend(right.full.iter().map(|k| k + n));
    for mut work in right.cell.services.iter().cloned() {
        for p in &mut work.centers {
            *p = *p + offset;
        }
        left.cell.services.push(work);
    }
    let b = &mut left.cell.board;
    b.append(&right.cell.board, offset).ok()?;
    join_feeds(b, width, -2)?;
    if b.tunnels.iter().any(|t| t.a.1 >= y || t.b.1 >= y) {
        return None;
    }
    let removed = b
        .entities
        .iter()
        .filter(|e| e.pos.1 == y && e.name.ends_with("transport-belt"))
        .map(|e| e.pos)
        .collect();
    b.remove_unwired(&removed);
    let pin = seam(b, width, y, item)?;
    if b.reserved.iter().any(|p| b.occ.contains_key(p)) {
        return None;
    }
    left.kind = "duplex";
    left.cell.outputs.clear();
    left.outlet(item, rate, pin);
    left.details = json!({"item":item,"rate":rate,"recipe":op.recipe,"count":left.cell.count*2});
    left.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Job;

    #[test]
    fn feed_ends_must_both_face_the_seam() {
        let mut b = Board::default();
        let a = P(4, -2);
        let z = P(5, -2);
        b.belt(a, E).unwrap();
        let id = b.belt(z, N).unwrap();
        b.reserved.extend([a, z]);
        assert!(join_feeds(&mut b, 5, -2).is_none());
        b.entities[id].d = W;
        join_feeds(&mut b, 5, -2).unwrap();
        assert!(b.reserved.is_empty());
        b.belt(P(3, -2), E).unwrap();
        b.reserved.insert(P(3, -2));
        assert!(join_feeds(&mut b, 5, -2).is_none());
    }

    #[test]
    fn opposing_feed_choices_preserve_port_assignments() {
        let item = "logistic-science-pack";
        let job = Job::parse(
            &json!({
                "per_min":{(item):14400},"raw":["inserter","transport-belt"],
                "design":{"shared":true,"choices":[[item,"duplex",true]]},"objective":"area"
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let graph = lower(&job, &plan, 0).unwrap();
        let id = graph
            .blocks
            .iter()
            .position(|b| b.kind == "duplex")
            .unwrap();
        let original = &graph.blocks[id].cell;
        for mode in 1..=3 {
            let mut job = job.clone();
            job.floor.insert("inlet_faces".into(), json!([[id, mode]]));
            let mut next = graph.clone();
            let mut offsets = vec![P::default(); graph.blocks.len()];
            orient_feeds(&job, &plan, &mut next, &mut offsets).unwrap();
            next.audit(&plan).unwrap();
            let c = &next.blocks[id].cell;
            c.board.check_belt_spans().unwrap();
            assert!(original
                .inputs
                .iter()
                .zip(&c.inputs)
                .any(|(a, b)| a.pin.p != b.pin.p || a.pin.d != b.pin.d));
            for (a, b) in original.inputs.iter().zip(&c.inputs) {
                assert_eq!(a.name, b.name);
                assert_eq!(a.rate, b.rate);
                assert!(!c.board.occ.contains_key(&b.pin.before()));
            }
        }
    }

    #[test]
    fn complementary_lanes_keep_independent_loads_and_a_single_outlet() {
        let item = "logistic-science-pack";
        let job = Job::parse(
            &json!({
                "per_min":{(item):14400},"raw":["inserter","transport-belt"],
                "design":{"shared":true,"choices":[[item,"duplex",true]]},"objective":"area"
            })
            .to_string(),
        )
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let graph = lower(&job, &plan, 0).unwrap();
        graph.audit(&plan).unwrap();
        let row = graph.blocks.iter().find(|b| b.kind == "duplex").unwrap();
        let c = &row.cell;
        let op = &plan.processes[c.step];
        assert_eq!(c.outputs.len(), 1);
        assert_eq!(c.outputs[0].rate, 240.);
        assert_eq!(c.inputs.len(), 4);
        assert_eq!(c.services.len(), 2);
        for part in &c.services {
            assert!((part.required * op.outputs[item] - 120.).abs() < EPS);
            assert_eq!(part.centers.len() * 2, c.count);
        }
        let sites = c
            .services
            .iter()
            .flat_map(|s| &s.centers)
            .collect::<Vec<_>>();
        assert!(sites.windows(2).all(|w| w[0].step(E, 3) == *w[1]));
        assert!(c
            .board
            .entities
            .iter()
            .all(|e| !e.name.ends_with("splitter")));
        assert_eq!(c.board.tunnels.iter().filter(|t| t.a.1 == 3).count(), 2);
        assert!(c
            .board
            .reserved
            .is_disjoint(&c.board.occ.keys().copied().collect()));
        c.board.check_belt_spans().unwrap();
    }
}
