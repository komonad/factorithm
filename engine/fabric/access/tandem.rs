//! Collect two outputs on opposite lanes of one surface belt. Both drops
//! remain straight and the shared segment ends on a terminal pickup row.
use super::*;
use serde_json::json;

struct Touch {
    drop: BTreeMap<P, u8>,
    avoid: BTreeSet<P>,
    pickups: BTreeSet<P>,
}

impl Touch {
    fn read(b: &Board) -> Option<Self> {
        let mut drop = BTreeMap::new();
        let mut avoid = b.reserved.clone();
        let mut pickups = BTreeSet::new();
        for e in &b.entities {
            if e.name.ends_with("inserter") {
                let reach = if e.name == crate::inserters::LONG {
                    2
                } else {
                    1
                };
                let pickup = e.pos.step(e.d, reach);
                let at = e.pos.step(e.d, -reach);
                pickups.insert(pickup);
                avoid.insert(pickup);
                if drop.insert(at, e.d).is_some()
                    || e.attrs.get("control_behavior").is_some()
                    || b.get(pickup)
                        .is_none_or(|machine| machine.recipe.is_empty())
                {
                    avoid.insert(at);
                }
            } else if e.name.ends_with("belt") && e.attrs.get("control_behavior").is_some() {
                return None;
            }
        }
        for &[a, _, z, _] in &b.wires {
            for i in [a, z] {
                if b.entities[i - 1].name.ends_with("belt") {
                    return None;
                }
            }
        }
        for t in &b.tails {
            avoid.extend(t.channel());
            avoid.extend((-2..=0).map(|j| t.drop.step(t.forward, j)));
        }
        Some(Self {
            drop,
            avoid,
            pickups,
        })
    }
}

fn incoming(b: &Board, p: P) -> impl Iterator<Item = u8> + '_ {
    DIRS.into_iter()
        .filter(move |&d| feeds(b, p.step(d, -1), d))
}

struct Branch {
    pin: Pin,
    item: String,
    right: bool,
    length: i32,
    turns: i32,
    pairs: usize,
}

impl Branch {
    fn read(
        b: &Board,
        taps: &Touch,
        set: &Contacts,
        kind: &str,
        end: Pin,
        freed: &mut BTreeSet<P>,
    ) -> Option<Self> {
        let mut at = end.before();
        let mut dir = end.d;
        let mut pairs = 0;
        let mut turns = 0;
        let mut length = 0;
        let mut item = None;
        loop {
            if !freed.insert(at) || taps.avoid.contains(&at) {
                return None;
            }
            let mut e = b.get(at)?;
            if tier(&e.name) != Some(kind) || e.d != dir {
                return None;
            }
            if e.name != kind {
                if e.attrs["type"] != "output"
                    || incoming(b, at).next().is_some()
                    || taps.drop.contains_key(&at)
                {
                    return None;
                }
                let mouth = *set.mouths.get(&at)?;
                if !freed.insert(mouth) || taps.avoid.contains(&mouth) {
                    return None;
                }
                pairs += 1;
                length += mouth.distance(at);
                at = mouth;
                e = b.get(at)?;
                if e.attrs["type"] != "input" || e.d != dir {
                    return None;
                }
            }
            let [k] = e.cargo.as_slice() else { return None };
            if k.contains('|') || item.is_some_and(|name| name != k) {
                return None;
            }
            item = Some(k);
            length += 1;
            let mut upstream = incoming(b, at);
            if let Some(&pickup) = taps.drop.get(&at) {
                if pickup % 2 == dir % 2 || upstream.next().is_some() {
                    return None;
                }
                return Some(Self {
                    pin: Pin::new(at, dir),
                    item: k.clone(),
                    right: (pickup ^ 2) == (dir + 1) % 4,
                    length,
                    turns,
                    pairs,
                });
            }
            let before = upstream.next()?;
            if upstream.next().is_some() || before == (dir ^ 2) || e.name != kind && before != dir {
                return None;
            }
            turns += i32::from(dir != before);
            dir = before;
            at = at.step(dir, -1);
        }
    }
}

struct Collector<'a> {
    b: &'a Board,
    size: P,
    taps: &'a Touch,
    set: &'a Contacts,
    kind: &'static str,
    dest: Pin,
    freed: BTreeSet<P>,
}

impl Collector<'_> {
    fn join(&self, a: &Branch, z: &Branch) -> Option<Board> {
        let old = a.length + z.length;
        let tail = z.pin.p.distance(self.dest.p);
        if a.pin.p.distance(z.pin.p) + tail > old {
            return None;
        }
        let mut bores = Bores::index(self.b);
        let path = |from: Pin, to: Pin, budget: i32, bores: &Bores| {
            let s = Segment {
                start: from,
                end: to,
                freed: self.freed.clone(),
                kind: self.kind,
                cargo: BTreeSet::new(),
                length: budget,
                surfaces: 0,
                turns: a.turns + z.turns + 4,
            };
            s.surface(self.b, self.set, self.size, bores)
        };
        let first = path(a.pin, z.pin, old - tail, &bores)?;
        bores.reserve(&first);
        let h = self.dest.d;
        let route = |d| {
            path(
                z.pin,
                Pin::new(self.dest.p, d),
                old - first.length - 1,
                &bores,
            )
        };
        let last = [h, (h + 1) % 4, (h + 3) % 4]
            .into_iter()
            .filter_map(route)
            .min_by_key(|s| {
                let mut dir = z.pin.d;
                let turns = s
                    .ground
                    .iter()
                    .rev()
                    .filter(|&&(_, next)| {
                        let bend = dir != next;
                        dir = next;
                        bend
                    })
                    .count();
                (s.length, turns)
            })?;
        if first.length + last.length + 2 == old && a.pairs + z.pairs == 0 {
            return None;
        }
        let mut next = self.b.clone();
        next.tunnels.retain(|t| !self.freed.contains(&t.a));
        next.remove_unwired(&self.freed);
        let mut placed = Vec::new();
        for (origin, edit, shared) in [(a.pin, first, false), (z.pin, last, true)] {
            for (p, d) in std::iter::once((origin.p, origin.d)).chain(edit.ground.into_iter().rev())
            {
                if p != origin.p
                    && (self.taps.drop.contains_key(&p) || self.taps.avoid.contains(&p))
                {
                    return None;
                }
                next.add(self.kind, p, d, json!({})).ok()?;
                next.tag(p, &a.item);
                if shared {
                    next.tag(p, &z.item);
                }
                placed.push(Pin::new(p, d));
            }
        }
        if incoming(&next, a.pin.p).next().is_some()
            || incoming(&next, z.pin.p).collect::<Vec<_>>() != [z.pin.d]
            || placed
                .iter()
                .any(|e| incoming(&next, e.next()).count() != 1)
        {
            return None;
        }
        next.check_belt_spans().ok()?;
        Some(next)
    }
}

fn attempt(
    b: &Board,
    size: P,
    at: P,
    items: [&str; 2],
    taps: &Touch,
    set: &Contacts,
) -> Option<Board> {
    let belt = b.get(at)?;
    let kind = tier(&belt.name)?;
    if belt.name != kind || taps.avoid.contains(&at) || taps.drop.contains_key(&at) {
        return None;
    }
    // Exclude rows with downstream lane selectors, secondary feeds or
    // discharges. Only pickup hands may interact with the mixed segment.
    let mut p = at.step(belt.d, 1);
    let mut served = false;
    while let Some(e) = b.get(p) {
        if e.name != kind
            || e.d != belt.d
            || taps.drop.contains_key(&p)
            || incoming(b, p).count() != 1
            || e.cargo
                .iter()
                .flat_map(|s| s.split('|'))
                .any(|k| !items.contains(&k))
        {
            return None;
        }
        served |= taps.pickups.contains(&p);
        p = p.step(belt.d, 1);
    }
    if !served {
        return None;
    }
    let mut feeds = incoming(b, at);
    let (left, right) = (feeds.next()?, feeds.next()?);
    if feeds.next().is_some() || [left, right].contains(&(belt.d ^ 2)) {
        return None;
    }
    let mut freed = BTreeSet::new();
    let a = Branch::read(b, taps, set, kind, Pin::new(at, left), &mut freed)?;
    let z = Branch::read(b, taps, set, kind, Pin::new(at, right), &mut freed)?;
    if a.right == z.right
        || a.item == z.item
        || !items.contains(&a.item.as_str())
        || !items.contains(&z.item.as_str())
    {
        return None;
    }
    let collector = Collector {
        b,
        size,
        taps,
        set,
        kind,
        dest: Pin::new(at, belt.d),
        freed,
    };
    collector.join(&a, &z).or_else(|| collector.join(&z, &a))
}

pub(crate) fn collect(b: &mut Board, size: P, links: &[Link], offset: P) -> usize {
    let mut rows = BTreeMap::<P, Vec<&Link>>::new();
    for l in links {
        rows.entry(l.to.p + offset).or_default().push(l);
    }
    rows.retain(|_, row| {
        let [a, z] = row.as_slice() else { return false };
        a.item != z.item
            && [a, z].iter().all(|l| {
                !l.item.contains('|') && l.rate * 2. <= data().belt_rate(&l.item) + crate::plan::EPS
            })
    });
    if rows.is_empty() {
        return 0;
    }
    let Some(taps) = Touch::read(b) else { return 0 };
    let mut count = 0;
    let mut set = Contacts::new(b);
    for (at, row) in rows {
        if let Some(next) = attempt(b, size, at, [&row[0].item, &row[1].item], &taps, &set) {
            *b = next;
            count += 1;
            set = Contacts::new(b);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    const SIZE: P = P(29, 15);

    fn make(same_side: bool) -> (Board, [Link; 2]) {
        let mut b = Board::default();
        let end = P(19, 8);
        let [left, right] = ["inserter", "transport-belt"];
        for (center, d, product) in [
            (P(3, 5), N, left),
            (
                P(14, if same_side { 3 } else { 9 }),
                if same_side { N } else { S },
                right,
            ),
        ] {
            let id = b.add("assembling-machine-3", center, N, json!({})).unwrap();
            b.entities[id].recipe = product.to_owned();
            b.add(STACK, center.step(d, -2), d, json!({})).unwrap();
        }
        b.add("steel-chest", P(8, 8), N, json!({})).unwrap();
        if same_side {
            b.add("steel-chest", P(14, 8), N, json!({})).unwrap();
        }
        let t = BeltTier::by_name(TURBO).unwrap();
        for (a, z) in [(5, 11), (12, 18)] {
            b.underground(P(a, 8), P(z, 8), E, t.layer).unwrap();
            for x in [a, z] {
                b.tag(P(x, 8), left);
            }
        }
        for x in 3..5 {
            b.belt(P(x, 8), E).unwrap();
            b.tag(P(x, 8), left);
        }
        for x in 14..19 {
            b.belt(P(x, 6), E).unwrap();
            b.tag(P(x, 6), right);
        }
        for y in 6..8 {
            b.belt(P(19, y), S).unwrap();
            b.tag(P(19, y), right);
        }
        for x in 19..=25 {
            b.belt(P(x, 8), E).unwrap();
            b.tag(P(x, 8), left);
            b.tag(P(x, 8), right);
        }
        b.add(BULK, P(22, 9), N, json!({})).unwrap();
        b.check_belt_spans().unwrap();
        let links = [(P(3, 8), left, S), (P(14, 6), right, N)].map(|(p, k, d)| Link {
            from: Pin::new(p, E),
            to: Pin::new(end, d),
            item: k.into(),
            rate: 2.,
        });
        (b, links)
    }

    #[test]
    fn downstream_drop_accepts_the_open_lane_on_a_ground_run() {
        let (mut b, links) = make(false);
        let before = crate::report::metrics(&b);
        assert_eq!(collect(&mut b, SIZE, &links, P::default()), 1);
        assert!(b.tunnels.is_empty());
        let after = crate::report::metrics(&b);
        assert!(after["belt_tiles"].as_u64() < before["belt_tiles"].as_u64());
        assert_eq!(b.get(P(14, 6)).unwrap().cargo.len(), 2);
        assert_eq!(incoming(&b, P(14, 6)).collect::<Vec<_>>(), [E]);
        assert_eq!(incoming(&b, P(19, 8)).count(), 1);
        assert_eq!(collect(&mut b, SIZE, &links, P::default()), 0);
    }

    #[test]
    fn a_shared_drop_requires_lane_ownership_and_an_unobserved_sink() {
        for mode in 0..5 {
            let (mut b, mut links) = make(mode == 0);
            match mode {
                1 => links[0].rate = data().belt_rate("inserter"),
                2 => b.wire(b.occ[&P(14, 6)], b.occ[&P(22, 9)], 1),
                3 => {
                    b.belt(P(25, 7), S).unwrap();
                }
                4 => {
                    b.add(BULK, P(4, 9), N, json!({})).unwrap();
                }
                _ => {}
            }
            let pre = crate::report::metrics(&b);
            assert_eq!(
                collect(&mut b, SIZE, &links, P::default()),
                0,
                "mode {mode}"
            );
            assert_eq!(pre, crate::report::metrics(&b));
            b.check_belt_spans().unwrap();
        }
    }
}
