//! Share the boundary columns with transfer ports. Every exposed segment
//! must have a conducting path to the rest of the grid, including the runs
//! between two adjacent material feeds.
use super::*;
mod dock;

pub(crate) fn required(job: &Job) -> bool {
    job.constraints
        .get("heat_network")
        .is_some_and(|v| v == "perimeter")
}

pub(crate) fn preferred(job: &Job) -> bool {
    !job.constraints.contains_key("heat_network") || required(job)
}

pub(super) fn frame(lo: P, hi: P) -> impl Iterator<Item = P> {
    (lo.0..hi.0)
        .flat_map(move |x| [P(x, lo.1), P(x, hi.1 - 1)])
        .chain((lo.1 + 1..hi.1 - 1).flat_map(move |y| [P(lo.0, y), P(hi.0 - 1, y)]))
}

/// A tower can replace a run along an edge. Its corner tiles warm devices,
/// but conducting the edge through the tower requires the actual sockets.
pub(super) fn path(b: &Board, lo: P, hi: P) -> Option<Vec<P>> {
    if hi.0 - lo.0 < 3 || hi.1 - lo.1 < 3 {
        return None;
    }
    let edge = |p: P| {
        (p - lo).inside(hi - lo)
            && (p.0 == lo.0 || p.0 == hi.0 - 1 || p.1 == lo.1 || p.1 == hi.1 - 1)
    };
    let mut pipes = Vec::new();
    let mut sockets = BTreeSet::new();
    for p in frame(lo, hi) {
        let Some(tower) = b.get(p).filter(|e| e.name == TOWER) else {
            pipes.push(p);
            continue;
        };
        for d in [N, E, S, W] {
            let q = p.step(d, 1);
            if !edge(q) || b.get(q).is_some_and(|e| e.pos == tower.pos) {
                continue;
            }
            let socket = crate::geometry::heating_sockets()
                .filter(|&(_, _, dir)| dir == d)
                .map(|(x, y, _)| tower.pos + P(x, y))
                .find(|&s| s.distance(q) <= 1 && (s - lo).inside(hi - lo))?;
            if let Some(next) = b.get(q).filter(|e| e.name == TOWER) {
                if !crate::geometry::heating_sockets()
                    .any(|(x, y, dir)| dir == d ^ 2 && next.pos + P(x, y) == socket.step(d, -1))
                {
                    return None;
                }
            } else if !edge(socket) {
                sockets.insert(socket);
            }
        }
    }
    pipes.extend(sockets);
    Some(pipes)
}

/// A rim position commits the two turns from the edge into the tower.
/// Check them while both the feeder and the heater are still movable.
pub(crate) fn seats(b: &Board, span: P, center: P, hand: P) -> bool {
    let mut draft = b.clone();
    if draft.add(TOWER, center, N, json!({})).is_err() {
        return false;
    }
    let Some(required) = path(&draft, P::default(), span) else {
        return false;
    };
    required
        .iter()
        .all(|&p| p != hand && draft.get(p).is_none_or(|e| e.external() || e.name == HEAT))
}

pub(crate) fn covered(b: &Board) -> bool {
    let (lo, hi) = b.bounds();
    path(b, lo, hi).is_some_and(|pipes| {
        pipes.into_iter().all(|p| {
            b.get(p).is_some_and(|e| {
                e.name == HEAT
                    || e.external()
                        && p.1 > lo.1
                        && p.1 < hi.1 - 1
                        && (p.0 == lo.0 || p.0 == hi.0 - 1)
            })
        })
    })
}

pub(crate) fn connected(b: &Board) -> bool {
    b.entities.iter().any(|e| e.name == TOWER)
        && (covered(b) || coupling::outline(b).is_some())
        && network::Network::trace(b).is_ok_and(|n| n.counts.len() == 1)
}

pub(crate) fn fixed(b: &Board) -> BTreeSet<usize> {
    let Some((lo, hi)) = coupling::outline(b).or_else(|| covered(b).then(|| b.bounds())) else {
        return BTreeSet::new();
    };
    path(b, lo, hi)
        .into_iter()
        .flatten()
        .filter_map(|p| b.occ.get(&p).copied())
        .collect()
}

pub(crate) fn reserve_face(b: &mut Board, span: P, outlet: bool) -> Answer<()> {
    let x = if outlet { span.0 - 1 } else { 0 };
    for y in 0..span.1 {
        let p = P(x, y);
        if b.get(p).is_none() {
            b.add(HEAT, p, N, json!({}))?;
        }
    }
    Ok(())
}

pub(crate) fn reserve(b: &mut Board, span: P) -> Answer<()> {
    for p in path(b, P(0, 0), span).ok_or("供热塔无法接入外框")? {
        if b.get(p).is_none() {
            b.add(HEAT, p, N, json!({}))?;
        }
    }
    Ok(())
}

pub(crate) fn bridge(b: &mut Board) -> Answer<()> {
    network::join(b, Some("perimeter"))
}

fn install(b: &mut Board) -> Answer<()> {
    connectors(b)?;
    bridge(b)
}

fn connectors(b: &mut Board) -> Answer<()> {
    let (start, end) = b.bounds();
    for (top, bottom) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let lo = start - P(0, top);
        let hi = end + P(0, bottom);
        let Some(required) = path(b, lo, hi) else {
            continue;
        };
        if required.iter().any(|&p| {
            b.get(p).is_some_and(|e| {
                e.name != HEAT
                    && !(e.external()
                        && p.1 > lo.1
                        && p.1 < hi.1 - 1
                        && (p.0 == lo.0 || p.0 == hi.0 - 1))
            })
        }) {
            continue;
        }
        for p in required {
            if b.get(p).is_none() {
                b.add(HEAT, p, N, json!({}))?;
            }
        }
        return Ok(());
    }
    Err("热网外缘被占用".into())
}

fn envelope(b: &Board, power: bool) -> (i32, i32) {
    let mut lo = i32::MAX;
    let mut hi = i32::MIN;
    for e in b
        .entities
        .iter()
        .filter(|e| e.name != HEAT && (power || !e.is_pole() && e.name != POWER))
    {
        let top = e.pos.1 - e.size.1 / 2;
        let rim = i32::from(e.name != TOWER);
        lo = lo.min(top - rim);
        hi = hi.max(top + e.size.1 + rim);
    }
    (lo, hi)
}

fn prepare(b: &Board, release: bool) -> Answer<Board> {
    if !release {
        return Ok(b.clone());
    }
    let mut copy = crate::power::without_service_grid(b).ok_or("电路信号依赖供电设施")?;
    let (lo, hi) = envelope(b, false);
    copy.remove_unwired(
        &b.entities
            .iter()
            .filter(|e| e.name == HEAT && (e.pos.1 < lo || e.pos.1 >= hi))
            .map(|e| e.pos)
            .collect(),
    );
    copy.reserved.clear();
    Ok(copy)
}

fn commission(
    mut b: Board,
    job: &Job,
    plan: &Plan,
    c: &crate::report::Candidate,
    share: bool,
) -> Answer<crate::report::Candidate> {
    let span = b.bounds().1;
    let mut shorter = b.clone();
    if forest::boundary(&mut shorter, span, share)
        .and_then(|()| bridge(&mut shorter))
        .is_ok()
        && coupling::outline(&shorter).is_some()
        && ignition::inspect(&shorter).is_ok()
    {
        b = shorter;
    }
    crate::power::reach_edge(&mut b, span, job)?;
    crate::import::check_edges(&b)?;
    let mut heating = if c.heating["self_fueled"] == true {
        let mut open = b.clone();
        if relay::expose(&mut open).is_ok_and(|n| n > 0) && self_fueled::finish(&mut open).is_ok() {
            b = open;
        }
        if let Some(rate) = c.heating["fuel"]
            .as_str()
            .and_then(|k| plan.recycle_s.get(k))
        {
            let available = rate * c.heating["heat_joules"].as_f64().unwrap_or_default();
            self_fueled::prime_hands(&mut b, available)?;
        }
        self_fueled::finish(&mut b)?
    } else {
        finish(&mut b)?
    };
    if heating["networks"] != 1 {
        return Err("热网外缘存在断路".into());
    }
    crate::progress::phase(crate::progress::Phase::Check, "校核点火和持续供热路径");
    let start = if heating["self_fueled"] == true {
        relay::connect(&mut b, &mut heating, plan)
    } else {
        None
    };
    b.check_belt_spans()?;
    plan.belts.allowed.check(&b)?;
    let mut physical = c.metrics.clone();
    if let (Some(old), Some(next)) = (
        physical.as_object_mut(),
        crate::report::estimate(&b, job, plan, &heating).as_object_mut(),
    ) {
        old.append(next);
    }
    self_fueled::record_budget(&mut physical, &heating, &c.loads, plan);
    if let Some((missing, refill)) = start {
        physical["ignition_depth"] = json!(refill.depth);
        physical["ignition_devices"] = json!(refill.devices);
        physical["ignition_energy_ratio"] = json!(refill.ratio);
        physical["ignition_cycle_s"] = json!(refill.required_s);
        physical["ignition_overlap_s"] = json!(refill.overlap_s);
        physical["unreached_heaters"] = json!(missing);
    }
    let next = crate::report::Candidate {
        b,
        metrics: physical,
        heating,
        ..c.clone()
    };
    next.admit(job, plan)?;
    Ok(next)
}

pub(crate) fn apply(job: &Job, plan: &Plan, c: &mut crate::report::Candidate) -> Answer<()> {
    let mode = job.constraints.get("heat_network").and_then(Value::as_str);
    if mode.is_some_and(|s| s != "perimeter") || !c.heating.is_object() {
        return Ok(());
    }
    crate::progress::phase(crate::progress::Phase::Route, "接通热管外框和地下接口");
    let attempt = |release: bool| -> Answer<_> {
        let mut b = prepare(&c.b, release)?;
        let mut joined = b.clone();
        if install(&mut joined).is_ok() {
            b = joined;
        } else {
            connectors(&mut b)?;
        }
        let (lo, _) = b.bounds();
        if lo != P::default() {
            let mut aligned = Board::default();
            aligned.append(&b, P::default() - lo)?;
            b = aligned;
        }
        let size = b.bounds().1;
        if release {
            crate::power::install(&mut b, size, job, &plan.surface)?;
        } else {
            crate::power::reach_edge(&mut b, size, job)?;
        }
        b.finish_spans()?;
        if !covered(&b) {
            return Err("热管未覆盖外缘".into());
        }
        b = coupling::close(&b, plan)?;
        let fit = |mut board: Board| -> Answer<crate::report::Candidate> {
            bridge(&mut board)?;
            let span = board.bounds().1;
            crate::power::ports::refit(&mut board, span, job, &plan.surface)?;
            let candidate = commission(board.clone(), job, plan, c, true);
            if candidate
                .as_ref()
                .is_ok_and(|next| crate::search::heat_ready(&next.metrics))
            {
                return candidate;
            }
            // Competing covers can have the same heat radius while reaching
            // different fuel supplies. Preserve a route that can thaw first.
            let separate = commission(board, job, plan, c, false);
            match separate {
                Ok(next) if crate::search::heat_ready(&next.metrics) || candidate.is_err() => {
                    Ok(next)
                }
                _ => candidate,
            }
        };
        let alternate = dock::alternative(&b);
        let base = fit(b);
        let Some(other) = alternate.and_then(|option| fit(option).ok()) else {
            return base;
        };
        let threshold = job.warmup.as_u64().filter(|&t| t > 0).map(|target| {
            base.as_ref()
                .into_iter()
                .chain([&other])
                .filter_map(|v| self_fueled::warmup(&v.metrics).map(|(_, charge)| charge))
                .min()
                .unwrap_or_default()
                .max(target)
        });
        let score = |v: &crate::report::Candidate| {
            let num = |key: &str| v.metrics[key].as_u64().unwrap_or_default();
            (
                !crate::search::heat_ready(&v.metrics),
                threshold.is_some_and(|t| num("estimated_startup_s") > t),
                num("compact"),
                num("underground_pairs"),
                std::cmp::Reverse(num("perimeter_tower_tiles")),
                num("estimated_startup_s"),
            )
        };
        if base.as_ref().is_ok_and(|v| score(v) <= score(&other)) {
            base
        } else {
            Ok(other)
        }
    };
    // A pole alone can extend the whole material envelope. Resolve the
    // grid on the framed board if an existing pad occupies its boundary.
    let result = if envelope(&c.b, true) != envelope(&c.b, false) {
        attempt(true).or_else(|_| attempt(false))
    } else {
        attempt(false)
    };
    match result {
        Ok(next) => *c = next,
        Err(e) if mode.is_some() => return Err(e),
        Err(_) => {
            // Unframed construction replaces each fixture with a surface
            // adapter. Only this form needs a separate heat contact there.
            if extend_ports(&mut c.b)? > 0 {
                c.heating = if c.heating["self_fueled"] == true {
                    self_fueled::finish(&mut c.b)?
                } else {
                    finish(&mut c.b)?
                };
                c.metrics = crate::report::estimate(&c.b, job, plan, &c.heating);
            }
        }
    }
    Ok(())
}

/// Place the boundary against the smallest reachable material envelope
/// before choosing power poles and sensor relays. A clipped branch may
/// need a new connection on the opposite side of its closest inlet.
pub(crate) fn tighten(b: &mut Board, span: P) -> (P, P) {
    let (lo, hi) = envelope(b, true);
    if lo < 0 || hi > span.1 || hi <= lo || hi - lo >= span.1 {
        return (span, P::default());
    }
    let shift = P(0, -lo);
    let size = P(span.0, hi - lo);
    let mut inner = b.clone();
    inner.remove_unwired(
        &b.entities
            .iter()
            .filter(|e| e.name == HEAT && !(lo..hi).contains(&e.pos.1))
            .map(|e| e.pos)
            .collect(),
    );
    let mut next = Board::default();
    if next.append(&inner, shift).is_err()
        || reserve(&mut next, size).is_err()
        || !covered(&next)
        || bridge(&mut next).is_err()
        || next.open_spans().is_err()
    {
        return (span, P::default());
    }
    *b = next;
    (size, shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined() -> Answer<Board> {
        let mut b = Board::default();
        b.add(TOWER, P(5, 4), N, json!({}))?;
        for y in [1, 4, 7] {
            b.port(P(0, y), "iron-plate", false)?;
        }
        b.belt(P(9, 3), E)?;
        b.port(P(10, 3), "steel-plate", true)?;
        install(&mut b)?;
        Ok(b)
    }

    #[test]
    fn header_runs_between_ports_belong_to_one_network() -> Answer<()> {
        let mut b = joined()?;
        crate::import::check_edges(&b)?;
        let (lo, hi) = b.bounds();
        assert!(covered(&b));
        assert_eq!(network::Network::trace(&b)?.counts, [1]);
        assert_eq!(
            frame(lo, hi)
                .filter(|&p| b.get(p).unwrap().name == HEAT)
                .count(),
            (2 * (hi.0 - lo.0 + hi.1 - lo.1) - 4) as usize - b.ports.len()
        );
        let before = b.clone();
        install(&mut b)?;
        assert!(before == b);
        let mut other = Board::default();
        other.append(&b, P(-17, 4))?;
        assert!(covered(&other));
        assert_eq!(network::Network::trace(&other)?.counts, [1]);
        Ok(())
    }

    #[test]
    fn stacked_and_side_by_side_copies_conduct_without_a_lead() -> Answer<()> {
        let b = joined()?;
        let (lo, hi) = b.bounds();
        for delta in [P(hi.0 - lo.0, 0), P(0, hi.1 - lo.1)] {
            let mut pair = b.clone();
            pair.append(&b, delta)?;
            assert_eq!(network::Network::trace(&pair)?.counts, [2]);
        }
        Ok(())
    }

    #[test]
    fn an_incomplete_edge_never_exempts_occupied_inlet_columns() -> Answer<()> {
        let mut b = joined()?;
        assert!(covered(&b));
        b.remove_unwired(&BTreeSet::from([b.bounds().0]));
        assert!(!covered(&b));
        assert!(crate::import::check_edges(&b).is_err());
        Ok(())
    }

    #[test]
    fn tower_shoulders_use_both_sockets_and_survive_pruning() -> Answer<()> {
        let mut b = Board::default();
        b.add(TOWER, P(5, 1), N, json!({}))?;
        let size = P(12, 8);
        reserve(&mut b, size)?;
        for p in [P(3, 1), P(7, 1)] {
            assert_eq!(b.get(p).unwrap().name, HEAT);
        }
        assert_eq!(coupling::outline(&b), Some((P(0, 0), size)));
        assert_eq!(network::Network::trace(&b)?.counts, [1]);
        let mut short = b.clone();
        forest::boundary(&mut short, size, true)?;
        assert_eq!(coupling::outline(&short), coupling::outline(&b));
        let mut missing = b.clone();
        missing.remove_unwired(&BTreeSet::from([P(7, 1)]));
        assert_eq!(network::Network::trace(&missing)?.counts, [1]);
        assert_eq!(coupling::outline(&missing), None);
        assert!(!covered(&missing));
        let mut pair = Board::default();
        pair.append(&short, P::default())?;
        pair.append(&short, P(0, -size.1))?;
        assert_eq!(network::Network::trace(&pair)?.counts, [2]);
        assert!(network::columns(&short).contains(&5));
        assert!(!network::columns(&short).contains(&4));
        Ok(())
    }

    #[test]
    fn opposing_tower_sockets_can_turn_a_corner_without_a_parallel_rim() -> Answer<()> {
        let mut b = Board::default();
        b.add(TOWER, P(1, 1), N, json!({}))?;
        b.add(TOWER, P(4, 1), N, json!({}))?;
        reserve(&mut b, P(11, 8))?;
        assert_eq!(b.get(P(1, 3)).unwrap().name, HEAT);
        assert_eq!(b.get(P(6, 1)).unwrap().name, HEAT);
        assert_eq!(network::Network::trace(&b)?.counts, [2]);
        assert!(covered(&b));
        crate::import::check_edges(&b)?;
        let mut shifted = Board::default();
        shifted.add(TOWER, P(2, 1), N, json!({}))?;
        shifted.add(TOWER, P(5, 2), N, json!({}))?;
        assert!(reserve(&mut shifted, P(11, 8)).is_ok());
        assert!(!covered(&shifted));
        Ok(())
    }

    #[test]
    fn tightening_can_place_a_heater_on_the_frame() -> Answer<()> {
        let mut b = Board::default();
        b.add(TOWER, P(6, 2), N, json!({}))?;
        b.belt(P(3, 6), E)?;
        let size = P(12, 8);
        reserve(&mut b, size)?;
        b.add(HEAT, P(6, 4), N, json!({}))?;
        bridge(&mut b)?;
        let (span, offset) = tighten(&mut b, size);
        assert_eq!((span, offset), (P(12, 7), P(0, -1)));
        assert_eq!(b.get(P(6, 0)).unwrap().name, TOWER);
        assert!(connected(&b));
        Ok(())
    }
}
