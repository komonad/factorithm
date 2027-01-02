//! Select one physically reachable hand per material group. A two-item
//! feed is safe with an unfiltered pickup only when the machine consumes both.
use super::pack::Floor;
use super::*;

#[derive(Default)]
struct Belt {
    contacts: BTreeSet<i32>,
    cells: BTreeSet<i32>,
}

fn center(i: usize) -> i32 {
    if i.is_multiple_of(2) {
        -(i as i32 / 2)
    } else {
        1 + i as i32 / 2
    }
}

fn stations(
    model: &Model<'_>,
    f: &Floor<'_>,
    b: &mut Board,
    belts: &mut [Belt],
) -> Answer<Vec<(P, String, bool)>> {
    let hardware = hands();
    let phase = super::pack::phase(model, f)?;
    let mut controls = vec![];
    for (i, row) in model.rows.iter().enumerate() {
        let p = f.sites[i];
        let site = |mask: Set| f.assignment.track(bits(mask).next().unwrap());
        let mut guard = |pos: P| {
            if let Some((k, high)) = row.valve {
                controls.push((pos, k.to_string(), high));
            }
        };
        match row.site {
            Site::Burner => {
                let k = site(row.feed);
                let d = if f.tracks[k] < p.1 { N } else { S };
                let item = model.items[bits(row.feed).next().unwrap()].item;
                heat::self_fueled::install(b, p, d, 0, item, 0)?;
                if p.step(d, row.size.1 / 2 + 2).1 != f.tracks[k] {
                    return Err("供热消耗点超出投料范围".into());
                }
                belts[k].contacts.insert(p.0);
            }
            Site::Recovery => {
                let k = site(row.feed);
                let m = &model.items[bits(row.feed).next().unwrap()];
                let direction = f.dir[k];
                let side = if (f.tracks[k] < p.1) == (direction == E) {
                    1
                } else {
                    -1
                };
                let mut pair =
                    crate::recovery::track_pairs(m.item, m.rate, model.job, direction, side)?
                        .into_iter()
                        .find(|q| {
                            let (lo, hi) = q.bounds();
                            hi - lo == row.size + P(0, 2)
                        })
                        .ok_or("回收占地与预留空间不符")?;
                let (lo, hi) = pair.bounds();
                let dx = p.0 - (hi.0 - lo.0) / 2 - lo.0;
                let delta = P(dx, f.tracks[k]);
                for e in &mut pair.entities {
                    let at = e.pos + delta;
                    if e.name.ends_with("inserter") {
                        guard(at);
                        if f.assignment.tracks[k].count_ones() > 1 {
                            e.attrs["filter_mode"] = json!("whitelist");
                            e.attrs["filters"] = json!([{"name":m.item,"index":1,"quality":"normal","comparator":"="}]);
                        }
                    } else if e.name.ends_with("belt") {
                        belts[k].contacts.insert(at.0);
                        belts[k].cells.insert(at.0);
                    }
                }
                b.append(&pair, delta)?;
            }
            Site::Process(index) => {
                let op = &model.plan.processes[index];
                let domain = faces::Domain::new(op, &hardware, row.count);
                let mut contacts = vec![];
                for (k, &mask) in f.assignment.tracks.iter().enumerate() {
                    let overlap = mask & row.solid();
                    if overlap == 0 {
                        continue;
                    }
                    let feed = row.feed & overlap != 0;
                    let side = if f.tracks[k] < p.1 { N } else { S };
                    let cargo = domain
                        .work
                        .iter()
                        .filter(|c| bits(overlap).any(|id| model.items[id].item == c.item))
                        .cloned()
                        .collect::<Vec<_>>();
                    if cargo.is_empty() || cargo.iter().any(|c| c.feed != feed) {
                        return Err("混带输入输出冲突".into());
                    }
                    let distance = (p.1 - f.tracks[k]).abs() - row.size.1 / 2;
                    let best = domain
                        .choices(&cargo, &mut Default::default())
                        .into_iter()
                        .filter(|c| {
                            c.side == side
                                && c.track == distance
                                && c.hand.name != STACK
                                && c.hand.name != "burner-inserter"
                        })
                        .min_by_key(|c| (c.count, c.hand.reach, c.hand.name != inserters::pickup()))
                        .ok_or_else(|| format!("{} {} 格没有可用臂", op.recipe, distance))?;
                    contacts.push((k, best, cargo));
                }
                for j in 0..row.count {
                    let (pos, mirror) = f.bank(i, j);
                    b.machine(op, pos, N)?;
                    guard(pos);
                    for (k, c, items) in &contacts {
                        let side = if mirror { c.side ^ 2 } else { c.side };
                        let d = if items[0].feed { side } else { side ^ 2 };
                        let line = if mirror && !items[0].feed {
                            f.tracks.len()
                        } else {
                            *k
                        };
                        for n in 0..c.count {
                            let along = phase[i][*k] + center(n);
                            if along.abs() > row.size.0 / 2 {
                                return Err("机械臂偏移超过机器工作面".into());
                            }
                            let arm = pos.step(side, row.size.1 / 2 + c.base).step(E, along);
                            let id = b.add(c.hand.name, arm, d, json!({}))?;
                            for item in items {
                                b.tag(arm, &item.item);
                            }
                            if items[0].feed
                                && items.len() == 1
                                && f.assignment.tracks[*k].count_ones() > 1
                            {
                                b.entities[id].attrs["filter_mode"] = json!("whitelist");
                                b.entities[id].attrs["filters"] = json!([{"index":1,"name":items[0].item,"quality":"normal","comparator":"="}]);
                            }
                            belts[line].contacts.insert(arm.0);
                        }
                    }
                }
            }
        }
    }
    Ok(controls)
}

fn connect(model: &Model<'_>, f: &Floor<'_>, b: &mut Board, mut lines: Vec<Belt>) -> Answer<()> {
    if let Some(fold) = &f.fold {
        let x = f.span.0 - 2;
        lines[fold.outlet].contacts.insert(x - 1);
        lines.last_mut().unwrap().contacts.insert(x - 1);
        let y = f.tracks[fold.outlet];
        let d = if y < fold.return_y { N } else { S };
        let mut q = P(x, fold.return_y);
        while q.1 != y {
            b.belt(q, d)?;
            q = q.step(d, 1);
        }
    }
    for (k, t) in lines.iter_mut().enumerate() {
        let (y, d, mask) = if k == f.tracks.len() {
            (f.fold.as_ref().unwrap().return_y, E, 0)
        } else {
            (f.tracks[k], f.dir[k], f.assignment.tracks[k])
        };
        for item in bits(mask) {
            let m = &model.items[item];
            if m.boundary {
                let exit = m.source.is_some();
                let x = if exit { f.span.0 - 1 } else { 0 };
                b.port(P(x, y), m.item, exit)?;
                t.contacts.insert(if exit { x - 1 } else { x + 1 });
            }
        }
        let at = |x| P(x, y);
        let sign = if d == E { 1 } else { -1 };
        let (first, last) = (
            *t.contacts.first().ok_or("空传送带")?,
            *t.contacts.last().unwrap(),
        );
        let (mut x, end) = if d == E { (first, last) } else { (last, first) };
        while (end - x) * sign >= 0 {
            if t.cells.contains(&x) {
                x += sign;
                continue;
            }
            let limit = ((end - x) * sign).min(BeltTier::by_layer(1).unwrap().routing_reach());
            let span = (1..=limit)
                .find(|&j| t.contacts.contains(&(x + sign * j)))
                .unwrap_or(limit);
            let span = span - i32::from(t.cells.contains(&(x + sign * span)));
            if span >= 2 {
                b.underground(at(x), at(x + span * sign), d, 1)?;
                x += span * sign;
            } else {
                b.belt(at(x), d)?;
            }
            x += sign;
        }
    }
    Ok(())
}

/// A heater can draw from a maker's output slots on any free edge.
/// Enumerate arm offsets independently from the three tower sockets.
pub(super) fn feeds(model: &Model<'_>, f: &Floor<'_>, b: &Board) -> Vec<(P, u8, i32)> {
    let Some(fuel) = model.fuel else {
        return vec![];
    };
    let mut pads = Vec::new();
    let mut warm = Vec::new();
    let mut makers = Vec::new();
    for e in &b.entities {
        if let Some(op) = data().recipes.get(&e.recipe) {
            if op.outputs.iter().any(|(k, _)| k == fuel) {
                makers.push(e);
                warm.push(e.pos);
                for (key, _) in &op.inputs {
                    warm.extend(
                        b.entities
                            .iter()
                            .filter(|other| {
                                data()
                                    .recipes
                                    .get(&other.recipe)
                                    .is_some_and(|r| r.outputs.iter().any(|(k, _)| k == key))
                            })
                            .map(|m| m.pos),
                    );
                    warm.extend(
                        b.ports
                            .iter()
                            .filter(|(_, k, _)| k == key)
                            .map(|(p, _, _)| *p),
                    );
                }
            }
        }
    }
    if model.compact {
        let mut need = BTreeSet::from([fuel]);
        loop {
            let n = need.len();
            for op in &model.plan.processes {
                if op.outputs.keys().any(|k| need.contains(k.as_str())) {
                    need.extend(op.inputs.keys().map(String::as_str));
                }
            }
            if need.len() == n {
                break;
            }
        }
        warm.extend(
            b.ports
                .iter()
                .filter(|(_, k, _)| need.contains(k.as_str()))
                .map(|(p, _, _)| *p),
        );
    }
    let keep = |p: P| (p - P(1, 1)).inside(f.span - P(2, 2)) && !b.occ.contains_key(&p);
    let tower = dimensions(TOWER, N);
    let rim = heat::perimeter::preferred(model.job);
    for e in makers {
        for face in [N, E, S, W] {
            let (length, width) = if face % 2 == 0 {
                (e.size.1, e.size.0)
            } else {
                (e.size.0, e.size.1)
            };
            for slot in -(width / 2)..=width / 2 {
                let hand = e.pos.step(face, length / 2 + 1).step(face + 1, slot);
                if !keep(hand) {
                    continue;
                }
                for offset in -(tower.0 / 2)..=tower.0 / 2 {
                    let center = hand.step(face, tower.0 / 2 + 1).step(face + 1, offset);
                    let interior = tiles(center, tower).all(keep);
                    if !interior
                        && (!rim
                            || !tiles(center, tower)
                                .all(|p| p.inside(f.span) && b.get(p).is_none())
                            || !heat::perimeter::seats(b, f.span, center, hand))
                    {
                        continue;
                    }
                    let sockets = crate::geometry::heating_sockets()
                        .filter(|&(x, y, _)| {
                            let p = center + P(x, y);
                            p != hand
                                && (keep(p) || !interior && p.inside(f.span) && b.get(p).is_none())
                        })
                        .count();
                    if sockets == 0 {
                        continue;
                    }
                    let depth = warm.iter().map(|&p| center.distance(p)).max().unwrap_or(0);
                    let sum = warm.iter().map(|&p| center.distance(p)).sum::<i32>();
                    pads.push((
                        (
                            depth,
                            sum,
                            interior,
                            std::cmp::Reverse(sockets),
                            offset.abs(),
                            slot.abs(),
                        ),
                        center,
                        face ^ 2,
                        offset,
                    ));
                }
            }
        }
    }
    pads.sort_unstable();
    let mut seen = BTreeSet::new();
    pads.into_iter()
        .filter_map(|((_, _, interior, _, _, _), p, d, offset)| {
            seen.insert(interior).then_some((p, d, offset))
        })
        .collect()
}

#[derive(Clone)]
pub(super) struct Draft {
    pub board: Board,
    pub controls: Vec<(P, String, bool)>,
}

pub(super) fn place(model: &Model<'_>, f: &Floor<'_>) -> Answer<Draft> {
    let mut b = Board::default();
    let mut belts = (0..f.tracks.len() + usize::from(f.fold.is_some()))
        .map(|_| Belt::default())
        .collect::<Vec<_>>();
    let mut controls = stations(model, f, &mut b, &mut belts)?;
    connect(model, f, &mut b, belts)?;
    for (&i, a) in &model.attached {
        let anchor = f.sites[i];
        let unit = a
            .options
            .iter()
            .find(|unit| {
                unit.occ.keys().all(|&rel| {
                    let p = rel + anchor;
                    (p - P(1, 1)).inside(f.span - P(2, 2)) && !b.occ.contains_key(&p)
                })
            })
            .ok_or("回收机与供货段冲突")?;
        b.append(unit, anchor)?;
        for e in &unit.entities {
            if e.name.ends_with("inserter") {
                controls.push((anchor + e.pos, a.control.0.to_string(), a.control.1));
            }
        }
    }
    Ok(Draft { board: b, controls })
}

pub(super) fn finish(
    model: &Model<'_>,
    f: &Floor<'_>,
    mut draft: Draft,
    trial: usize,
) -> Answer<Candidate> {
    let job = model.job;
    let plan = model.plan;
    let b = &mut draft.board;
    let rounds = if model.fuel.is_some() {
        heat::negotiate_headers(b, f.span, &[], job, trial)?
    } else {
        crate::fabric::route(b, f.span, &[], job.seed.wrapping_add(trial as u32))?
    };
    let (size, delta) = if model.fuel.is_some() && heat::perimeter::covered(b) {
        heat::perimeter::tighten(b, f.span)
    } else {
        (f.span, P::default())
    };
    crate::power::construction(b, size, job)?;
    crate::power::install(b, size, job, &plan.surface)?;
    for (mut p, fluid, high) in draft.controls {
        p = p + delta;
        let id = *b.occ.get(&p).ok_or("控制对象在布线时移位")?;
        heat::regulator::sensor(&fluid, b, id, high)?;
    }
    b.finish_spans()?;
    let heating = if let Some(fuel) = model.fuel {
        heat::compact_belts(b)?;
        let h = heat::self_fueled::commission(b, fuel, job)?;
        if h["fuel_per_s"].as_f64().unwrap_or_default() > plan.recycle_s[fuel] + EPS {
            return Err("回收余量不足以持续供热".into());
        }
        h
    } else {
        serde_json::Value::Null
    };
    let loads = crate::synthesis::parallel::check(job, plan, b)?;
    let metrics = report::estimate(b, job, plan, &heating);
    let result = Candidate {
        b: draft.board,
        metrics,
        heating,
        loads,
        trial,
        rounds,
        compaction_sites: None,
        dispatch: None,
        replay: serde_json::Value::Null,
    };
    result.check_placement(job, plan)?;
    Ok(result)
}
