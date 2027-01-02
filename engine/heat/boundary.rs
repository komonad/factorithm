//! Cold-side logistics require a heated surface contact on each physical
//! belt or pipe mouth, including the two ends of an inlet crossing.
use super::*;

/// The inner tile at each port belongs to its pipe or belt. A heater just
/// above or below that tile can serve both neighbouring rows.
pub(crate) fn bank_access(
    b: &Board,
    size: P,
    occupied: &BTreeSet<i32>,
    P(x, row): P,
    count: i32,
    stride: i32,
) -> bool {
    let approach = if x == 0 { 1 } else { x - 1 };
    let last = row + (count - 1) * stride;
    let proposed = |y| (row..=last).contains(&y) && (y - row) % stride == 0;
    let free = |p: P| {
        p.inside(size)
            && !b.reserved.contains(&p)
            && !b.heat_clearance.contains(&p)
            && !b.occ.contains_key(&p)
    };
    let toward = if x == 0 { E } else { W };
    let can_heat = |mut y: i32, step| {
        while free(P(approach, y)) && !proposed(y) && !occupied.contains(&y) {
            let p = P(approach, y);
            let q = p.step(toward, 1);
            if free(q)
                || b.get(q).is_some_and(|e| {
                    e.name == HEAT
                        || e.name == TOWER
                            && crate::geometry::heating_sockets()
                                .any(|(dx, dy, _)| e.pos + P(dx, dy) == p)
                })
            {
                return true;
            }
            y += step;
        }
        false
    };
    // A new inlet can close the last exit from a slot alongside a tower.
    let covered = |y| {
        can_heat(y - 1, -1)
            || can_heat(y + 1, 1)
            || square(P(x, y), 3).any(|p| {
                b.get(p)
                    .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER))
            })
    };
    (0..count).all(|i| covered(row + i * stride))
        && b.ports.iter().all(|(p, _, _)| p.0 != x || covered(p.1))
}

pub(crate) fn extend_ports(b: &mut Board) -> Answer<usize> {
    let (lo, hi) = b.bounds();
    let mut count = 0;
    let mut edges = b.ports.iter().map(|(p, _, _)| *p).collect::<Vec<_>>();
    edges.sort_unstable();
    for p in edges {
        let reach = square(p, 3).collect::<Vec<_>>();
        if reach.iter().any(|&q| {
            b.get(q)
                .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER))
        }) {
            continue;
        }
        let inside = |q: P| q.0 > lo.0 && q.0 < hi.0 - 1 && q.1 >= lo.1 && q.1 < hi.1;
        let mut queue = VecDeque::new();
        let mut parent = BTreeMap::new();
        for q in reach {
            if inside(q) && b.get(q).is_none() {
                queue.push_back(q);
                parent.insert(q, p);
            }
        }
        let mut end = None;
        while let Some(q) = queue.pop_front() {
            if q.neighbors().into_iter().any(|r| {
                b.get(r).is_some_and(|e| {
                    e.name == HEAT
                        || (e.name == TOWER
                            && crate::geometry::heating_sockets()
                                .any(|(dx, dy, _)| e.pos + P(dx, dy) == q))
                })
            }) {
                end = Some(q);
                break;
            }
            for r in q.neighbors() {
                if inside(r) && b.get(r).is_none() && !parent.contains_key(&r) {
                    parent.insert(r, q);
                    queue.push_back(r);
                }
            }
        }
        let mut q = end.ok_or_else(|| format!("施工接口 {p:?} 无法连接供热管"))?;
        while q != p {
            b.add(HEAT, q, N, json!({}))?;
            count += 1;
            q = parent[&q];
        }
    }
    Ok(count)
}

/// A burner on the interior mouth of an inlet uses the same cold-start
/// contract as one picking up immediately after the external adapter.
pub(crate) fn buried_supply(b: &Board, pickup: P) -> Option<P> {
    let end = b.get(pickup)?;
    let tier = BeltTier::by_name(&end.name)?;
    if end.name != tier.underground || end.d != E || end.attrs["type"] != "output" {
        return None;
    }
    let start = (1..=tier.reach()).find_map(|dx| {
        b.get(pickup.step(W, dx))
            .filter(|e| e.name == end.name && e.d % 2 == E % 2)
    })?;
    if start.attrs["type"] != "input" || start.d != E {
        return None;
    }
    let p = start.pos.step(W, 1);
    let loader = b.get(p)?;
    (loader.name == LOAD
        && loader.d == E
        && loader.attrs["type"] == "output"
        && b.get(start.pos.step(E, 1))
            .is_some_and(|e| matches!(e.name.as_str(), HEAT | TOWER)))
    .then_some(p)
}

pub(super) fn prime(b: &mut Board, heat: &mut Value) -> Answer<()> {
    let fuel = heat["fuel"].as_str().ok_or("供热燃料缺失")?;
    let mut count = 0;
    for (i, n) in ignition(b, fuel)? {
        b.entities[i].attrs["items"] = self_fueled::requests(fuel, n)?;
        count += n;
    }
    heat["seed"] = json!(count);
    heat["belt_start"] = json!(true);
    Ok(())
}

/// A frozen inlet belt cannot bootstrap its own feed. Estimate the energy
/// for the tower and the surrounding branches up to the first warm pickup.
pub(crate) fn ignition(board: &Board, fuel: &str) -> Answer<Vec<(usize, u32)>> {
    let t = &data().thermal;
    let distance = super::distances(board, true)?;
    let heat = t.fuels.get(fuel).ok_or("无效的供热燃料")? * t.effectivity;
    let slots = data()
        .inventory_stack(fuel)
        .filter(|&s| s > 0)
        .ok_or("缺少燃料堆叠上限")?;
    let limit = 2 * slots as u32;
    let mut requests = Vec::new();
    for arm in board
        .entities
        .iter()
        .filter(|e| e.name == "burner-inserter")
    {
        let pickup = arm.pos.step(arm.d, 1);
        let Some(inlet) = board.get(pickup) else {
            continue;
        };
        let buried = buried_supply(board, pickup);
        if inlet.name != LOAD && buried.is_none() {
            continue;
        }
        let drop = arm.pos.step(arm.d, -1);
        if board.get(drop).is_none_or(|e| e.name != TOWER) {
            continue;
        }
        let reach = std::iter::once(inlet)
            .chain(buried.and_then(|p| board.get(p.step(E, 1))))
            .map(|e| {
                e.contact()
                    .filter_map(|p| distance.get(&p))
                    .min()
                    .ok_or("点火用燃料带缺少热管接触")
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .max()
            .unwrap();
        // Heat spreads along the pipe at a minimum one-degree gradient.
        // Allow a quarter second of full firing for the feeder to engage.
        let rise = t.freezing - 15. + *reach as f64 + tower_watts() / (4. * t.tower_capacity);
        let network = distance
            .values()
            .map(|&n| (rise - n as f64).max(0.))
            .sum::<f64>();
        let energy = rise * t.tower_capacity + network * t.pipe_capacity;
        let units = (energy / heat).ceil() as u32;
        requests.push((board.occ[&drop], units.clamp(1, limit)));
    }
    if requests.is_empty() {
        return Err("缺少供热塔点火臂".into());
    }
    Ok(requests)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_empty_slot_beside_the_tower_needs_a_path_out() -> Answer<()> {
        let mut b = Board::default();
        let size = P(12, 11);
        b.port(P(0, 5), "solid-fuel", false)?;
        b.add("burner-inserter", P(1, 5), W, json!({}))?;
        b.add(TOWER, P(3, 5), N, json!({}))?;
        b.port(P(0, 3), "iron-plate", false)?;
        let rows = BTreeSet::from([3, 5]);
        assert!(bank_access(&b, size, &rows, P(0, 8), 2, 1));
        assert!(!bank_access(&b, size, &rows, P(0, 7), 2, 1));
        assert!(!bank_access(&b, size, &rows, P(0, 7), 1, 1));
        assert!(bank_access(&b, size, &BTreeSet::new(), P(11, 1), 2, 1));
        assert!(!bank_access(&b, size, &BTreeSet::new(), P(11, 1), 3, 1));
        Ok(())
    }

    #[test]
    fn adjoining_inlets_share_one_branch_inside_the_body() -> Answer<()> {
        let mut b = Board::default();
        b.port(P(0, 0), "crude-oil", false)?;
        b.port(P(0, 2), "ammoniacal-solution", false)?;
        b.port(P(5, 1), "ice-platform", true)?;
        b.add(HEAT, P(4, 1), N, json!({}))?;
        assert_eq!(extend_ports(&mut b)?, 3);
        for x in 1..=4 {
            assert_eq!(b.get(P(x, 1)).unwrap().name, HEAT);
        }
        assert_eq!(extend_ports(&mut b)?, 0);
        Ok(())
    }
}
