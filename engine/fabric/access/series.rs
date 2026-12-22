//! Forward unused stock through a pickup line when it can replace one
//! branch of a splitter tree. Link rates include all descendant loads.
use super::*;
use serde_json::json;

struct Taps {
    pickups: BTreeSet<P>,
    fixed: BTreeSet<P>,
}

impl Taps {
    fn read(b: &Board) -> Self {
        let mut pickups = BTreeSet::new();
        let mut fixed = BTreeSet::new();
        for e in &b.entities {
            if e.name.ends_with("inserter") {
                let n = if e.name == crate::inserters::LONG {
                    2
                } else {
                    1
                };
                pickups.insert(e.pos.step(e.d, n));
                fixed.insert(e.pos.step(e.d, -n));
            }
        }
        for t in &b.tails {
            fixed.extend(t.channel());
            fixed.insert(t.drop);
        }
        for &[a, _, z, _] in &b.wires {
            for i in [a, z] {
                fixed.extend(b.entities[i - 1].tiles());
            }
        }
        Self { pickups, fixed }
    }
    fn tail(&self, b: &Board, pin: Pin, kind: &str, item: &str) -> Option<Pin> {
        let mut at = pin;
        let mut seen = BTreeSet::new();
        let mut picked = false;
        loop {
            let p = at.next();
            if !seen.insert(p)
                || self.fixed.contains(&p)
                || DIRS
                    .into_iter()
                    .any(|d| d != at.d && feeds(b, p.step(d, -1), d))
            {
                return None;
            }
            let Some(e) = b.get(p) else {
                return (picked && !self.pickups.contains(&p)).then_some(at);
            };
            if e.name != kind
                || e.d == at.d ^ 2
                || e.cargo.iter().any(|k| k != item)
                || e.attrs.get("control_behavior").is_some()
            {
                return None;
            }
            picked |= self.pickups.contains(&p);
            at = Pin::new(p, e.d);
        }
    }
}

struct Forward<'a> {
    input: &'a Link,
    through: &'a Link,
    branch: &'a Link,
    anchor: P,
    kind: &'static str,
}
impl<'a> Forward<'a> {
    fn read(b: &Board, links: &'a [Link], input: &'a Link) -> Option<Self> {
        let e = b.get(input.to.p)?;
        let tier = BeltTier::component(&e.name)?;
        if e.name != tier.splitter
            || e.d != input.to.d
            || input.item.contains('|')
            || input.rate <= 0.
            || input.rate * 2. > data().belt_rate(&input.item) + crate::plan::EPS
            || !e.attrs.as_object()?.is_empty()
        {
            return None;
        }
        let at = |p| e.tiles().any(|q| q == p);
        if links.iter().filter(|l| at(l.to.p)).count() != 1 {
            return None;
        }
        let mut children = links.iter().filter(|l| at(l.from.p));
        let a = children.next()?;
        let z = children.next()?;
        let (through, branch) = if a.from.p == input.to.p {
            (a, z)
        } else {
            (z, a)
        };
        if children.next().is_some()
            || through.from.p != input.to.p
            || branch.from.p == input.to.p
            || (a.rate + z.rate - input.rate).abs() > crate::plan::EPS
            || [a, z]
                .iter()
                .any(|l| l.item != input.item || l.from.d != e.d || l.rate <= 0.)
        {
            return None;
        }
        Some(Self {
            input,
            through,
            branch,
            anchor: e.pos,
            kind: tier.ground,
        })
    }

    fn apply(&self, b: &Board, size: P, taps: &Taps, set: &Contacts) -> Option<Board> {
        let main = self.through.from;
        let spur = self.branch.from;
        if !feeds(b, main.before(), main.d)
            || feeds(b, spur.before(), spur.d)
            || [main.p, spur.p]
                .iter()
                .any(|p| taps.fixed.contains(p) || taps.pickups.contains(p))
        {
            return None;
        }
        let tail = taps.tail(b, main, self.kind, &self.input.item)?;
        let mut at = spur;
        let mut freed = BTreeSet::new();
        let mut turns = 0;
        while at.next() != self.branch.to.p {
            let p = at.next();
            if !freed.insert(p) || set.fixed.contains(&p) {
                return None;
            }
            let e = b.get(p)?;
            if e.name != self.kind || e.cargo.iter().any(|k| k != &self.input.item) {
                return None;
            }
            turns += i32::from(at.d != e.d);
            at = Pin::new(p, e.d);
        }
        if at.d != self.branch.to.d
            || !receive(b, self.branch.to.p, at.d)
            || freed.len() as i32 <= tail.next().distance(self.branch.to.before()) + 1
        {
            return None;
        }
        let mut next = b.clone();
        next.remove_unwired(&BTreeSet::from([self.anchor]));
        next.add(self.kind, main.p, main.d, json!({})).ok()?;
        next.tag(main.p, &self.input.item);
        next.reserved.remove(&tail.next());
        let contacts = Contacts::new(&next);
        let length = freed.len() as i32;
        let run = Segment {
            start: tail,
            end: self.branch.to,
            freed,
            kind: self.kind,
            cargo: BTreeSet::from([self.input.item.clone()]),
            length,
            surfaces: length,
            turns,
        };
        let edit = run.plan(&next, &contacts, size, &Bores::index(&next))?;
        next.remove_unwired(&run.freed);
        for (p, d) in edit.ground {
            next.add(self.kind, p, d, json!({})).ok()?;
            next.tag(p, &self.input.item);
        }
        next.check_belt_spans().ok()?;
        Some(next)
    }
}

pub(crate) fn forward(b: &mut Board, size: P, links: &[Link]) -> usize {
    if b.entities.iter().any(|e| {
        (e.name.ends_with("belt") || e.name.ends_with("splitter"))
            && e.attrs.get("control_behavior").is_some()
    }) {
        return 0;
    }
    let taps = Taps::read(b);
    let mut set = Contacts::new(b);
    let mut count = 0;
    for l in links {
        let Some(case) = Forward::read(b, links, l) else {
            continue;
        };
        if let Some(next) = case.apply(b, size, &taps, &set) {
            *b = next;
            set = Contacts::new(b);
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain() -> (Board, Vec<Link>) {
        let mut b = Board::default();
        let item = "copper-plate";
        b.add("turbo-splitter", P(4, 3), S, json!({})).unwrap();
        b.add("turbo-splitter", P(12, 5), E, json!({})).unwrap();
        for (p, d) in [
            (P(3, 1), S),
            (P(3, 2), S),
            (P(3, 4), S),
            (P(3, 5), S),
            (P(4, 4), S),
            (P(10, 5), N),
            (P(10, 4), E),
            (P(11, 4), E),
        ]
        .into_iter()
        .chain((3..=9).map(|x| (P(x, 6), E)))
        .chain((4..=9).map(|x| (P(x, 5), E)))
        {
            b.belt(p, d).unwrap();
            b.tag(p, item);
        }
        b.reserved.insert(P(10, 6));
        for x in [5, 9] {
            b.add("inserter", P(x, 7), N, json!({})).unwrap();
        }
        let links = [
            (P(3, 1), S, P(3, 3), S, 3.75),
            (P(3, 3), S, P(4, 6), E, 1.875),
            (P(4, 3), S, P(12, 4), E, 1.875),
        ]
        .map(|(a, d, z, t, rate)| Link {
            from: Pin::new(a, d),
            to: Pin::new(z, t),
            item: item.into(),
            rate,
        })
        .to_vec();
        (b, links)
    }
    #[test]
    fn a_pickup_tail_feeds_the_whole_descendant_branch() {
        let (mut b, links) = chain();
        let size = P(16, 10);
        assert_eq!(forward(&mut b, size, &links), 1);
        assert_eq!(forward(&mut b, size, &links), 0);
        assert!(b.get(P(4, 3)).is_none());
        assert_eq!(b.get(P(3, 3)).unwrap().d, S);
        let mut at = Pin::new(P(9, 6), E);
        for _ in 0..4 {
            let p = at.next();
            at = Pin::new(p, b.get(p).unwrap().d);
        }
        assert_eq!(at.next(), P(12, 4));
        assert_eq!(at.d, E);
        assert!(b.get(P(9, 5)).is_none());
        assert!(b.get(P(12, 4)).unwrap().name.ends_with("splitter"));
        assert!(b
            .get(P(9, 6))
            .unwrap()
            .cargo
            .iter()
            .any(|k| k == "copper-plate"));
    }
    #[test]
    fn the_spare_lane_must_cover_every_load_and_remain_unobserved() {
        let size = P(16, 10);
        let (mut b, mut links) = chain();
        links[2].rate = 1.;
        assert_eq!(forward(&mut b, size, &links), 0);
        links[2].rate = 500.;
        links[0].rate = 501.875;
        assert_eq!(forward(&mut b, size, &links), 0);
        let (mut b, links) = chain();
        b.entities[b.occ[&P(3, 3)]].attrs["output_priority"] = json!("left");
        assert_eq!(forward(&mut b, size, &links), 0);
        let (mut b, links) = chain();
        b.wire(b.occ[&P(4, 5)], b.occ[&P(5, 7)], 1);
        assert_eq!(forward(&mut b, size, &links), 0);
        let (mut b, links) = chain();
        b.entities[b.occ[&P(9, 7)]].d = S;
        assert_eq!(forward(&mut b, size, &links), 0);
    }
}
