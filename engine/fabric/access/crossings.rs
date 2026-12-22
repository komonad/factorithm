//! Bring the turn next to a tunnel in line with its approach. A straight
//! crossing can yield one surface tile by going under the new mouth.
use super::*;
use serde_json::json;

struct Turn {
    path: Vec<P>,
    corner: P,
    mouth: P,
    along: u8,
    incoming: bool,
}

impl Turn {
    fn find(b: &Board, contacts: &Contacts, t: &Tunnel, incoming: bool) -> Option<Self> {
        let (tip, axis) = if incoming { (t.a, t.d) } else { (t.b, t.d ^ 2) };
        let kind = BeltTier::by_layer(t.layer)?;
        if contacts.fixed.contains(&tip) {
            return None;
        }
        let mut path = vec![tip];
        let mut dir = axis;
        let mut bends = 0;
        for _ in 0..2 * kind.routing_reach() {
            let p = path.last()?.step(dir, -1);
            let e = b.get(p)?;
            if contacts.fixed.contains(&p) || e.name != kind.ground || path.contains(&p) {
                return None;
            }
            let along = if incoming {
                if e.d != dir {
                    return None;
                }
                DIRS.into_iter().find(|&d| feeds(b, p.step(d, -1), d))?
            } else {
                e.d ^ 2
            };
            bends += i32::from(along != dir);
            path.push(p);
            dir = along;
            if along % 2 == axis % 2 || bends < 3 {
                continue;
            }
            let corner = if axis % 2 == 0 {
                P(tip.0, p.1)
            } else {
                P(p.0, tip.1)
            };
            let run = p.distance(corner);
            let mouth = corner.step(axis, 1);
            let shift = tip.distance(mouth);
            if p.step(along, run) != corner
                || tip.step(axis, shift) != mouth
                || shift == 0
                || shift + 2 > t.a.distance(t.b)
                || path.len() as i32 + shift < run + 4
            {
                continue;
            }
            if (0..=run).any(|i| {
                let q = p.step(along, i);
                contacts.fixed.contains(&q) || b.get(q).is_some() && !path.contains(&q)
            }) {
                continue;
            }
            return Some(Self {
                path,
                corner,
                mouth,
                along,
                incoming,
            });
        }
        None
    }

    fn apply(
        &self,
        b: &Board,
        index: usize,
        contacts: &Contacts,
        allow_extra: bool,
    ) -> Option<Board> {
        let t = &b.tunnels[index];
        let kind = BeltTier::by_layer(t.layer)?;
        let original = b.get(self.path[0])?;
        let mut removed: BTreeSet<P> = self.path.iter().copied().collect();
        let mut touched = Vec::new();
        let mut crossing = None;
        if let Some(e) = b.get(self.mouth) {
            let d = e.d;
            let tier = BeltTier::by_name(&e.name)?;
            if !allow_extra || d % 2 == t.d % 2 || tier.routing_reach() < 2 {
                return None;
            }
            let a = self.mouth.step(d, -1);
            let z = self.mouth.step(d, 1);
            for p in [a, self.mouth, z] {
                let belt = b.get(p)?;
                if contacts.fixed.contains(&p)
                    || belt.name != tier.ground
                    || belt.d != d
                    || !feeds(b, p.step(d, -1), d)
                    || !removed.insert(p)
                {
                    return None;
                }
            }
            if b.tunnels.iter().any(|u| {
                u.layer == tier.layer && u.d % 2 == d % 2 && u.inside().any(|p| p == a || p == z)
            }) {
                return None;
            }
            crossing = Some((a, z, d, tier, e.cargo.clone()));
        }
        let mut next = b.clone();
        next.remove_unwired(&removed);
        if let Some((a, z, d, tier, cargo)) = crossing {
            next.underground(a, z, d, tier.layer).ok()?;
            for p in [a, z] {
                next.entities[next.occ[&p]].cargo.clone_from(&cargo);
                touched.push(p);
            }
        }
        let first = *self.path.last()?;
        for i in 0..=first.distance(self.corner) {
            let p = first.step(self.along, i);
            let d = if !self.incoming {
                self.along ^ 2
            } else if p == self.corner {
                t.d
            } else {
                self.along
            };
            let n = next.add(kind.ground, p, d, json!({})).ok()?;
            next.entities[n].cargo.clone_from(&original.cargo);
            touched.push(p);
        }
        let k = if self.incoming {
            next.tunnels[index].a = self.mouth;
            "input"
        } else {
            next.tunnels[index].b = self.mouth;
            "output"
        };
        let id = next
            .add(kind.underground, self.mouth, t.d, json!({"type":k}))
            .ok()?;
        next.entities[id].cargo.clone_from(&original.cargo);
        touched.push(self.mouth);
        next.check_belt_spans().ok()?;
        let check = Contacts::new(&next);
        if touched.iter().any(|p| check.fixed.contains(p)) {
            return None;
        }
        Some(next)
    }
}

pub(crate) fn straighten(b: &mut Board, allow_extra: bool) -> usize {
    let mut count = 0;
    let mut contacts = Contacts::new(b);
    for index in 0..b.tunnels.len() {
        if b.tunnels[index].layer == 3 {
            continue;
        }
        for incoming in [true, false] {
            let Some(turn) = Turn::find(b, &contacts, &b.tunnels[index], incoming) else {
                continue;
            };
            if let Some(next) = turn.apply(b, index, &contacts, allow_extra) {
                *b = next;
                contacts = Contacts::new(b);
                count += 1;
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge(reverse: bool) -> Board {
        let mut b = Board::default();
        let mut top = [P(1, 3), P(2, 3), P(3, 3), P(3, 2), P(4, 2), P(4, 3)];
        let mut bottom = [P(4, 9), P(4, 10), P(4, 11)];
        if reverse {
            top.reverse();
            bottom.reverse();
            b.underground(P(4, 9), P(4, 3), N, 1).unwrap();
        } else {
            b.underground(P(4, 3), P(4, 9), S, 1).unwrap();
        }
        for path in [&top[..], &bottom[..]] {
            for (i, &p) in path.iter().enumerate() {
                if b.get(p).is_some() {
                    continue;
                }
                let d = DIRS
                    .into_iter()
                    .find(|&d| {
                        if let Some(&q) = path.get(i + 1) {
                            p.step(d, 1) == q
                        } else {
                            p.step(d, -1) == path[i - 1]
                        }
                    })
                    .unwrap();
                b.belt(p, d).unwrap();
            }
        }
        for x in 1..=7 {
            b.belt(P(x, 4), E).unwrap();
            b.tag(P(x, 4), "stone-brick");
        }
        b.add("steel-chest", P(4, 6), N, json!({})).unwrap();
        b.check_belt_spans().unwrap();
        b
    }

    #[test]
    fn perpendicular_crossing_frees_the_corner_at_either_mouth() {
        for reverse in [false, true] {
            for turns in 0..4 {
                let mut b = bridge(reverse);
                for _ in 0..turns {
                    b.rotate_cw();
                }
                assert_eq!(straighten(&mut b, true), 1);
                assert_eq!(straighten(&mut b, true), 0);
                b.check_belt_spans().unwrap();
                for _ in turns..4 {
                    b.rotate_cw();
                }
                assert!(b.get(P(3, 2)).is_none() && b.get(P(4, 2)).is_none());
                assert_eq!(b.get(P(4, 3)).unwrap().d, if reverse { W } else { S });
                assert_eq!(
                    b.get(P(4, 4)).unwrap().attrs["type"],
                    if reverse { "output" } else { "input" }
                );
                assert_eq!(b.tunnels.len(), 2);
                let t = &b.tunnels[1];
                assert_eq!((t.a, t.b, t.d), (P(3, 4), P(5, 4), E));
                assert_eq!(b.get(t.a).unwrap().cargo, ["stone-brick"]);
            }
        }
    }

    #[test]
    fn crossing_preserves_bore_budgets_hands_and_monitored_belts() {
        let mut b = bridge(false);
        assert_eq!(straighten(&mut b, false), 0);
        b.add("inserter", P(5, 5), N, json!({})).unwrap();
        assert_eq!(straighten(&mut b, true), 0);
        let mut b = bridge(false);
        let i = b.occ[&P(2, 4)];
        b.entities[i].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        assert_eq!(straighten(&mut b, true), 0);
        assert_eq!(b.tunnels.len(), 1);
    }
}
