//! Choose a rim socket after determining the material crossing columns.
//! The inserter can use any tile of the same source inventory. The heater
//! can receive on any tile of its facing edge.
use super::*;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Pose {
    center: P,
    hand: P,
    dir: u8,
}

fn choices(b: &Board, lo: P, hi: P, at: P) -> Vec<Pose> {
    let tower = b.get(at).unwrap();
    let Some(arm) = b.entities.iter().find(|e| {
        e.name == "burner-inserter" && b.get(e.pos.step(e.d, -1)).is_some_and(|m| m.pos == at)
    }) else {
        return vec![];
    };
    let Some(source) = b.get(arm.pos.step(arm.d, 1)) else {
        return vec![];
    };
    let Some(item) = arm.attrs["filters"][0]["name"].as_str() else {
        return vec![];
    };
    if !data()
        .recipes
        .get(&source.recipe)
        .is_some_and(|r| r.outputs.iter().any(|(k, _)| k == item))
    {
        return vec![];
    }
    let inside = |p: P| (p - lo).inside(hi - lo);
    let edge = |p: P| p.0 == lo.0 || p.0 == hi.0 - 1 || p.1 == lo.1 || p.1 == hi.1 - 1;
    if tower.tiles().any(edge) {
        return vec![];
    }
    let free = |p: P| {
        inside(p)
            && !b.heat_clearance.contains(&p)
            && !b.reserved.contains(&p)
            && b.get(p)
                .is_none_or(|e| e.pos == at || e.pos == arm.pos || e.name == HEAT)
    };
    let mut candidates = Vec::new();
    let radius = tower.size.0 / 2;
    for grip in source.tiles() {
        for dir in [N, E, S, W] {
            let hand = grip.step(dir, -1);
            if !free(hand) || edge(hand) {
                continue;
            }
            for shift in -radius..=radius {
                let center = hand.step(dir, -radius - 1).step(dir + 1, shift);
                if tiles(center, tower.size).any(edge) && tiles(center, tower.size).all(free) {
                    candidates.push(Pose { center, hand, dir });
                }
            }
        }
    }
    candidates.sort_by_key(|p| (p.center.distance(at), p.hand.distance(arm.pos), *p));
    candidates
}

fn place(b: &Board, lo: P, hi: P, at: P, pose: Pose) -> Option<Board> {
    let old = b
        .entities
        .iter()
        .find(|e| {
            e.name == "burner-inserter" && b.get(e.pos.step(e.d, -1)).is_some_and(|m| m.pos == at)
        })?
        .pos;
    let body = b.get(at)?.size;
    let cuts = tiles(pose.center, body)
        .chain([pose.hand])
        .filter(|&p| b.get(p).is_some_and(|e| e.name == HEAT))
        .collect::<BTreeSet<_>>();
    if b.wires
        .iter()
        .flat_map(|w| [w[0], w[2]])
        .any(|n| cuts.contains(&b.entities[n - 1].pos))
    {
        return None;
    }
    let mut draft = b.clone();
    draft.remove_unwired(&cuts);
    let tower = draft.occ[&at];
    let arm = draft.occ[&old];
    for p in tiles(at, body).chain([old]) {
        draft.occ.remove(&p);
    }
    draft.entities[tower].pos = pose.center;
    draft.entities[arm].pos = pose.hand;
    draft.entities[arm].d = pose.dir;
    draft.move_anchors(&BTreeMap::from([(old, pose.hand)]));
    draft
        .occ
        .extend(tiles(pose.center, body).map(|q| (q, tower)));
    draft.occ.insert(pose.hand, arm);
    for p in path(&draft, lo, hi)? {
        match draft.get(p) {
            Some(e) if e.name == HEAT => (),
            Some(_) => return None,
            None => {
                draft.add(HEAT, p, N, json!({})).ok()?;
            }
        }
    }
    draft.finish_spans().ok()?;
    let size = draft.bounds().1;
    super::super::grow(&mut draft, size, &[], &[]).ok()?;
    bridge(&mut draft).ok()?;
    coupling::outline(&draft)?;
    draft.check_belt_spans().ok()?;
    crate::pipeline::connections(&draft).ok()?;
    Some(draft)
}

pub(super) fn alternative(b: &Board) -> Option<Board> {
    let (lo, hi) = coupling::outline(b)?;
    let mut joined = None;
    for at in b.entities.iter().filter(|e| e.name == TOWER).map(|e| e.pos) {
        let base = joined.as_ref().unwrap_or(b);
        let best = choices(base, lo, hi, at)
            .into_iter()
            .filter_map(|p| place(base, lo, hi, at, p))
            .min_by_key(|v| {
                (
                    v.entities.iter().filter(|e| e.name == HEAT).count(),
                    v.tunnels.len(),
                )
            });
        if let Some(next) = best {
            joined = Some(next);
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inlet_column_and_the_burner_can_choose_their_contacts_together() -> Answer<()> {
        let mut b = Board::default();
        let size = P(15, 12);
        let maker = P(3, 8);
        let id = b.add("chemical-plant", maker, N, json!({}))?;
        b.entities[id].recipe = "solid-fuel-from-ammonia".into();
        self_fueled::install(&mut b, P(2, 4), S, -1, "solid-fuel", 100)?;
        reserve(&mut b, size)?;
        bridge(&mut b)?;
        let joined = alternative(&b).ok_or("供热塔未接入可达外框")?;
        assert!(connected(&joined));
        let burner = joined
            .entities
            .iter()
            .find(|e| e.name == "burner-inserter")
            .unwrap();
        let tower = joined.get(burner.pos.step(burner.d, -1)).unwrap();
        assert_eq!(tower.name, TOWER);
        assert!(tower.tiles().any(|p| p.0 == 0));
        assert_eq!(joined.get(burner.pos.step(burner.d, 1)).unwrap().pos, maker);
        let [a, _, z, _] = joined.wires[0];
        assert_eq!(joined.entities[a - 1].pos, tower.pos);
        assert_eq!(joined.entities[z - 1].pos, burner.pos);
        assert_eq!(crate::report::metrics(&joined)["perimeter_tower_tiles"], 3);
        Ok(())
    }
}
