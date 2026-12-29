//! Exchange the surface and tunnel axes of a bundle. All branches keep
//! their input and output headings, including the two sides of a splitter.
use super::*;
use serde_json::json;

struct Bundle {
    rows: Vec<usize>,
    columns: Vec<Tunnel>,
}

fn drive(b: &Board, p: P, d: u8) -> bool {
    feeds(b, p.step(d, -1), d)
}

impl Bundle {
    fn find(b: &Board, rows: &[usize], along: u8) -> Option<Self> {
        let mut columns = BTreeMap::new();
        for (i, &index) in rows.iter().enumerate() {
            let row = &b.tunnels[index];
            for p in row.inside() {
                let Some(e) = b.get(p) else { continue };
                let tier = BeltTier::component(&e.name)?;
                if e.d % 2 != along || e.name == tier.underground {
                    return None;
                }
                if e.name == tier.splitter && !drive(b, p, e.d) {
                    continue;
                }
                let mut a = p.step(along, -1 - i as i32);
                let mut z = a.step(along, rows.len() as i32 + 1);
                if e.d != along {
                    std::mem::swap(&mut a, &mut z);
                }
                if a.distance(z) > tier.routing_reach() {
                    return None;
                }
                columns.insert(
                    a,
                    Tunnel {
                        a,
                        b: z,
                        d: e.d,
                        layer: tier.layer,
                    },
                );
                if columns.len() >= rows.len() {
                    return None;
                }
            }
        }
        (!columns.is_empty()).then(|| Self {
            rows: rows.to_vec(),
            columns: columns.into_values().collect(),
        })
    }
}

fn candidates(b: &Board) -> Vec<Bundle> {
    let mut crossing = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for (i, t) in b.tunnels.iter().enumerate().filter(|(_, t)| t.layer != 3) {
        let d = (t.d % 2) ^ 1;
        for p in t.inside() {
            if b.get(p)
                .is_some_and(|e| e.d % 2 == d && BeltTier::component(&e.name).is_some())
            {
                crossing.entry((p, d)).or_insert_with(Vec::new).push(i);
            }
        }
    }
    let reach = BeltTier::ALL.iter().map(|t| t.reach()).max().unwrap();
    for (&(p, d), set) in &crossing {
        if set.len() != 1 {
            continue;
        }
        let mut rows = set.clone();
        for i in 1..reach - 1 {
            let Some(&[row]) = crossing.get(&(p.step(d, i), d)).map(Vec::as_slice) else {
                break;
            };
            rows.push(row);
            if seen.insert(rows.clone()) {
                if let Some(change) = Bundle::find(b, &rows, d) {
                    out.push(change);
                }
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse((c.rows.len() - c.columns.len(), c.rows.len())));
    out
}

#[derive(Default)]
struct EditSet {
    removed: BTreeSet<P>,
    surface: Vec<Entity>,
    tracks: Vec<Tunnel>,
    branches: Vec<Entity>,
}

impl EditSet {
    fn remove(&mut self, set: &Contacts, p: P) -> Option<()> {
        (!set.fixed.contains(&p) && self.removed.insert(p)).then_some(())
    }

    fn belt(&mut self, p: P, d: u8, kind: BeltTier, e: &Entity) {
        let mut belt = Entity::new(kind.ground, p, d, json!({}));
        belt.cargo.clone_from(&e.cargo);
        self.surface.push(belt);
    }

    // Slide a fork past the exit and reconnect its transverse output.
    // The shoulder of the splitter has no upstream belt.
    fn slide(&mut self, b: &Board, set: &Contacts, t: &Tunnel, p: P, kind: BeltTier) -> Option<()> {
        let fork = b.get(p)?;
        let q = fork.tiles().find(|&q| q != p)?;
        let d = t.d;
        let side = DIRS.into_iter().find(|&u| p.step(u, 1) == q)?;
        if drive(b, q, d) || !drive(b, p, d) || fork.attrs.get("control_behavior").is_some() {
            return None;
        }
        self.remove(set, q)?;
        let delta = p.distance(t.b) + 1;
        let trunk = t.b.step(d, 1);
        let head = q.step(d, 1);
        let elbow = head.step(side, 1);
        let branch = b.get(head)?;
        for r in [head, elbow] {
            let e = b.get(r)?;
            if e.name != kind.ground || e.d != side {
                return None;
            }
            self.remove(set, r)?;
        }
        let e = b.get(trunk)?;
        if e.name != kind.ground || e.d != d {
            return None;
        }
        self.remove(set, trunk)?;
        let mut moved = fork.clone();
        moved.pos = moved.pos.step(d, delta);
        self.branches.push(moved);
        self.belt(head.step(d, delta), side, kind, branch);
        for i in 0..=delta {
            self.belt(
                elbow.step(d, i),
                if i == 0 { side } else { d ^ 2 },
                kind,
                branch,
            );
        }
        Some(())
    }

    fn prepare(b: &Board, set: &Contacts, group: &Bundle) -> Option<Self> {
        let mut edit = Self::default();
        for &i in &group.rows {
            let t = &b.tunnels[i];
            let kind = BeltTier::by_layer(t.layer)?;
            edit.remove(set, t.a)?;
            edit.remove(set, t.b)?;
            let e = b.get(t.a)?;
            for i in 0..=t.a.distance(t.b) {
                edit.belt(t.a.step(t.d, i), t.d, kind, e);
            }
        }
        for t in &group.columns {
            let kind = BeltTier::by_layer(t.layer)?;
            for i in 0..=t.a.distance(t.b) {
                let p = t.a.step(t.d, i);
                let e = b.get(p)?;
                if e.d != t.d || !drive(b, p, t.d) {
                    return None;
                }
                edit.remove(set, p)?;
                if e.name == kind.splitter {
                    edit.slide(b, set, t, p, kind)?;
                } else if e.name != kind.ground {
                    return None;
                }
            }
            edit.tracks.push(t.clone());
        }
        Some(edit)
    }

    fn apply(self, b: &Board, set: &Contacts, prices: &Rates) -> Option<Board> {
        let mut occupied = BTreeSet::new();
        for p in self
            .surface
            .iter()
            .chain(&self.branches)
            .flat_map(Entity::tiles)
            .chain(self.tracks.iter().flat_map(|t| [t.a, t.b]))
        {
            if !occupied.insert(p)
                || set.fixed.contains(&p)
                || (b.get(p).is_some() && !self.removed.contains(&p))
            {
                return None;
            }
        }
        let mut next = b.clone();
        next.tunnels.retain(|t| !self.removed.contains(&t.a));
        next.remove_unwired(&self.removed);
        let mut changes = vec![];
        for e in self.surface {
            changes.push(e.pos);
            next.insert(e).ok()?;
        }
        for t in self.tracks {
            next.underground(t.a, t.b, t.d, t.layer).ok()?;
            for p in [t.a, t.b] {
                let id = next.occ[&p];
                next.entities[id].cargo.clone_from(&b.get(t.a)?.cargo);
                changes.push(p);
            }
        }
        for fork in &self.branches {
            next.insert(fork.clone()).ok()?;
        }
        for fork in &self.branches {
            if fork.tiles().filter(|&p| drive(&next, p, fork.d)).count() != 1 {
                return None;
            }
        }
        next.check_belt_spans().ok()?;
        let after = Contacts::new(&next);
        if changes.iter().any(|p| after.fixed.contains(p))
            || transaction::expense(&next, prices) > transaction::expense(b, prices) + 1e-6
            || curved_meter(&next).is_some()
        {
            return None;
        }
        Some(next)
    }
}

pub(crate) fn transpose(b: &mut Board, prices: &Rates) -> usize {
    let mut saved = 0;
    while b.tunnels.len() >= 2 {
        let proposals = candidates(b);
        if proposals.is_empty() {
            break;
        }
        let set = Contacts::new(b);
        let Some(next) = proposals
            .iter()
            .find_map(|c| EditSet::prepare(b, &set, c)?.apply(b, &set, prices))
        else {
            break;
        };
        saved += b.tunnels.len() - next.tunnels.len();
        *b = next;
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;
    fn weave(fork: bool) -> Board {
        let mut b = Board::default();
        for y in 2..6 {
            let (a, z, d) = if y % 2 == 0 { (0, 5, E) } else { (5, 0, W) };
            b.underground(P(a, y), P(z, y), d, 4).unwrap();
            for x in [-2, -1, 6, 7] {
                b.add("transport-belt", P(x, y), d, json!({})).unwrap();
            }
        }
        for x in [1, 2] {
            for y in -1..10 {
                if fork && x == 2 && y == 5 {
                    b.add("splitter", P(3, y), S, json!({"output_priority":"right"}))
                        .unwrap();
                } else {
                    b.add("transport-belt", P(x, y), S, json!({})).unwrap();
                }
            }
        }
        if fork {
            for x in 3..8 {
                b.add("transport-belt", P(x, 6), E, json!({})).unwrap();
            }
        }
        b
    }

    #[test]
    fn moves_the_single_feed_fork_and_keeps_both_outputs() {
        let mut b = weave(true);
        assert_eq!(transpose(&mut b, &Rates::new()), 2);
        assert_eq!(b.tunnels.len(), 2);
        assert!(b
            .tunnels
            .iter()
            .all(|t| t.d == S && t.layer == 4 && t.a.1 == 1 && t.b.1 == 6));
        for y in 2..6 {
            for x in 0..=5 {
                let e = b.get(P(x, y)).unwrap();
                assert_eq!(e.d, if y % 2 == 0 { E } else { W });
                assert_eq!(e.name, "transport-belt");
            }
        }
        assert_eq!(b.get(P(3, 7)).unwrap().attrs["output_priority"], "right");
        assert!(drive(&b, P(2, 8), S) && drive(&b, P(5, 6), E));
        assert_eq!(transpose(&mut b, &Rates::new()), 0);
    }

    #[test]
    fn bundle_is_invariant_under_quarter_turns() {
        for fork in [true, false] {
            let mut original = weave(fork);
            for _ in 0..4 {
                let mut b = original.clone();
                assert_eq!(transpose(&mut b, &Rates::new()), 2);
                b.check_belt_spans().unwrap();
                original.rotate_cw();
            }
        }
    }

    #[test]
    fn preserves_taps_readers_splitter_inputs_and_prices() {
        for block in 0..5 {
            let mut b = weave(true);
            let mut prices = Rates::new();
            match block {
                0 => {
                    b.reserved.insert(P(1, 3));
                }
                1 => {
                    let id = b.occ[&P(1, 3)];
                    b.entities[id].attrs["control_behavior"] = json!({});
                }
                2 => {
                    b.add("transport-belt", P(3, 4), S, json!({})).unwrap();
                }
                3 => {
                    prices.insert("transport-belt".into(), 100.);
                }
                _ => {
                    b.add("inserter", P(3, 3), W, json!({})).unwrap();
                }
            }
            let original = b.clone();
            transpose(&mut b, &prices);
            assert!(b == original, "block {block}");
        }
    }
}
