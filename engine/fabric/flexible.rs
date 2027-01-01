//! Settings and legal inserter positions for routes sharing tile resources.
use super::*;
use crate::plan::Job;

pub(super) struct Rules {
    pub share: bool,
    pub swap_lanes: bool,
    pub movable_inputs: bool,
    pub group_inputs: bool,
    pub inventory_contacts: bool,
    pub compact: bool,
    pub rounds: usize,
    pub patience: usize,
    pub turns: bool,
    pub source_turns:bool,
    pub bury_belts: bool,
    pub hull_price: i32,
    pub cohesive: bool,
    pub outline_price: i32,
    pub express: f64,
    pub costs: router::Costs,
}

impl Rules {
    pub fn new(job: Option<&Job>, probe: bool) -> Self {
        let value = |k: &str| job.and_then(|j| j.allocation.get(k));
        let num = |k: &str, x: usize| {
            value(k)
                .and_then(|v| v.as_u64())
                .map_or(x, |v| v.min(100_000) as usize)
        };
        let flag = |k: &str, x: bool| usize::from(value(k).and_then(|v| v.as_bool()).unwrap_or(x));
        let rounds = job
            .and_then(|j| j.floor.get("rounds"))
            .and_then(|v| v.as_u64())
            .unwrap_or(150)
            .clamp(1, 100_000) as usize;
        let swap_lanes = flag("swap_lanes", false) != 0;
        Self {
            share: swap_lanes || job.is_some_and(lanes::flexible_feeds),
            swap_lanes,
            movable_inputs: flag("movable_inputs",false)!=0,
            group_inputs: flag("group_inputs",true)!=0,
            inventory_contacts: flag("inventory_contacts",false)!=0,
            compact: job
                .and_then(|j| j.design.get("compact"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            rounds: if probe {
                7
            } else if job.is_some_and(|j| j.first_route.is_some() && !j.expected) {
                rounds.min(48)
            } else {
                rounds
            },
            patience: if !probe && job.is_some_and(|j|j.floor.get("recovery_pack").is_some_and(|v|v==true)){
                (rounds/8).max(1)
            }else{0},
            turns: flag("turns", true) != 0,
            source_turns: flag("source_turns",false)!=0,
            bury_belts: false,
            hull_price:num("hull_price",0).min(64) as i32,
            cohesive: !probe && job.is_some_and(|j|j.joint_compaction!=Some(false) &&
                (j.objective=="cohesion_cost" || j.floor.get("recovery_pack").is_some_and(|v|v==true)
                || num("hull_price",0)>0)),
            outline_price: if job.is_some_and(|j|j.joint_compaction!=Some(false)
                && (j.objective=="area" || j.objective=="balanced" && j.optimize.is_empty())
                && j.design.get("shared_bank").is_some_and(|v|v==true)) {
                router::SURFACE_STEP
            }else{0},
            express: value("express").and_then(|v| v.as_f64()).unwrap_or(72.),
            costs: router::Costs {
                polish: if probe { 0 } else { num("polish", 105) as i32 },
                lock: flag("lock", true) != 0,
                branch: flag("branch", false) != 0,
                legalize: probe || flag("legalize", true) != 0,
                pipe_passes: if probe { 0 } else { num("pipe_passes", 6) },
                bend: if probe { 0 } else { num("bend_price", 50) as i32 },
                preview: probe,
                relax: !probe && num("previews", 1) != 0,
                early_bend: num("early_bend", 9) as i32,
                archive: if probe { 0 } else { num("archive", 24).min(64) },
                hardware: (!probe && (num("shorten",0)>0 || num("exchanges",0)>0)).then(||router::Hardware{
                    price:num("belt_price",62).clamp(1,1024) as i32,
                    passes:num("shorten",0).min(32),
                    extra_pairs:num("extra_pairs",0),
                    exchanges:num("exchanges",0).min(32),
                }),
            },
        }
    }
}

/// A movable arm keeps its machine, direction, belt tier and material contact.
pub(crate) fn hand_pools(b: &Board) -> Vec<(Vec<P>, Vec<P>)> {
    let mut taken = BTreeSet::new();
    if !b.hands.is_empty() {
        for &[a, _, z, _] in &b.wires {
            for id in [a, z] {
                taken.extend(b.entities[id-1].tiles());
            }
        }
    }
    let mut result = Vec::new();
    for (used, slots) in &b.hands {
        let Some(&p) = used.first() else { continue };
        let Some(first) = b.get(p).filter(|e| e.name.ends_with("inserter")) else {
            continue;
        };
        let Some(station) = crate::contacts::Station::at(b, first) else {
            continue;
        };
        let contacts = slots
            .iter()
            .copied()
            .filter(|&q| {
                !b.reserved.contains(&q)
                    && !taken.contains(&q)
                    && (b.get(q).is_none() || used.contains(&q))
                    && station.permits(b, q)
            })
            .collect::<Vec<_>>();
        if contacts.len() <= used.len()
            || !used.iter().all(|p| {
                contacts.contains(p)
                    && b.get(*p)
                        .is_some_and(|e| e.d == first.d && e.stroke().is_some_and(|s| {
                            [s.pickup.tile, s.drop.tile].contains(&station.contact(*p))
                                && [s.pickup.tile, s.drop.tile].contains(&station.machine(*p))
                        }))
            })
        {
            continue;
        }
        taken.extend(contacts.iter().copied());
        result.push((used.clone(), contacts));
    }
    result
}

pub(super) fn relocate(
    b: &mut Board,
    pools: &[(Vec<P>, Vec<P>)],
    mut mobile: BTreeMap<P, usize>,
) -> Answer<()> {
    let mut moved = BTreeMap::new();
    for (old, slots) in pools {
        for &p in old {
            let pos = if b.get(p).is_none() {
                p
            } else {
                slots
                    .iter()
                    .copied()
                    .find(|q| !old.contains(q) && b.get(*q).is_none())
                    .ok_or_else(|| format!("机械臂 {p:?} 没有可用接触点"))?
            };
            let id = mobile.remove(&p).ok_or("机械臂接触点重复")?;
            b.entities[id].pos = pos;
            b.occ.insert(pos, id);
            if pos != p {
                moved.insert(p, pos);
            }
        }
    }
    b.move_anchors(&moved);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inserters::LONG;
    use serde_json::json;

    fn reach(direction: u8) -> Board {
        let mut board = Board::default();
        let target = board.add("assembling-machine-3", P(5, 7), N, json!({})).unwrap();
        board.entities[target].recipe = "iron-gear-wheel".into();
        for x in 4..=6 {
            board.belt(P(x, 2), E).unwrap();
            board.belt(P(x, 3), W).unwrap();
        }
        board.add(LONG, P(4, 4), direction, json!({})).unwrap();
        board.hands.push((vec![P(4,4)], (4..=6).map(|x|P(x,4)).collect()));
        board
    }

    #[test]
    fn a_long_swing_crosses_the_inner_belt_without_taking_its_tier() {
        for d in [N,S] {
            let mut b = reach(d);
            assert_eq!(hand_pools(&b), b.hands);
            let index = b.occ[&P(5, 3)];
            b.entities[index].name = EXPRESS.into();
            assert_eq!(hand_pools(&b), b.hands);
            let id = b.occ[&P(5, 2)];
            b.entities[id].name = EXPRESS.into();
            assert_eq!(hand_pools(&b)[0].1, [P(4, 4), P(6, 4)]);
            b.entities[id].name = TURBO.into();
            b.entities[id].d = W;
            assert_eq!(hand_pools(&b)[0].1, [P(4, 4), P(6, 4)]);
            b.wires.push([b.occ[&P(4,4)]+1, 1, 1, 1]);
            assert!(hand_pools(&b).is_empty());
        }
    }

    #[test]
    fn rerouting_updates_the_anchor_before_grid_clearance() {
        let mut b=reach(N);
        let pools=hand_pools(&b);
        let p=P(4,4);
        let id=b.occ.remove(&p).unwrap();
        b.belt(p,E).unwrap();
        relocate(&mut b,&pools,BTreeMap::from([(p,id)])).unwrap();
        assert_eq!(b.hands[0].0,[P(5,4)]);
        assert_eq!(b.entities[id].stroke().unwrap().pickup.tile,P(5,2));
        let options=hand_pools(&b);
        assert_eq!(options[0].1,[P(5,4),P(6,4)]);
    }
}
