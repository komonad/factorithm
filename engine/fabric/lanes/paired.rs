//! Material reachability on a finished two-ingredient belt network. This
//! proves lane separation, not timing or a split ratio under backpressure.
use super::*;

fn trace(b: &Board) -> Answer<BTreeMap<P, [Option<&str>; 2]>> {
    let mouths = b
        .tunnels
        .iter()
        .filter(|t| t.layer != 3)
        .map(|t| (t.a, t.b))
        .collect::<BTreeMap<_, _>>();
    let mut lanes = BTreeMap::<P, [Option<&str>; 2]>::new();
    for (port, item, _) in b.ports.iter().filter(|(_, _, out)| !out) {
        let loader = b.get(*port).ok_or("缺少供料口")?;
        if !Survey::homogeneous(loader, item) {
            return Err(format!("非单料入口 {port:?}"));
        }
        let mut work = vec![
            (Pin::new(*port, loader.d), Lane::Left),
            (Pin::new(*port, loader.d), Lane::Right),
        ];
        let mut seen = BTreeSet::new();
        while let Some((from, mut lane)) = work.pop() {
            if !seen.insert((from.p, lane as u8)) {
                continue;
            }
            let p = from.next();
            let Some(e) = b.get(p) else { continue };
            if e.name == LOAD {
                return Err(format!("供料带误接边界 {p:?}"));
            }
            if e.name.ends_with("splitter") {
                if e.d != from.d || e.attrs.get("filter").is_some() {
                    return Err(format!("分流器无法保持供料车道 {p:?}"));
                }
                work.extend(e.tiles().map(|q| (Pin::new(q, e.d), lane)));
                continue;
            }
            if !e.name.ends_with("belt") {
                continue;
            }
            if from.d == e.d ^ 2 {
                return Err(format!("进料带反向对接 {p:?}"));
            }
            let end = if e.name.ends_with("underground-belt") {
                // A side entry admits just one lane. Folded rows need both.
                if from.d != e.d {
                    return Err(format!("供料带侧入地下带 {p:?}"));
                }
                *mouths
                    .get(&p)
                    .ok_or_else(|| format!("非直通地下带 {p:?}"))?
            } else {
                // A lone perpendicular predecessor is a corner. With another
                // predecessor (including two opposing feeds), it side-loads.
                if from.d != e.d
                    && DIRS
                        .into_iter()
                        .any(|d| d != from.d && access::feeds(b, p.step(d, -1), d))
                {
                    lane = Lane::deposited(e.d, from.d).ok_or("进料方向冲突")?;
                }
                p
            };
            for q in [p, end] {
                let slot = &mut lanes.entry(q).or_default()[lane as usize];
                if slot.is_some_and(|other| other != item) {
                    return Err(format!("同一车道混入不同原料 {q:?}"));
                }
                *slot = Some(item);
            }
            work.push((Pin::new(end, e.d), lane));
        }
    }
    Ok(lanes)
}

pub(crate) fn check(b: &Board, inputs: &crate::catalog::Rates) -> Answer<()> {
    let mut inlets = b
        .ports
        .iter()
        .filter(|(_, _, out)| !out)
        .map(|(_, k, _)| k)
        .collect::<Vec<_>>();
    inlets.sort();
    if !inlets.into_iter().eq(inputs.keys())
        || b.ports.iter().filter(|(_, _, out)| *out).count() != 1
    {
        return Err("折返供料需要每种原料一个入口和一个成品出口".into());
    }
    let lanes = trace(b)?;
    for arm in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
        let r = if arm.name == crate::inserters::LONG {
            2
        } else {
            1
        };
        let pickup = arm.pos.step(arm.d, r);
        let drop = arm.pos.step(arm.d, -r);
        if b.get(drop).is_some_and(|e| !e.recipe.is_empty()) {
            if !matches!(lanes.get(&pickup), Some([Some(a),Some(z)]) if a!=z) {
                return Err(format!("取料点缺少分道双料 {pickup:?}"));
            }
        } else if lanes.contains_key(&drop) {
            return Err(format!("出料臂误接进料带 {drop:?}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposing_inputs_keep_lanes_through_turns_and_bores() {
        let mut b = Board::default();
        for (y, item, d) in [(1, "coal", S), (3, "iron-ore", N)] {
            b.port(P(0, y), item, false).unwrap();
            b.belt(P(1, y), d).unwrap();
        }
        b.belt(P(1, 2), E).unwrap();
        b.belt(P(2, 2), S).unwrap();
        b.underground(P(2, 3), P(2, 6), S, 1).unwrap();
        b.belt(P(2, 7), W).unwrap();
        assert_eq!(
            trace(&b).unwrap()[&P(2, 7)],
            [Some("coal"), Some("iron-ore")]
        );
        b.entities[b.occ[&P(2, 3)]].d = E;
        assert!(trace(&b).is_err());
    }

    #[test]
    fn one_side_cannot_take_the_place_of_a_free_lane() {
        let mut b = Board::default();
        b.port(P(0, 1), "iron-ore", false).unwrap();
        b.port(P(0, 2), "coal", false).unwrap();
        b.belt(P(1, 2), N).unwrap();
        b.belt(P(1, 1), E).unwrap();
        assert!(trace(&b).is_err());
    }
}
