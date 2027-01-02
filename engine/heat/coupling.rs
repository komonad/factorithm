//! A core has one continuous perimeter. The outer mouths of the crossings
//! touch the perimeter and stay warm. Test sources sit one more tile away.
use super::*;

fn crosses(b: &Board, p: P, out: bool, fluid: bool) -> bool {
    let Some(port) = b.get(p) else {
        return false;
    };
    let dir = if out { W } else { E };
    let range = if fluid {
        if port.name != "pipe-to-ground" || port.d != dir ^ 2 {
            return false;
        }
        data().pipe_reach
    } else {
        let Some(t) = BeltTier::by_name(&port.name) else {
            return false;
        };
        if port.name != t.underground
            || port.d != E
            || port.attrs["type"] != if out { "output" } else { "input" }
        {
            return false;
        }
        t.reach()
    };
    for gap in 1..=range {
        let Some(peer) = b
            .get(p.step(dir, gap))
            .filter(|e| e.name == port.name && e.d % 2 == E % 2)
        else {
            continue;
        };
        return gap >= 2
            && (if fluid {
                peer.d == dir
            } else {
                peer.d == E && peer.attrs["type"] == if out { "input" } else { "output" }
            });
    }
    false
}

pub(crate) fn outline(b: &Board) -> Option<(P, P)> {
    if !b
        .entities
        .iter()
        .any(|e| matches!(e.name.as_str(), HEAT | TOWER))
    {
        return None;
    }
    let (mut lo, mut hi) = b.bounds();
    let mut margins = [0; 2];
    for e in b.entities.iter().filter(|e| e.external()) {
        let out = crate::import::is_output(e);
        let dir = if out { W } else { E };
        if e.pos.0 != if out { hi.0 - 1 } else { lo.0 }
            || !crosses(b, e.pos.step(dir, 1), out, e.name == FLUID)
        {
            return None;
        }
        margins[usize::from(out)] = 2;
    }
    // A construction blueprint retains the physical mouths but omits
    // the test fixtures. Its heat envelope must have the same dimensions.
    if margins == [0, 0] {
        for (i, x) in [lo.0, hi.0 - 1].into_iter().enumerate() {
            let face = |y| P(x, y);
            if (lo.1..hi.1).any(|y| b.get(face(y)).is_some())
                && (lo.1..hi.1).all(|y| {
                    b.get(face(y))
                        .is_none_or(|e| crosses(b, face(y), i != 0, e.name == "pipe-to-ground"))
                })
            {
                margins[i] = 1;
            }
        }
    }
    lo.0 += margins[0];
    hi.0 -= margins[1];
    if hi.0 - lo.0 < 3 || hi.1 - lo.1 < 3 {
        return None;
    }
    if !perimeter::path(b, lo, hi)?
        .into_iter()
        .all(|p| b.get(p).is_some_and(|e| e.name == HEAT))
    {
        return None;
    }
    Some((lo, hi))
}

fn slide(b: &mut Board, from: P, to: P) -> Answer<()> {
    let i = *b.occ.get(&from).ok_or("移动的接入点不存在")?;
    if b.occ.contains_key(&to)
        || b.entities[i].size != P(1, 1)
        || b.wires.iter().any(|&[a, _, z, _]| a == i + 1 || z == i + 1)
    {
        return Err("接入点被占用或已接线".into());
    }
    b.occ.remove(&from);
    b.occ.insert(to, i);
    b.entities[i].pos = to;
    let replace = |p: &mut P| {
        if *p == from {
            *p = to;
        }
    };
    for ps in b.pipes.values_mut().chain(b.terminals.values_mut()) {
        for p in ps {
            replace(p);
        }
    }
    for (p, _, _) in &mut b.faces {
        replace(p);
    }
    for (p, _, _) in &mut b.ports {
        replace(p);
    }
    if let Some(rate) = b.feeder_load.remove(&from) {
        b.feeder_load.insert(to, rate);
    }
    Ok(())
}

mod span;

pub(super) fn close(b: &Board, plan: &Plan) -> Answer<Board> {
    let (lo, hi) = b.bounds();
    let ports = b
        .entities
        .iter()
        .filter(|e| e.external())
        .map(|e| (e.pos, crate::import::is_output(e), e.name == FLUID))
        .collect::<Vec<_>>();
    let mut error = None;
    let contacts = span::Contacts::new(b);
    // Share a column between all ports on a face. An elbow, a wired belt
    // or a full-length underground segment may require an extra column.
    for (left, right) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        if left != 0 && !ports.iter().any(|v| !v.1) || right != 0 && !ports.iter().any(|v| v.1) {
            continue;
        }
        let attempt = || -> Answer<Board> {
            let mut draft = b.clone();
            for &(p, out, fluid) in &ports {
                span::cross(
                    &mut draft,
                    plan,
                    &contacts,
                    p,
                    out,
                    fluid,
                    if out { right } else { left },
                )?;
            }
            for p in perimeter::path(&draft, lo - P(left, 0), hi + P(right, 0))
                .ok_or("热管外框缺少供热塔接点")?
            {
                if draft.get(p).is_none() {
                    draft.add(HEAT, p, N, json!({}))?;
                }
            }
            let mut result = Board::default();
            result.append(&draft, P::default() - draft.bounds().0)?;
            if outline(&result).is_none() {
                return Err("热管外框存在缺口".into());
            }
            result.check_belt_spans()?;
            crate::pipeline::connections(&result)?;
            Ok(result)
        };
        match attempt() {
            Ok(done) => return Ok(done),
            Err(why) => {
                error = Some(why);
            }
        }
    }
    Err(error.unwrap_or_else(|| "无法跨越热管外框".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Answer<Plan> {
        let j = Job::parse(include_str!("../../examples/aquilo-120.json"))?;
        crate::plan::for_layout(&j)
    }

    fn core(plant: &Plan, branch: bool) -> Answer<Board> {
        let mut b = Board::default();
        let span = P(16, 10);
        b.add(TOWER, P(8, 5), N, json!({}))?;
        b.port(P(0, 2), "iron-plate|copper-plate", false)?;
        b.port(P(15, 3), "steel-plate", true)?;
        b.port(P(0, 6), "water", false)?;
        for x in 1..=14 {
            b.add(plant.belts.input.belt().ground, P(x, 2), E, json!({}))?;
            b.add(plant.belts.output.belt().ground, P(x, 3), E, json!({}))?;
        }
        b.pipe(P(1, 6), "water")?;
        b.pipe(P(2, 6), "water")?;
        if branch {
            b.pipe(P(1, 7), "water")?;
        }
        perimeter::reserve(&mut b, span)?;
        for x in 1..=6 {
            b.add(HEAT, P(x, 5), N, json!({}))?;
        }
        perimeter::bridge(&mut b)?;
        Ok(b)
    }

    #[test]
    fn a_closed_frame_keeps_mixed_inlets_and_straight_meters() -> Answer<()> {
        let plan = plan()?;
        let base = core(&plan, false)?;
        assert_eq!(outline(&base), None);
        let b = close(&base, &plan)?;
        let (lo, hi) = outline(&b).ok_or("缺少热管外框")?;
        assert_eq!(hi - lo, P(16, 10));
        assert_eq!(b.body_bounds().map(|(a, z)| z - a), Some(P(18, 10)));
        let crossings = b
            .tunnels
            .iter()
            .filter(|t| t.inside().any(|p| p.0 == lo.0 || p.0 == hi.0 - 1));
        assert_eq!(crossings.count(), 3);
        assert_eq!(
            b.get(P(0, 2)).unwrap().attrs["filters"][1]["name"],
            "copper-plate"
        );
        assert_eq!(b.get(P(1, 2)).unwrap().attrs["type"], "input");
        assert_eq!(b.get(P(18, 3)).unwrap().attrs["type"], "output");
        assert_eq!(b.get(P(1, 6)).unwrap().d, W);
        assert_eq!(b.get(P(3, 6)).unwrap().d, E);
        crate::import::check_edges(&b)?;
        let mut built = b.clone();
        built.remove_unwired(
            &b.entities
                .iter()
                .filter(|e| e.external())
                .map(|e| e.pos)
                .collect(),
        );
        assert_eq!(outline(&built), Some((lo, hi)));
        let end = built.tunnels[0].b;
        built.remove_unwired(&BTreeSet::from([end]));
        assert!(outline(&built).is_none());
        assert_eq!(network::Network::trace(&b)?.counts, [1]);
        let mut broken = b.clone();
        broken.remove_unwired(&BTreeSet::from([P(lo.0, 2)]));
        assert!(outline(&broken).is_none());
        let mut pair = b.clone();
        pair.append(&b, P(0, 10))?;
        assert_eq!(network::Network::trace(&pair)?.counts, [2]);
        Ok(())
    }

    #[test]
    fn a_tee_stays_in_the_core_and_the_opposite_face_keeps_its_depth() -> Answer<()> {
        let plan = plan()?;
        let b = close(&core(&plan, true)?, &plan)?;
        let (lo, hi) = outline(&b).unwrap();
        assert_eq!(hi - lo, P(17, 10));
        let tee = P(lo.0 + 2, 6);
        assert_eq!(b.get(tee).unwrap().name, "pipe");
        let graph = crate::pipeline::connections(&b)?;
        assert!(graph[&tee].contains(&tee.step(S, 1)));
        assert!(graph[&tee].contains(&tee.step(E, 1)));
        assert!(graph[&tee].contains(&tee.step(W, 1)));
        Ok(())
    }

    #[test]
    fn reuse_an_existing_tunnel_only_within_reach() -> Answer<()> {
        let p = plan()?;
        let tier = p.belts.input.belt();
        for extra in [0, 1] {
            let mut b = Board::default();
            let span = P(22, 9);
            b.port(P(0, 4), "iron-plate", false)?;
            let dx = tier.reach() - 2 + extra;
            b.underground(P(1, 4), P(1 + dx, 4), E, tier.layer)?;
            b.add(HEAT, P(2, 4), N, json!({}))?;
            perimeter::reserve(&mut b, span)?;
            let closed = close(&b, &p)?;
            let (lo, hi) = outline(&closed).unwrap();
            assert_eq!(hi - lo, span + P(extra, 0));
            assert_eq!(closed.tunnels.len(), 1 + extra as usize);
            assert!(closed
                .tunnels
                .iter()
                .all(|t| t.a.distance(t.b) <= tier.reach()));
            closed.check_belt_spans()?;
        }
        Ok(())
    }

    #[test]
    fn each_port_plans_across_the_whole_run_on_a_shared_face() -> Answer<()> {
        let plan = plan()?;
        let tier = plan.belts.input.belt();
        let size = P(24, 11);
        let mut b = Board::default();
        // Both faces have a branch that must remain inside the frame.
        for (x, d, out) in [(0, E, false), (size.0 - 1, W, true)] {
            let at = |i, y| P(x, y).step(d, i);
            b.port(at(0, 2), "water", out)?;
            for p in [at(1, 2), at(1, 3), at(2, 2)] {
                b.pipe(p, "water")?;
            }
            b.port(at(0, 5), "crude-oil", out)?;
            b.underground(at(1, 5), at(3, 5), d, 3)?;
            b.pipe(at(4, 5), "crude-oil")?;
            b.underground(at(5, 5), at(7, 5), d, 3)?;
            b.port(at(0, 8), "iron-plate", out)?;
            let (a, z) = if out {
                (at(3, 8), at(1, 8))
            } else {
                (at(1, 8), at(3, 8))
            };
            b.underground(a, z, E, tier.layer)?;
            b.add(HEAT, at(2, 8), N, json!({}))?;
        }
        perimeter::reserve(&mut b, size)?;
        let closed = close(&b, &plan)?;
        let (lo, hi) = outline(&closed).unwrap();
        assert_eq!(hi - lo, size + P(2, 0));
        assert_eq!(closed.tunnels.len(), 6);
        for (y, span) in [(2, 2), (5, 9), (8, 5)] {
            assert_eq!(
                closed
                    .tunnels
                    .iter()
                    .filter(|t| t.a.1 == y && t.a.distance(t.b) == span)
                    .count(),
                2
            );
        }
        closed.check_belt_spans()?;
        crate::pipeline::connections(&closed)?;
        Ok(())
    }

    #[test]
    fn a_short_surface_suffix_avoids_a_relay_unless_a_branch_would_open() -> Answer<()> {
        let plan = plan()?;
        let reach = data().pipe_reach;
        for blocked in [false, true] {
            let mut b = Board::default();
            let size = P(reach + 8, 10);
            b.port(P(0, 4), "water", false)?;
            b.underground(P(1, 4), P(reach + 1, 4), E, 3)?;
            for x in 2..=reach - 2 {
                b.add(HEAT, P(x, 4), N, json!({}))?;
            }
            for x in reach - 1..=reach + 1 {
                b.add(HEAT, P(x, 3), N, json!({}))?;
            }
            if blocked {
                b.pipe(P(reach + 1, 5), "crude-oil")?;
            }
            perimeter::reserve(&mut b, size)?;
            let closed = close(&b, &plan)?;
            let count = closed.tunnels.iter().filter(|t| t.layer == 3).count();
            assert_eq!(count, if blocked { 2 } else { 1 });
            let main = closed.tunnels.iter().find(|t| t.a == P(1, 4)).unwrap();
            if !blocked {
                assert_eq!(main.b, P(reach + 1, 4));
                assert_eq!(closed.get(main.b.step(E, 1)).unwrap().name, "pipe");
            }
            crate::pipeline::connections(&closed)?;
        }
        Ok(())
    }

    #[test]
    fn the_boundary_tier_can_cover_a_faster_run_until_the_first_pickup() -> Answer<()> {
        let plan = plan()?;
        let tier = plan.belts.input.belt();
        let mut b = Board::default();
        b.port(P(0, 3), "iron-plate", false)?;
        b.underground(
            P(1, 3),
            P(3, 3),
            E,
            BeltTier::by_name(EXPRESS).unwrap().layer,
        )?;
        b.add(HEAT, P(2, 3), N, json!({}))?;
        b.add(EXPRESS, P(4, 3), E, json!({}))?;
        b.add(BULK, P(4, 4), N, json!({}))?;
        perimeter::reserve(&mut b, P(13, 8))?;
        let b = close(&b, &plan)?;
        assert_eq!(b.tunnels.len(), 1);
        assert_eq!(b.tunnels[0].layer, tier.layer);
        assert_eq!(b.get(P(6, 3)).unwrap().name, EXPRESS);
        assert!(crate::belts::matches_tier(&b, P(0, 3), tier));
        Ok(())
    }

    #[test]
    fn a_burner_can_pick_up_from_the_replacement_for_its_fixture() -> Answer<()> {
        let plan = plan()?;
        let mut b = Board::default();
        let size = P(10, 8);
        b.port(P(0, 4), "solid-fuel", false)?;
        b.add("burner-inserter", P(1, 4), W, json!({}))?;
        b.add(TOWER, P(3, 4), N, json!({}))?;
        perimeter::reserve(&mut b, size)?;
        let closed = close(&b, &plan)?;
        let arm = closed
            .entities
            .iter()
            .find(|e| e.name == "burner-inserter")
            .unwrap()
            .stroke()
            .unwrap();
        assert_eq!(
            super::super::boundary::buried_supply(&closed, arm.pickup.tile),
            Some(P(0, 4))
        );
        assert_eq!(closed.get(arm.drop.tile).unwrap().name, TOWER);
        Ok(())
    }
}
