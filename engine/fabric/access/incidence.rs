//! Compare material annotations to physical belt contacts after placement.
//! Occupied neighbors can be present before routing or exposed by edits.
use super::*;
use crate::contacts::Lane;

fn incompatible(b: &Board, p: P) -> Option<P> {
    let src = b.get(p)?;
    if !src.emits_belt() || src.cargo.is_empty() {
        return None;
    }
    let q = p.step(src.d, 1);
    let sink = b.get(q)?;
    if sink.cargo.is_empty()
        || ![Lane::Left, Lane::Right]
            .iter()
            .any(|&lane| b.entrance(sink, src.d, lane).is_some())
    {
        return None;
    }
    if src.cargo.iter().flat_map(|k| k.split('|')).any(|k| {
        sink.cargo
            .iter()
            .flat_map(|s| s.split('|'))
            .any(|item| item == k)
    }) {
        return None;
    }
    Some(q)
}

pub(crate) fn isolate(b: &mut Board) -> (usize, usize) {
    let mut pickups = BTreeSet::new();
    let mut fixed = BTreeSet::new();
    for e in &b.entities {
        if let Some(stroke) = e.stroke() {
            pickups.insert(stroke.pickup.tile);
            fixed.insert(stroke.drop.tile);
        }
        if let Some(drop) = e.ejection() {
            fixed.insert(drop.tile);
        }
    }
    for &[a, _, z, _] in &b.wires {
        for i in [a, z] {
            fixed.extend(b.entities[i - 1].tiles());
        }
    }
    // A hand can move upstream of the end of its track. An unused belt
    // beyond the pickup can still feed a neighboring track continuously.
    let mut terminals=pickups;
    for e in &b.entities {
        if e.name.ends_with("transport-belt") && !e.cargo.is_empty() {
            let p=e.pos;
            let q=p.step(e.d,1);
            if b.get(q).is_some_and(|other|other.name.ends_with("transport-belt"))
                && DIRS.into_iter().any(|v| v!=e.d && feeds(b,q.step(v,-1),v)) {
                terminals.insert(p);
            }
        }
    }
    let mut changed = 0;
    let mut unresolved = 0;
    for p in terminals {
        let Some(q) = incompatible(b, p) else {
            continue;
        };
        let id = b.occ[&p];
        let e = &b.entities[id];
        let d = e.d;
        let approach = b.bend(e).unwrap_or(d);
        // Rotating a terminal preserves lane ownership only with
        // exactly one incoming stream and no discharge onto this tile.
        if !fixed.contains(&p)
            && !fixed.contains(&q)
            && e.name.ends_with("transport-belt")
            && e.attrs.get("control_behavior").is_none()
            && feeds(b, p.step(approach, -1), approach)
            && DIRS
                .into_iter()
                .filter(|&v| v != approach)
                .all(|v| !feeds(b, p.step(v, -1), v))
        {
            let turn = DIRS
                .into_iter()
                .filter(|&angle| angle != d && angle != approach ^ 2)
                .filter(|&angle| {
                    let dest = p.step(angle, 1);
                    !receive(b, dest, angle)
                        && !b.get(dest).is_some_and(|next| {
                            [Lane::Left, Lane::Right]
                                .into_iter()
                                .any(|side| b.entrance(next, angle, side).is_some())
                        })
                })
                .max_by_key(|&angle| {
                    b.get(p.step(angle, 1))
                        .is_some_and(|n| n.name.ends_with("inserter"))
                });
            if let Some(angle) = turn {
                b.entities[id].d = angle;
                changed += 1;
                continue;
            }
        }
        unresolved += 1;
    }
    (changed, unresolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn overhang_after_a_pickup_does_not_feed_the_next_track() {
        for d in DIRS {
            for side in [(d+1)%4,(d+3)%4] {
                let mut b=Board::default();
                let end=P(7,7);
                let next=end.step(d,1);
                for p in [end.step(d,-1),end] {
                    b.belt(p,d).unwrap();
                    b.tag(p,"copper-plate");
                }
                let hand=end.step(d,-1).step(side,1);
                b.add(BULK,hand,side^2,json!({})).unwrap();
                for (p,dir) in [(next.step(side,-1),side),(next,d),(next.step(d,1),d)]{
                    b.belt(p,dir).unwrap();
                    b.tag(p,"iron-plate");
                }
                assert_eq!(incompatible(&b,end),Some(next));
                assert_eq!(isolate(&mut b),(1,0));
                assert_eq!(incompatible(&b,end),None);
                assert_eq!(b.bend(b.get(next).unwrap()),Some(side));
                assert_eq!(isolate(&mut b),(0,0));
            }
        }
    }

    #[test]
    fn final_contacts_include_neighbors_present_before_routing() {
        for d in 0..4 {
            for turn in [1, 3] {
                let mut b = Board::default();
                let p = P(5, 5);
                let side = (d + turn) % 4;
                for q in [p.step(d, -1), p] {
                    b.belt(q, d).unwrap();
                    b.tag(q, "iron-plate");
                }
                let hand = p.step(side, 1);
                b.add(BULK, hand, side ^ 2, json!({})).unwrap();
                let q = p.step(d, 1);
                b.belt(q, side).unwrap();
                b.tag(q, "copper-plate");
                assert_eq!(incompatible(&b, p), Some(q));
                assert_eq!(isolate(&mut b), (1, 0));
                assert_eq!(isolate(&mut b), (0, 0));
                assert_eq!(b.get(hand).unwrap().stroke().unwrap().pickup.tile, p);
                assert_eq!(b.get(p).unwrap().d, side);
            }
        }
    }
}
