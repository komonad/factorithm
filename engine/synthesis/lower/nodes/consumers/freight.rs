//! A payload is admitted for only part of the launch cycle. Give it a
//! separate contact face. Part ingredients can share lanes across the two
//! opposing rows even when a freight rail is busy along its entire length.
use super::*;

pub(super) fn groups(job: &Job, plan: &Plan, node: &Node, trial: usize) -> Option<Vec<Block>> {
    let cargo = node.details.get("cargo")?.as_object()?;
    if node.count < 2 || cargo.len() != 1 {
        return None;
    }
    let product = cargo.keys().next()?;
    let parts = node
        .inputs_s
        .iter()
        .filter(|(k, _)| *k != product)
        .map(|(k, q)| (k.clone(), *q))
        .collect::<crate::catalog::Rates>();
    let mut choices = rows::tracks(plan, &parts, f64::INFINITY, None);
    choices.retain(|v| {
        !v.is_empty()
            && v.iter().all(|t| {
                t.items.iter().all(|&k| {
                    parts[k] * (t.items.len() as f64) <= plan.belts.input.rate(data(), k) + EPS
                })
            })
    });
    if choices.is_empty() {
        return None;
    }
    let index = trial % choices.len();
    choices.rotate_left(index);
    let q = node.inputs_s[product] / f64::from(node.count);
    let duty = node.loading_fraction(product);
    let side = dimensions(&node.entity, N).0;
    let population=i32::try_from(node.count).ok()?;
    let width = job.max_depth.map_or(population, |max| (max / side).max(1));
    let belts = plan.belts.input.rate(data(), product);
    let row_limit = width.min(((belts + EPS) / q).floor() as i32);
    if row_limit == 0 || duty <= EPS {
        return None;
    }
    let (hands, arm) = (1..=side).find_map(|count| {
        let rate = q / (duty * f64::from(count));
        let arm = hand(job, product, rate, true).ok()?;
        let contact = crate::inserters::throughput(arm, "feed-running");
        (rate <= job.utilization.min(0.95) * contact + EPS).then_some((count, arm))
    })?;
    let paired = job
        .design
        .get("shared_bank")
        .and_then(Value::as_bool)
        .unwrap_or(trial % 2 == 0);
    let cap = if paired || job.design.get("single_bank").is_some_and(|s| s == true) {
        row_limit
    } else {
        row_limit.min((population + 1) / 2)
    };
    let bundles = (population + cap * (1 + paired as i32) - 1) / (cap * (1 + paired as i32));
    for tracks in choices {
        let mut result = Vec::new();
        for i in 0..bundles {
            let count = (population + i) / bundles;
            let rows = if paired {
                [(count + 1) / 2, count / 2]
            } else {
                [count, 0]
            };
            let Some(group) = bundle(job, node, &tracks, rows, product, hands, arm) else {
                break;
            };
            result.push(group);
        }
        if result.len() == bundles as usize {
            return Some(result);
        }
    }
    None
}

fn bundle(
    job: &Job,
    n: &Node,
    tracks: &[rows::Track<'_>],
    banks: [i32; 2],
    cargo: &str,
    hands: i32,
    arm: &str,
) -> Option<Block> {
    let side = dimensions(&n.entity, N).0;
    let r = side / 2;
    let width = tracks.len() as i32;
    let step = side + 2 + width;
    let mut g = Block::new("node", 0);
    let mut last = vec![-r; tracks.len()];
    for (j, &count) in banks.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let y = j as i32 * step;
        let inside = if j == 0 { S } else { N };
        let outside = inside ^ 2;
        let mut end = -r;
        for col in 0..count {
            let center = P(side * col, y);
            put(&mut g.cell.board, n, center, N).ok()?;
            let spacing = if 2 * hands - 1 <= side { 2 } else { 1 };
            for h in 0..hands {
                let x = h * spacing - (hands - 1) * spacing / 2;
                let at = center.step(outside, r + 1).step(E, x);
                g.cell.board.add(arm, at, outside, json!({})).ok()?;
                g.cell.board.tag(at, cargo);
                end = end.max(at.0);
            }
            for (t, track) in tracks.iter().enumerate() {
                let offset = 2 * t as i32 - width + 1;
                let far = if j == 0 { t != 0 } else { t + 1 < tracks.len() };
                let kind = pickup(job, n, &track.items, far)?;
                let at = center.step(inside, r + 1).step(E, offset);
                let id = g.cell.board.add(kind, at, inside, json!({})).ok()?;
                let stroke = g.cell.board.entities[id].stroke()?;
                if stroke.pickup.tile.1 != r + 2 + t as i32
                    || g.cell.board.get(stroke.drop.tile)?.pos != center
                {
                    return None;
                }
                last[t] = last[t].max(at.0);
                for &k in &track.items {
                    g.cell.board.tag(at, k);
                }
            }
        }
        let lane = P(0, y).step(outside, r + 2).1;
        let pin = straight(&mut g.cell.board, cargo, -r, end, lane).ok()?;
        track_port(
            &mut g,
            n,
            &[cargo],
            f64::from(count) / f64::from(n.count),
            pin,
        );
    }
    for (i, track) in tracks.iter().enumerate() {
        let y = r + 2 + i as i32;
        let port = if track.items.len() == 1 {
            -r
        } else {
            -r - 2 * (1 + i as i32)
        };
        let pin = straight(&mut g.cell.board, track.items[0], port, last[i], y).ok()?;
        for x in port..=last[i] {
            for &item in track.items.iter().skip(1) {
                g.cell.board.tag(P(x, y), item);
            }
        }
        track_port(
            &mut g,
            n,
            &track.items,
            f64::from(banks[0] + banks[1]) / f64::from(n.count),
            pin,
        );
    }
    g.details = json!({"item":cargo,"receivers":banks[0]+banks[1],"cargo_tracks":1+usize::from(banks[1]!=0)});
    finish_bank(g).ok()
}
