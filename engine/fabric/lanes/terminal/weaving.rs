//! Reassign one inlet to the discharge edge. A station keeps every arm
//! and the same machine. Two tiers cross under each other's exposed tiles.
use super::*;

struct Station {
    range: (i32, i32),
    hands: [Vec<Entity>; 2],
}

pub(crate) struct Weave {
    old: Link,
    anchor: Pin,
    normal: u8,
    right: i32,
    names: [String; 2],
    clear: BTreeMap<P, Entity>,
    stations: Vec<Station>,
}

impl Weave {
    fn offer(
        base: &Draft,
        input: &Face,
        output: &Face,
        supply: &Link,
        product: &Link,
    ) -> Option<Self> {
        let b = &base.b;
        let anchor = product.from;
        let normal = b.entities[*output.hands.first()?].d;
        if normal % 2 == anchor.d % 2
            || supply.to.d != anchor.d
            || supply.item == product.item
            || output.line.len() < 3
        {
            return None;
        }
        let tier = crate::inserters::tiers().secondary()?;
        let lane = data().belts[tier.key].speed * 240.;
        let layers = if crate::inserters::stacked(&supply.item) {
            crate::inserters::stack_height()
        } else {
            1
        };
        if supply.rate > lane * layers as f64 + EPS {
            return None;
        }
        let along = |p: P| {
            let delta = p - anchor.p;
            let unit = P(0, 0).step(anchor.d, 1);
            delta.0 * unit.0 + delta.1 * unit.1
        };
        let mut by_machine = BTreeMap::new();
        let mut clear = BTreeSet::new();
        for (i, (face, name)) in [(output, &product.item), (input, &supply.item)]
            .into_iter()
            .enumerate()
        {
            clear.extend(face.line.iter().copied());
            for &id in &face.hands {
                let h = &b.entities[id];
                if h.name == crate::inserters::LONG
                    || h.d != normal
                    || h.attrs.get("control_behavior").is_some()
                    || h.cargo.len() != 1
                    || h.cargo[0] != *name
                {
                    return None;
                }
                let machine = b.get(h.pos.step(h.d, if i == 0 { 1 } else { -1 }))?;
                if machine.recipe.is_empty() {
                    return None;
                }
                let a = machine.tiles().map(along).min()?;
                let z = machine.tiles().map(along).max()?;
                by_machine
                    .entry(machine.pos)
                    .or_insert_with(|| Station {
                        range: (a, z),
                        hands: Default::default(),
                    })
                    .hands[i]
                    .push(h.clone());
                clear.insert(h.pos);
            }
        }
        let mut stations = by_machine.into_values().collect::<Vec<_>>();
        if stations.len() < 2 || stations.iter().any(|s| s.hands.iter().any(Vec::is_empty)) {
            return None;
        }
        stations.sort_by_key(|s| s.range);
        let a = stations[0].range.0;
        let right = if product.to.p == anchor.p.step(anchor.d, 2) && product.to.d == anchor.d {
            1.min(stations.last()?.range.1)
        } else {
            0
        };
        stations.last_mut()?.range.1 = stations.last()?.range.1.min(right);
        if a >= 0 {
            return None;
        }
        if right > 0
            && base.links.iter().any(|link| {
                link.from.p != anchor.p
                    && (link.from.next() == anchor.next() || link.to.before() == anchor.next())
            })
        {
            return None;
        }
        let clear = clear
            .into_iter()
            .map(|p| (p, b.get(p).unwrap().clone()))
            .collect();
        Some(Self {
            old: supply.clone(),
            anchor,
            normal,
            right,
            names: [product.item.clone(), supply.item.clone()],
            clear,
            stations,
        })
    }

    fn tile(&self, x: i32) -> P {
        self.anchor.p.step(self.anchor.d, x)
    }

    fn install(&self, b: &mut Board, turn: i32) -> Option<()> {
        let left = self.stations[0].range.0;
        let windows = self
            .stations
            .iter()
            .map(|s| (s.range.0, s.range.1, s.hands[0].len(), s.hands[1].len()))
            .collect::<Vec<_>>();
        let mut removed = BTreeSet::new();
        for (&p, old) in &self.clear {
            let e = b.get(p)?;
            if e.d != old.d || e.name != old.name || e.attrs != old.attrs || e.cargo != old.cargo {
                return None;
            }
            removed.insert(p);
        }
        if self.right > 0 {
            let tip = self.tile(1);
            let e = b.get(tip)?;
            if e.name != TURBO
                || e.d != self.anchor.d
                || e.cargo.as_slice() != [self.names[0].as_str()]
                || e.attrs.get("control_behavior").is_some()
                || DIRS
                    .into_iter()
                    .any(|d| d != self.anchor.d && access::feeds(b, tip.step(d, -1), d))
            {
                return None;
            }
            removed.insert(tip);
        }
        if b.wires.iter().any(|&[a, _, z, _]| {
            [a, z]
                .iter()
                .any(|&i| removed.contains(&b.entities[i - 1].pos))
        }) {
            return None;
        }
        b.tunnels.retain(|t| !removed.contains(&t.a));
        b.hands
            .retain(|(used, _)| !used.iter().any(|p| removed.contains(p)));
        b.remove_unwired(&removed);
        let entry = self.tile(turn).step(self.normal, 1);
        let free = |p: P| b.get(p).is_none() && !b.reserved.contains(&p);
        if !free(entry) {
            return None;
        }
        let path = crate::weave::returning(left, self.right, &windows, turn, |x| {
            let p = self.tile(x);
            let side_load = [self.normal, self.normal ^ 2]
                .into_iter()
                .any(|d| access::feeds(b, p.step(d, -1), d));
            (
                free(p) && !side_load,
                x < turn && free(p.step(self.normal, 1)),
            )
        })?;
        let mut row = Board::default();
        let slots =
            crate::weave::materialize(&mut row, left, 0, &path, [crate::weave::DORMANT; 2], [E, W])
                .ok()?;
        for (track, xs) in slots.iter().enumerate() {
            for &x in xs {
                row.tag(P(x, 0), &self.names[track]);
            }
        }
        let mut zero = P::default();
        for _ in 0..((self.anchor.d + 4 - E) % 4) {
            row.rotate_cw();
            zero = zero.rotate_cw();
        }
        b.append(&row, self.anchor.p - zero).ok()?;
        for s in &self.stations {
            for (i, ids) in slots.iter().enumerate() {
                let mut usable = ids
                    .iter()
                    .copied()
                    .filter(|&x| x >= s.range.0 && x <= s.range.1 && x < turn)
                    .filter(|&x| {
                        let p = self.tile(x).step(self.normal, 1);
                        b.get(p).is_none() && !b.reserved.contains(&p)
                    })
                    .collect::<Vec<_>>();
                for h in &s.hands[i] {
                    let (id, _) = usable
                        .iter()
                        .enumerate()
                        .min_by_key(|&(_, x)| h.pos.distance(self.tile(*x)))?;
                    let mut hand = h.clone();
                    hand.pos = self.tile(usable.remove(id)).step(self.normal, 1);
                    hand.d = if i == 0 { self.normal } else { self.normal ^ 2 };
                    b.insert(hand).ok()?;
                }
            }
        }
        Some(())
    }

    pub(crate) fn apply(&self, b: &mut Board, size: P, job: &crate::plan::Job) -> bool {
        let last = self.stations.last().unwrap();
        for turn in (last.range.0..self.right).rev() {
            let end = Pin::new(self.tile(turn), self.normal ^ 2);
            let mut candidate = b.clone();
            let linked = access::splice(
                &mut candidate,
                size,
                self.old.from,
                self.old.to,
                end,
                |next| self.install(next, turn),
            );
            if linked.is_none()
                || candidate.open_spans().is_err()
                || candidate.check_belt_spans().is_err()
            {
                continue;
            }
            let (mut before, mut after) = (json!({}), json!({}));
            crate::report::physical::transport(b, &mut before);
            crate::report::physical::transport(&candidate, &mut after);
            if after["belt_tiles"].as_u64() >= before["belt_tiles"].as_u64()
                || candidate.tunnels.len() > b.tunnels.len()
                    && (job.objective == "underground"
                        || job.constraints.contains_key("max_underground_pairs"))
            {
                continue;
            }
            *b = candidate;
            return true;
        }
        false
    }
}

pub(super) fn alternatives(base: &Draft, contacts: &[(Option<Face>, Option<Face>)]) -> Vec<Weave> {
    let mut offers = Vec::new();
    for (i, supply) in base.links.iter().enumerate() {
        let Some(receivers) = &contacts[i].0 else {
            continue;
        };
        if receivers.hands.len() < 2 {
            continue;
        }
        for (j, product) in base.links.iter().enumerate() {
            if i == j || product.from.d != supply.to.d {
                continue;
            }
            let Some(senders) = &contacts[j].1 else {
                continue;
            };
            if let Some(offer) = Weave::offer(base, receivers, senders, supply, product) {
                offers.push(offer);
            }
        }
    }
    offers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counterflow_preserves_every_machine_contact_and_uses_two_tiers() -> Answer<()> {
        let mut b = Board::default();
        for x in 3..=14 {
            b.belt(P(x, 2), E)?;
            b.tag(P(x, 2), "copper-plate");
        }
        for x in 5..=13 {
            b.belt(P(x, 9), E)?;
            b.tag(P(x, 9), "copper-cable");
        }
        for x in [5, 9, 13] {
            let m = b.add("electromagnetic-plant", P(x, 6), N, json!({}))?;
            b.entities[m].recipe = "copper-cable".to_string();
            for (p, k) in [(P(x - 2, 3), "copper-plate"), (P(x, 8), "copper-cable")] {
                b.add(BULK, p, N, json!({}))?;
                b.tag(p, k);
            }
        }
        let link = |a, z, k: &str| Link {
            from: Pin::new(a, E),
            to: Pin::new(z, E),
            item: k.into(),
            rate: 2.,
        };
        let mut base = Draft {
            b,
            offsets: vec![],
            size: P(19, 15),
            links: vec![
                link(P(15, 1), P(3, 2), "copper-plate"),
                link(P(13, 9), P(15, 9), "copper-cable"),
            ],
        };
        let options = super::super::choices(&base);
        assert_eq!(options.weaves.len(), 1);
        let b = &mut base.b;
        b.belt(P(14, 9), E)?;
        b.tag(P(14, 9), "copper-cable");
        let weave = &options.weaves[0];
        weave.install(b, 0).unwrap();
        assert_eq!(b.get(P(13, 9)).unwrap().d, W);
        assert_eq!(b.get(P(14, 9)).unwrap().d, E);
        let mut sockets = BTreeSet::new();
        for h in b.entities.iter().filter(|e| e.name == BULK) {
            assert_eq!(h.pos.1, 8);
            let machine = b.get(h.pos.step(N, 1)).unwrap();
            let belt = b.get(h.pos.step(S, 1)).unwrap();
            assert_eq!(belt.cargo, h.cargo);
            assert!(sockets.insert((machine.pos, h.d)));
        }
        assert_eq!(sockets.len(), 6);
        assert!(b.tunnels.iter().any(|t| t.layer == 1));
        assert!(b.tunnels.iter().any(|t| t.layer == 7));
        b.check_belt_spans()
    }
}
