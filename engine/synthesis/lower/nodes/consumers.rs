use super::*;
mod receive;
mod freight;

pub(super) fn lava(units: &mut Vec<Block>, n: &Node) -> Answer<()> {
    let (k, &q) = n.inputs_s.first_key_value().ok_or("投放臂缺少物品")?;
    for _ in 0..n.count {
        let mut g = Block::new("node", 0);
        put(&mut g.cell.board, n, P(0, 0), W)?;
        g.cell.board.belt(P(-1, 0), E)?;
        g.inlet(k, q / f64::from(n.count), Pin::new(P(-1, 0), E), false);
        units.push(g.finish()?);
    }
    Ok(())
}

pub(super) fn groups(
    units: &mut Vec<Block>,
    job: &Job,
    plan: &Plan,
    n: &Node,
    trial: usize,
) -> Answer<()> {
    let direct = job
        .design
        .get("sink_contacts")
        .and_then(Value::as_bool)
        .unwrap_or(trial % 3 != 2);
    if direct {
        if let Some(groups) = receive::groups(job, plan, n, trial) {
            units.extend(groups);
            return Ok(());
        }
    }
    if let Some(groups) = freight::groups(job, plan, n, trial) {
        units.extend(groups);
        return Ok(());
    }
    let mut feeds = n
        .inputs_s
        .iter()
        .map(|(k, &v)| (k, v / f64::from(n.count)))
        .collect::<Vec<_>>();
    feeds.sort_by(|a, b| b.1.total_cmp(&a.1));
    if trial % 4 != 3 {
        let side = dimensions(&n.entity, N).0;
        let mut choices = rows::tracks(plan, &n.inputs_s, f64::INFINITY, None);
        choices.sort_by_key(|v| (v.len(), v.iter().map(|t| t.items.len()).collect::<Vec<_>>()));
        for choice in choices {
            if !choice.iter().any(|track| track.items.len() == 2) {
                continue;
            }
            let mut tracks = choice.iter().map(|v| v.items.clone()).collect::<Vec<_>>();
            if n.count == 1
                && trial % 3 == 0
                && tracks
                    .iter()
                    .flatten()
                    .any(|&k| !plan.inputs_s.contains_key(k))
            {
                tracks = tracks
                    .into_iter()
                    .flat_map(|track| {
                        contacts(n, &track)
                            .into_iter()
                            .map(|(items, _)| items.to_vec())
                            .collect::<Vec<_>>()
                    })
                    .collect();
            }
            if let Some(groups) = shared(job, plan, n, side, &tracks, trial) {
                units.extend(groups);
                return Ok(());
            }
        }
    }
    if feeds.len() <= 4 && n.count > 1 && trial % 5 != 4 {
        if let Some(groups) = banks(job, n, &feeds, trial) {
            units.extend(groups);
            return Ok(());
        }
    }
    if feeds.len() <= 2 && n.count > 1 {
        let width = dimensions(&n.entity, 0).0;
        let lanes = feeds
            .iter()
            .map(|(k, q)| ((data().belt_rate(k) / 2. + EPS) / q).floor() as usize)
            .min()
            .unwrap_or(0);
        if lanes == 0 {
            return Err("研究所的单路需求超过车道上限".into());
        }
        let groups = (n.count as usize).div_ceil(lanes).max(if trial % 3 == 0 {
            1
        } else {
            ((n.count as f64 / 2.).sqrt().ceil() as usize).max(1)
        });
        for i in 0..groups {
            let count = (n.count as usize + i) / groups;
            let mut g = Block::new("node", 0);
            for j in 0..count as i32 {
                put(&mut g.cell.board, n, P(width * j, 0), N)?;
            }
            for (idx, &(k, q)) in feeds.iter().enumerate() {
                let d = [N, S][idx];
                let arm = hand(job, k, q, true)?;
                for j in 0..count as i32 {
                    g.cell
                        .board
                        .add(arm, P(width * j, 0).step(d, width / 2 + 1), d, json!({}))?;
                }
                let y = P(0, 0).step(d, width / 2 + 2).1;
                let pin = straight(&mut g.cell.board, k, 0, width * (count as i32 - 1), y)?;
                g.inlet(k, q * count as f64, pin, false);
            }
            units.push(finish_bank(g)?);
        }
    } else {
        for _ in 0..n.count {
            units.push(perimeter(job, plan, n, &feeds, trial)?);
        }
    }
    Ok(())
}

// Count the hand lanes before selecting contact faces. A boundary feed
// already has a heading, while an intermediate may arrive from either bank.
fn perimeter(
    job: &Job,
    plan: &Plan,
    n: &Node,
    feeds: &[(&String, f64)],
    trial: usize,
) -> Answer<Block> {
    let mut g = Block::new("node", 0);
    let entity = put(&mut g.cell.board, n, P(0, 0), N)?;
    let side = g.cell.board.entities[entity].size.0;
    let mut lanes = Vec::new();
    for &(k, rate) in feeds {
        let rate = rate / n.loading_fraction(k);
        let mut arms = 1;
        let hand = loop {
            if let Ok(a) = hand(job, k, rate / arms as f64, true) {
                break a;
            }
            arms += 1;
            if arms > 4 * side {
                return Err(format!("{k} 所需的机械臂超出可用接触面"));
            }
        };
        for _ in 0..arms {
            lanes.push((
                k,
                hand,
                rate * n.loading_fraction(k) / arms as f64,
                plan.inputs_s.contains_key(k),
            ));
        }
    }
    lanes.sort_by_key(|(_, _, _, external)| !external);
    let mut groups: [Vec<_>; 4] = Default::default();
    let order = if trial % 2 == 0 {
        [W, N, S, E]
    } else {
        [W, S, N, E]
    };
    for (index, (k, arm, q, external)) in lanes.into_iter().enumerate() {
        let best = order
            .iter()
            .copied()
            .filter(|&d| groups[d as usize].len() < side as usize)
            .min_by_key(|&d| {
                let len = groups[d as usize].len();
                let exposure = if external {
                    match d {
                        W => 0,
                        E => 2 * side,
                        _ => side,
                    }
                } else {
                    0
                };
                let cost = if !external && trial % 3 != 0 {
                    (len + usize::from(order[index % 4] != d)) as i32
                } else {
                    exposure + i32::from(len == 0) * 2 + i32::from(d != W) * len as i32
                };
                (cost, len)
            })
            .ok_or("设备没有足够的进料接触面")?;
        groups[best as usize].push((k, arm, q));
    }
    for (d, group) in groups.into_iter().enumerate() {
        let d = d as u8;
        let count = group.len() as i32;
        if count == 0 {
            continue;
        }
        let step = if count > 1 {
            ((side - 1) / (count - 1)).clamp(1, if trial % 3 == 0 { 1 } else { 2 })
        } else {
            1
        };
        let first = -(count - 1) * step / 2;
        for (i, (k, arm, q)) in group.into_iter().enumerate() {
            let offset = first + i as i32 * step;
            let p = P(0, 0)
                .step(d, side / 2 + 1)
                .step(if d % 2 == 0 { E } else { S }, offset);
            let belt = p.step(d, 1);
            g.cell.board.add(arm, p, d, json!({}))?;
            let pin = Pin::new(belt, d ^ 2);
            g.cell.board.belt(belt, pin.d)?;
            g.inlet(k, q, pin, false);
        }
    }
    g.finish()
}

// Opposing banks share a one- or two-belt aisle. The near hand reaches
// the first belt, the long hand the second. Reversing those assignments
// on the opposite face preserves the two independent item streams.
fn banks(job: &Job, n: &Node, feeds: &[(&String, f64)], trial: usize) -> Option<Vec<Block>> {
    let side = dimensions(&n.entity, 0).0;
    let long = "long-handed-inserter";
    if feeds.len() > 1 && !job.inserters.contains(long) {
        return None;
    }
    let count = n.count as usize;
    let slots = feeds
        .iter()
        .map(|&(k, v)| (job.effective_belts().input.rate(data(), k) / v / 2.).floor() as usize)
        .min()?
        .max(1);
    let by_depth = job
        .max_depth
        .map(|v| (v as usize / side as usize).max(1))
        .unwrap_or(count);
    let aspect = (count as f64 * (2. * side as f64 + 4.) / (side as f64 * 2.))
        .sqrt()
        .ceil() as usize;
    let preferred = match trial % 5 {
        0 => aspect,
        1 => count.div_ceil(2),
        2 => count.div_ceil(4),
        _ => count.div_ceil(6),
    };
    let cols = preferred.min(by_depth).min(slots).max(1);
    let packs = count.div_ceil(2 * cols);
    let mut out = Vec::new();
    for i in 0..packs {
        let m = (count + i) / packs;
        let rows = [(m + 1) / 2, m / 2];
        let inner = feeds.len().min(2);
        let pitch = side + 2 + inner as i32;
        let mut g = Block::new("node", 0);
        let r = side / 2;
        let mut tracks = BTreeMap::<(i32, &String), (i32, i32)>::new();
        for (row, &machines) in rows.iter().enumerate() {
            let center = row as i32 * pitch;
            for j in 0..machines {
                let x = j as i32 * side;
                put(&mut g.cell.board, n, P(x, center), N).ok()?;
                for (idx, &(item, q)) in feeds.iter().enumerate() {
                    let paired = idx < inner;
                    let width = if paired { inner } else { feeds.len() - inner };
                    let sign = if paired == (row == 0) { 1 } else { -1 };
                    let local = if paired && row == 1 {
                        inner - 1 - idx
                    } else {
                        idx % 2
                    };
                    let y = center + sign * (r + 1);
                    let px = x + if width == 1 {
                        0
                    } else if idx % 2 == 0 {
                        -1
                    } else {
                        1
                    };
                    let arm = if local == 0 {
                        hand(job, item, q, true).ok()?
                    } else {
                        let cap = crate::inserters::hand_capacity(long).min(data().stack(item));
                        if crate::inserters::belt_service_at(long, false, true, cap) * 0.95 < q {
                            return None;
                        }
                        long
                    };
                    let direction = if sign > 0 { S } else { N };
                    let id = g.cell.board.add(arm, P(px, y), direction, json!({})).ok()?;
                    let stroke = g.cell.board.entities[id].stroke()?;
                    if g.cell.board.get(stroke.drop.tile)?.pos != P(x, center) {
                        return None;
                    }
                    let track = tracks.entry((stroke.pickup.tile.1, item)).or_insert((0, 0));
                    track.0 = track.0.max(stroke.pickup.tile.0);
                    track.1 += 1;
                }
            }
        }
        for ((y, k), (end, arms)) in tracks {
            let pin = straight(&mut g.cell.board, k, -r, end, y).ok()?;
            let q = n.inputs_s[k] * arms as f64 / f64::from(n.count);
            g.inlet(k, q, pin, false);
        }
        out.push(finish_bank(g).ok()?);
    }
    Some(out)
}

// Part ingredients are consumed together. A full freight inventory can
// hold its inserter indefinitely while the craft inventory still needs parts.
fn contacts<'a, 'b>(n: &Node, track: &'a [&'b str]) -> Vec<(&'a [&'b str], Value)> {
    if track.len() > 1
        && track
            .iter()
            .any(|&key| n.details["cargo"].get(key).is_some())
    {
        track
            .chunks(1)
            .map(|items| {
                (
                    items,
                    json!({"use_filters":true,
            "filters":[{"index":1,"name":items[0]}]}),
                )
            })
            .collect()
    } else {
        vec![(track, json!({}))]
    }
}

fn pickup(job: &Job, n: &Node, track: &[&str], long: bool) -> Option<&'static str> {
    let kinds: &[&str] = if long {
        &[crate::inserters::LONG]
    } else {
        &["inserter", "fast-inserter", BULK]
    };
    kinds.iter().copied().find(|&arm| {
        if !job.inserters.contains(arm) {
            return false;
        }
        let share = track
            .iter()
            .map(|&k| {
                let cap = crate::inserters::hand_capacity(arm).min(data().stack(k));
                let normal = crate::inserters::belt_service_at(arm, false, true, cap);
                let service = if track.len() == 2 {
                    normal.min(crate::inserters::throughput(arm, "feed-mixed"))
                } else {
                    normal
                };
                n.inputs_s[k] / f64::from(n.count) / service / n.loading_fraction(k)
            })
            .sum::<f64>();
        share <= 0.93
    })
}

fn track_port(g: &mut Block, n: &Node, items: &[&str], share: f64, pin: Pin) {
    for (i, &item) in items.iter().enumerate() {
        let d = if items.len() == 1 {
            pin.d
        } else {
            (pin.d + [1, 3][i]) % 4
        };
        g.inlet(item, n.inputs_s[item] * share, Pin::new(pin.p, d), false);
    }
}

// Each rail has two lanes. The longitudinal path belongs to the rail,
// while perpendicular pins identify the materials on its two sides.
fn shared(
    job: &Job,
    plan: &Plan,
    n: &Node,
    side: i32,
    tracks: &[Vec<&str>],
    trial: usize,
) -> Option<Vec<Block>> {
    let r = side / 2;
    let all_external = tracks
        .iter()
        .flatten()
        .all(|k| plan.inputs_s.contains_key(*k));
    for track in tracks {
        for &k in track {
            if n.inputs_s[k] * track.len() as f64 > plan.belts.input.rate(data(), k) + EPS {
                return None;
            }
        }
    }
    let count = n.count as usize;
    if count == 1 {
        let mut g = Block::new("node", 0);
        put(&mut g.cell.board, n, P(0, 0), N).ok()?;
        let separation = i32::from(!all_external || trial % 3 == 2);
        let span = tracks
            .iter()
            .map(|v| contacts(n, v).len() as i32)
            .sum::<i32>()
            + (tracks.len() as i32 - 1) * separation;
        if span > side {
            return None;
        }
        let mut y = -span / 2;
        for track in tracks {
            let hands = contacts(n, track);
            let start = P(-r - 2, y);
            let feed = if hands.len() > 1 {
                start.step(W, 1)
            } else {
                start
            };
            if feed != start {
                g.cell.board.belt(feed, E).ok()?;
            }
            for (i, (items, attrs)) in hands.iter().enumerate() {
                let arm = pickup(job, n, items, false)?;
                let at = P(-r - 1, y);
                g.cell
                    .board
                    .belt(at.step(W, 1), if i + 1 < hands.len() { S } else { E })
                    .ok()?;
                g.cell.board.add(arm, at, W, attrs.clone()).ok()?;
                y += 1;
            }
            track_port(&mut g, n, track, 1., Pin::new(feed, E));
            y += separation;
        }
        return Some(vec![g.finish().ok()?]);
    }
    let width = tracks.len() as i32;
    if width > 2 {
        return None;
    }
    let span = tracks
        .iter()
        .map(|v| contacts(n, v).len() as i32)
        .sum::<i32>()
        + width
        - 1;
    if span > side {
        return None;
    }
    let pitch = side + 2 + width;
    let pairs = count.div_ceil(2);
    let prefer = ((pairs as f64 * (side + pitch) as f64 / side as f64)
        .sqrt()
        .ceil() as usize)
        .max(1);
    let cols = match trial % 4 {
        0 => prefer,
        1 => pairs,
        _ => pairs.div_ceil(2),
    }
    .min(pairs)
    .min(
        job.max_depth
            .map_or(pairs, |v| (v as usize / side as usize).max(1)),
    );
    let packs = pairs.div_ceil(cols);
    let mut result = Vec::new();
    for i in 0..packs {
        let total = (count + i) / packs;
        let mut g = Block::new("node", 0);
        let mut ends = vec![-r; width as usize];
        for j in 0..total {
            let bank = j % 2;
            let x = j as i32 / 2 * side;
            let center = P(x, bank as i32 * pitch);
            put(&mut g.cell.board, n, center, N).ok()?;
            let mut offset = -span / 2;
            for (idx, track) in tracks.iter().enumerate() {
                let d = if bank == 0 { S } else { N };
                let distance = if bank == 0 {
                    idx
                } else {
                    tracks.len() - idx - 1
                };
                for (items, attrs) in contacts(n, track) {
                    let arm = pickup(job, n, items, distance == 1)?;
                    let at = center.step(d, r + 1).step(E, offset);
                    let id = g.cell.board.add(arm, at, d, attrs).ok()?;
                    let stroke = g.cell.board.entities[id].stroke()?;
                    if g.cell.board.get(stroke.drop.tile)?.pos != center
                        || stroke.pickup.tile.1 != r + 2 + idx as i32
                    {
                        return None;
                    }
                    ends[idx] = ends[idx].max(stroke.pickup.tile.0);
                    offset += 1;
                }
                offset += 1;
            }
        }
        for (j, items) in tracks.iter().enumerate() {
            let start = if (all_external && tracks.len() == 1) || items.len() == 1 {
                -r
            } else {
                -r - 2 * (j as i32 + 1)
            };
            let y = r + 2 + j as i32;
            let pin = straight(&mut g.cell.board, items[0], start, ends[j], y).ok()?;
            if items.len() > 1 {
                for x in start..=ends[j] {
                    g.cell.board.tag(P(x, y), items[1]);
                }
            }
            track_port(&mut g, n, items, total as f64 / count as f64, pin);
        }
        result.push(finish_bank(g).ok()?);
    }
    Some(result)
}

/// Disjoint contacts can use the same liquid tile. The pump intake and
/// its discharge pipe are fixed before enumerating the remaining perimeter.
pub(super) fn shore(units: &mut [Block], plan: &Plan, n: &Node, trial: usize) -> Answer<bool> {
    let (item, &rate) = n.inputs_s.first_key_value().ok_or("投放臂缺少物品")?;
    let count = n.count as usize;
    let mut best = None;
    for (i, base) in units.iter().enumerate() {
        let b = &base.cell.board;
        let wet = b
            .entities
            .iter()
            .filter_map(|e| {
                let pump = plan.nodes.iter().find(|p| {
                    e.attrs["tags"]["factorithm_node"] == p.id
                        && p.entity == "offshore-pump"
                        && p.details["tile"] == n.details["tile"]
                })?;
                Some(pump.terrain(e))
            })
            .flatten()
            .collect::<BTreeSet<_>>();
        if wet.is_empty() {
            continue;
        }
        let mut sites = Vec::new();
        for &p in &wet {
            for d in [N, E, S, W] {
                let at = p.step(d, 1);
                let pickup = at.step(d, 1);
                if [at, pickup, pickup.step(d, 1)]
                    .iter()
                    .any(|t| b.occ.contains_key(t) || b.reserved.contains(t))
                {
                    continue;
                }
                sites.push((d, at));
            }
        }
        if sites.len() < count {
            continue;
        }
        let base_width = b.bounds().1 .0 - b.bounds().0 .0;
        let mut domain = Vec::new();
        for face in [N, E, S, W] {
            for reverse in [false, true] {
                let mut order = sites.clone();
                order.sort_by_key(|&(d, p)| {
                    let axis = if d % 2 == 0 { p.0 } else { p.1 };
                    ((d + 4 - face) % 4, if reverse { -axis } else { axis })
                });
                let mut taken = BTreeSet::new();
                let mut selection = Vec::new();
                for (d, at) in order {
                    if [at, at.step(d, 1), at.step(d, 2)]
                        .iter()
                        .any(|q| taken.contains(q))
                    {
                        continue;
                    }
                    taken.extend([at, at.step(d, 1), at.step(d, 2)]);
                    selection.push((d, at));
                    if selection.len() == count {
                        break;
                    }
                }
                if selection.len() != count {
                    continue;
                }
                let mut block = base.clone();
                let mut faces = BTreeSet::new();
                for &(d, at) in &selection {
                    let pickup = at.step(d, 1);
                    put(&mut block.cell.board, n, at, d)?;
                    block.cell.board.belt(pickup, d ^ 2)?;
                    block.inlet(item, rate / count as f64, Pin::new(pickup, d ^ 2), false);
                    faces.insert(d);
                }
                let block = block.finish()?;
                let size = block.cell.size;
                let score = size.area() + faces.len() as i32 * base_width;
                domain.push((score, block));
            }
        }
        domain.sort_by_key(|x| x.0);
        if domain.is_empty() {
            continue;
        }
        let index = trial % domain.iter().take_while(|x| x.0 == domain[0].0).count();
        let (score, block) = domain.swap_remove(index);
        if best.as_ref().is_none_or(|&(v, _, _)| score < v) {
            best = Some((score, i, block));
        }
    }
    if let Some((_, i, block)) = best {
        units[i] = block;
        return Ok(true);
    }
    Ok(false)
}
