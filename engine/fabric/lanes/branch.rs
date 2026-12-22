//! A mixed input belt can serve two halves of a row from an interior splitter.
//! Both outputs retain both materials. Only pickup-only dead ends may reverse.
use super::*;

pub(super) struct Branch {
    tap: P,
    tier: BeltTier,
    feeds: [(usize, Pin); 2],
    reversed: Vec<P>,
    forward: u8,
    toward: u8,
    extension: Option<Vec<P>>,
}

impl Branch {
    fn splitter(&self) -> [P; 2] {
        let left = self.tap.step(self.toward, 1);
        [left, left.step(self.forward, 1)]
    }

    pub(super) fn install(self, draft: &mut Draft) -> bool {
        let b = &mut draft.b;
        if let Some(extension) = &self.extension {
            if extension.iter().any(|&p| b.get(p).is_some())
                || self
                    .feeds
                    .iter()
                    .any(|(_, pin)| b.get(pin.before()).is_some())
            {
                return false;
            }
            for &p in &self.reversed {
                b.entities[b.occ[&p]].d = self.forward ^ 2;
            }
            let last = self.reversed[self.reversed.len() - 1];
            b.reserved.remove(&last.step(self.forward, 1));
            for &p in extension {
                b.add(self.tier.ground, p, self.forward ^ 2, json!({}))
                    .expect("free extension");
                for &(i, _) in &self.feeds {
                    b.tag(p, &draft.links[i].item);
                }
            }
            for (i, pin) in self.feeds {
                draft.links[i].to = pin
            }
            b.reserved.insert(self.reversed[0].step(self.forward, -1));
            return true;
        }
        let halves = self.splitter();
        if [self.tap, halves[0], halves[1]]
            .iter()
            .any(|p| b.get(*p).is_some())
            || self
                .feeds
                .iter()
                .any(|(_, pin)| b.get(pin.before()).is_some())
        {
            return false;
        }
        let anchor = P(halves[0].0.max(halves[1].0), halves[0].1.max(halves[1].1));
        if b.add(self.tier.splitter, anchor, self.toward, json!({}))
            .is_err()
        {
            return false;
        }
        b.add(self.tier.ground, self.tap, self.toward, json!({}))
            .expect("free tap");
        for (index, pin) in self.feeds {
            let flow = &mut draft.links[index];
            flow.to = pin;
            b.tag(self.tap, &flow.item);
            b.tag(anchor, &flow.item);
        }
        for p in &self.reversed {
            b.entities[b.occ[p]].d = self.forward ^ 2;
        }
        b.reserved.insert(self.reversed[0].step(self.forward, -1));
        true
    }
}

pub(super) struct Pickups {
    pub row: Vec<P>,
    pickups: Vec<usize>,
    toward: u8,
}
impl Survey<'_> {
    pub(super) fn pickups(&self, p: P, ids: [usize; 2]) -> Option<Pickups> {
        let d = self.b.get(p)?.d;
        self.pickup_line(p, ids)
            .filter(|line| line.pickups.len() >= 4 && self.free(p.step(d, -1)))
    }

    pub(super) fn pickup_line(&self, p: P, ids: [usize; 2]) -> Option<Pickups> {
        let b = self.b;
        let trunk = b.get(p)?;
        let tier = BeltTier::by_name(&trunk.name)?;
        let d = trunk.d;
        let links = ids.map(|i| &self.links[i]);
        if links[0].to.d != (links[1].to.d ^ 2)
            || links[0].to.d % 2 == d % 2
            || links[0].item == links[1].item
            || links.iter().any(|l| {
                l.from.next() == p
                    || l.item.contains('|')
                    || l.rate * 2. > data().belt_rate(&l.item) + EPS
            })
        {
            return None;
        }
        let mut row = Vec::new();
        let mut pickups = Vec::new();
        let mut toward = None;
        let mut q = p;
        while let Some(e) = b.get(q) {
            if e.name != tier.ground
                || e.d != d
                || self.protected.contains(&q)
                || e.attrs.get("control_behavior").is_some()
                || q != p && self.incoming.contains_key(&q)
                || DIRS
                    .into_iter()
                    .any(|v| (q == p || v != d) && access::feeds(b, q.step(v, -1), v))
            {
                return None;
            }
            for side in DIRS {
                for reach in 1..=2 {
                    let Some(hand) = b.get(q.step(side, reach)) else {
                        continue;
                    };
                    if !hand.name.ends_with("inserter")
                        || (hand.name == crate::inserters::LONG) != (reach == 2)
                        || hand.d % 2 != side % 2
                    {
                        continue;
                    }
                    if hand.d == side || side % 2 == d % 2 || toward.is_some_and(|v| side != v) {
                        return None;
                    }
                    toward = Some(side);
                    pickups.push(row.len());
                }
            }
            row.push(q);
            q = q.step(d, 1);
        }
        let toward = toward?;
        if self
            .links
            .iter()
            .any(|l| row.contains(&l.from.p) || l.from.next() == p.step(d, -1))
        {
            return None;
        }
        Some(Pickups {
            row,
            pickups,
            toward,
        })
    }

    pub(super) fn branch(&self, p: P, ids: [usize; 2]) -> Option<Branch> {
        let Pickups {
            row,
            pickups,
            toward,
        } = self.pickups(p, ids)?;
        let b = self.b;
        let trunk = b.get(p)?;
        let tier = BeltTier::by_name(&trunk.name)?;
        let d = trunk.d;
        let links = ids.map(|i| &self.links[i]);
        let old = links
            .iter()
            .map(|l| l.from.next().distance(l.to.before()))
            .sum::<i32>();
        let mut threshold = old;
        let mut best = None;
        // A two-sided pickup line is invariant under exchanging both
        // material lanes and reversing the trunk. Evaluate the far end
        // against the actual upstream pins after the junctions are placed.
        let last = *row.last()?;
        let mut approach = Vec::new();
        for extra in 0..=3 {
            let tap = last.step(d, extra);
            if extra > 0 {
                if !tap.inside(self.size)
                    || tap.0 == 0
                    || tap.0 >= self.size.0 - 1
                    || b.get(tap).is_some()
                    || (extra != 1 && self.protected.contains(&tap))
                    || self
                        .links
                        .iter()
                        .any(|l| l.from.next() == tap || l.to.before() == tap)
                    || DIRS
                        .iter()
                        .any(|&side| side != d && access::feeds(b, tap.step(side, -1), side))
                {
                    break;
                }
                approach.push(tap);
            }
            for order in [ids, [ids[1], ids[0]]] {
                let feeds = [
                    (order[0], Pin::new(tap, toward)),
                    (order[1], Pin::new(tap, toward ^ 2)),
                ];
                if !feeds.iter().all(|&(i, p)| self.port(i, p)) {
                    continue;
                }
                let cost = extra
                    + feeds
                        .iter()
                        .map(|&(i, p)| self.links[i].from.next().distance(p.before()))
                        .sum::<i32>();
                if cost >= threshold {
                    continue;
                }
                threshold = cost;
                best = Some((
                    (cost, 0, 0, 0),
                    Branch {
                        tap,
                        tier,
                        feeds,
                        reversed: row.clone(),
                        forward: d,
                        toward,
                        extension: Some(approach.clone()),
                    },
                ));
            }
        }
        let fork_cost = if crate::inserters::allowed(STACK) {
            3
        } else {
            8
        };
        for k in 1..row.len() - 1 {
            let count = pickups.partition_point(|&i| i <= k);
            if count == 0 || count == pickups.len() {
                continue;
            }
            let tap = row[k].step(toward, -2);
            if !self.free(tap)
                || !self.free(tap.step(toward, 1))
                || !self.free(row[k + 1].step(toward, -1))
                || access::feeds(b, tap.step(toward, -1), toward)
                || self
                    .links
                    .iter()
                    .any(|l| l.from.next() == tap || l.to.before() == tap)
            {
                continue;
            }
            for order in [ids, [ids[1], ids[0]]] {
                let feeds = [
                    (order[0], Pin::new(tap, d)),
                    (order[1], Pin::new(tap, d ^ 2)),
                ];
                if !feeds.iter().all(|&(i, z)| self.port(i, z)) {
                    continue;
                }
                let mut length = 0;
                let mut longest = 0;
                for (i, z) in feeds {
                    let a = self.links[i].from;
                    let distance = a.next().distance(z.before());
                    length += distance;
                    longest = longest.max(distance);
                }
                // Pay for the tap and two splitter tiles before comparing wire length.
                if length + fork_cost >= threshold {
                    continue;
                }
                let rank = (
                    length + fork_cost,
                    (2 * count).abs_diff(pickups.len()),
                    longest,
                    k,
                );
                if best.as_ref().is_none_or(|(score, _)| rank < *score) {
                    best = Some((
                        rank,
                        Branch {
                            tap,
                            tier,
                            feeds,
                            reversed: row[..=k].to_vec(),
                            extension: None,
                            forward: d,
                            toward,
                        },
                    ));
                }
            }
        }
        best.map(|(_, b)| b)
    }
}
