//! Opposing rows draw from one west-side interface. Rotating the machines
//! around the common aisle leaves every supply branch on the same boundary.
use super::*;

pub(super) fn assemble(
    job: &Job,
    plan: &Plan,
    part: &Tile,
    cfg: &mut Proposal,
    pitch: i32,
    pairs: i32,
    width: i32,
) -> Answer<(Board, P, usize)> {
    if part.pins.iter().any(|(p, _, out)| *out || p.0 != 0) {
        return Err("分区共用供料需要左侧入口".into());
    }
    let depth = part.size.0 - 1;
    let (mut b, band, passes) = cross(job, plan, part, pairs, pitch, width, &mut cfg.guide)?;
    let size = P(width + 2, depth * 2 + band);
    if i64::from(size.0) * i64::from(size.1) > BOARD_TILES {
        return Err("分区供料超过合并预算".into());
    }
    if job.max_depth.is_some_and(|cap| width > cap) {
        return Err(format!("组合分区进深至少 {width} 格"));
    }
    if job.max_interface.is_some_and(|cap| size.1 > cap) {
        return Err(format!("组合分区宽度至少 {} 格", size.1));
    }
    let mut lower = part.body.clone();
    lower.rotate_cw();
    let mut upper = lower.clone();
    upper.rotate_cw();
    upper.rotate_cw();
    let mut joined = Board::default();
    b.reserved.clear();
    joined.append(&b, P(0, depth))?;
    for i in 0..pairs {
        joined.append(&upper, P(1 + i * pitch, depth + 1))?;
        joined.append(&lower, P(size.0 - 1 - i * pitch, depth + band - 1))?;
    }
    if joined.entities.len() > BOARD_ENTITIES {
        return Err("组合分区超过实体预算".into());
    }
    cfg.transverse = Some(false);
    Ok((joined, size, passes))
}

/// A quarter turn preserves lane identity relative to the direction
/// of travel. Both sides contribute to the same physical inlet count.
fn cross(
    job: &Job,
    plan: &Plan,
    tile: &Tile,
    rows: i32,
    pitch: i32,
    h: i32,
    guide: &mut Option<i32>,
) -> Answer<(Board, i32, usize)> {
    let mut total = BTreeMap::<&str, f64>::new();
    for (pos, k, _) in &tile.pins {
        *total.entry(k).or_default() += tile.feeder_load.get(pos).copied().unwrap_or(1.);
    }
    let first = guide.unwrap_or(
        2 + 2 * rows * tile.pins.iter().filter(|p| !data().is_fluid(&p.1)).count() as i32,
    );
    let last = guide.unwrap_or((first + 14).min(pipeline::GAME_LIMIT));
    let mut reason = String::new();
    for band in (first..=last).step_by(2) {
        let size = P(h + 2, band);
        fabric::check_grid(size)?;
        let mut entry = Block::new("row", 0);
        let mut graph = Graph::default();
        let mut counts = BTreeMap::new();
        let mut liquids = BTreeMap::<(i32, String), Vec<P>>::new();
        for (pos, k, _) in &tile.pins {
            for j in 0..rows {
                let x = pos.1 + j * pitch + 1;
                for (p, d) in [(P(x, 0), N), (P(h + 1 - x, band - 1), S)] {
                    if data().is_fluid(k) {
                        liquids
                            .entry((p.0 / pipeline::LIMIT, k.clone()))
                            .or_default()
                            .push(p);
                        continue;
                    }
                    let mut lanes = 0;
                    let mut rate = 0f64;
                    let mut cap = f64::INFINITY;
                    for key in k.split('|') {
                        lanes += 1;
                        rate = rate.max(
                            *plan
                                .inputs_s
                                .get(key)
                                .ok_or_else(|| format!("未知分区物料 {key}"))?,
                        );
                        cap = cap.min(plan.belts.input.rate(data(), key));
                    }
                    let demand = rate * f64::from(lanes) / 2.;
                    let flow = demand * tile.feeder_load.get(pos).copied().unwrap_or(1.)
                        / (total[k.as_str()] * f64::from(rows));
                    let nominal = 2. * demand / cap;
                    let requested = job
                        .floor
                        .get("inlet_reserve")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.);
                    let belts = (nominal / (1. - requested) - crate::plan::EPS).ceil() as usize;
                    counts.insert(k.clone(), belts.max(1));
                    graph.external.push(Endpoint {
                        owner: 0,
                        port: entry.cell.inputs.len(),
                    });
                    entry.cell.board.belt(p, d)?;
                    for key in k.split('|') {
                        entry.cell.board.tag(p, key);
                    }
                    entry.inlet(k, flow, Pin::new(p, d), true);
                }
            }
        }
        let taps = liquids.values().flatten().copied().collect::<BTreeSet<_>>();
        for x in 0..h + 1 {
            for y in [0, band - 1] {
                let p = P(x, y);
                if entry.cell.board.get(p).is_none() && !taps.contains(&p) {
                    entry.cell.board.reserved.insert(p);
                }
            }
        }
        match feed::route(
            job,
            plan,
            size,
            h + 1,
            entry,
            graph,
            counts,
            liquids,
            Vec::new(),
        ) {
            Ok((board, rounds)) => {
                *guide = Some(band);
                return Ok((board, band, rounds));
            }
            Err(e) => reason = e,
        }
    }
    Err(format!("分区中央供料无法连通。{reason}"))
}
