//! Partition supply terminals after placement. Each tree starts at the
//! input edge and carries one belt of material through a binary splitter tree.
//! Labels store the interval of y coordinates with minimum vertical cost.
use super::*;

#[derive(Clone, Copy, Default)]
struct Tree {
    x: i32,
    lo: i32,
    hi: i32,
    cost: i32,
    rate: f64,
    left: usize,
}

impl Tree {
    fn join(a: Self, z: Self, left: usize, price: i32) -> Self {
        let x = a.x.min(z.x);
        let high = a.hi.min(z.hi);
        let low = a.lo.max(z.lo);
        let gap = (low - high).max(0);
        Self {
            x,
            lo: low.min(high),
            hi: low.max(high),
            cost: a.cost + z.cost + (a.x + z.x - 2 * x) + gap + price,
            rate: a.rate + z.rate,
            left,
        }
    }
    fn lead(self, y: i32) -> i32 {
        self.cost + self.x + (self.lo - y).max(y - self.hi).max(0)
    }
}

// Anchor the lowest bit on one side so a split is evaluated only once.
fn partitions(mask: usize) -> impl Iterator<Item = usize> {
    let half = mask & (mask - 1);
    let mut part = half;
    std::iter::from_fn(move || {
        if part == 0 {
            return None;
        }
        let now = part;
        part = (part - 1) & half;
        Some(now)
    })
}

fn select(ports: &[(P, f64)], cap: f64, tariff: i32, span: i32) -> (Vec<Tree>, Vec<usize>) {
    let mut ys = ports.iter().map(|t| t.0 .1).collect::<Vec<_>>();
    ys.sort_unstable();
    let mid = ys[ys.len() / 2];
    let n = 1usize << ports.len();
    let mut trees = vec![
        Tree {
            cost: i32::MAX,
            ..Tree::default()
        };
        n
    ];
    let mut price = vec![i32::MAX; n];
    let mut choice = vec![0; n];
    price[0] = 0;
    for mask in 1..n {
        if mask.is_power_of_two() {
            let (P(x, y), rate) = ports[mask.trailing_zeros() as usize];
            trees[mask] = Tree {
                x,
                lo: y,
                hi: y,
                cost: 0,
                rate,
                left: 0,
            };
        } else if mask.count_ones() <= 6
            && (ports[mask.ilog2() as usize].0 .1 - ports[mask.trailing_zeros() as usize].0 .1)
                <= span
        {
            for left in partitions(mask) {
                let (a, z) = (trees[left], trees[mask ^ left]);
                if a.cost == i32::MAX || z.cost == i32::MAX || a.rate + z.rate > cap + EPS {
                    continue;
                }
                let merged = Tree::join(a, z, left, tariff);
                if merged.cost < trees[mask].cost {
                    trees[mask] = merged;
                }
            }
        }
        if trees[mask].cost < i32::MAX {
            choice[mask] = mask;
            price[mask] = trees[mask].lead(mid) + 5;
        }
        for remain in partitions(mask) {
            let front = mask ^ remain;
            if trees[front].cost == i32::MAX {
                continue;
            }
            let total = trees[front].lead(mid) + 5 + price[remain];
            if total < price[mask] {
                price[mask] = total;
                choice[mask] = front;
            }
        }
    }
    let mut roots = Vec::new();
    let mut mask = n - 1;
    while mask != 0 {
        roots.push(choice[mask]);
        mask ^= choice[mask];
    }
    (trees, roots)
}

struct Wiring<'a> {
    item: &'a str,
    ports: &'a [Endpoint],
    trees: &'a [Tree],
}
impl Wiring<'_> {
    fn insert(
        &self,
        g: &mut Graph,
        offsets: &mut Vec<P>,
        mask: usize,
        root: bool,
    ) -> Answer<Endpoint> {
        if mask.is_power_of_two() {
            return Ok(self.ports[mask.trailing_zeros() as usize]);
        }
        let left = self.trees[mask].left;
        let mut parts = [left, mask ^ left];
        parts.sort_by_key(|&i| self.trees[i].lo + self.trees[i].hi);
        let rates = parts.map(|i| (self.item, self.trees[i].rate));
        let id = split(g, self.item, rates, root)?;
        offsets.push(P::default());
        for (port, child) in parts.into_iter().enumerate() {
            let target = self.insert(g, offsets, child, false)?;
            g.edges.push((at(id, port), target));
        }
        Ok(at(id, 0))
    }
}

pub(in crate::placement) fn connect(
    g: &mut Graph,
    offsets: &mut Vec<P>,
    budget: f64,
    threshold: f64,
    spans: &BTreeMap<String, i32>,
) -> Answer<()> {
    let mut groups = BTreeMap::<String, Vec<Endpoint>>::new();
    for pin in std::mem::take(&mut g.external) {
        groups
            .entry(g.sink(pin).name.clone())
            .or_default()
            .push(pin);
    }
    for (item, mut targets) in groups {
        let cap = data().belt_rate(&item).min(budget) * 0.93;
        // A bounded subset DP runs on contiguous intervals of the supply face.
        targets.sort_by_key(|&t| {
            let P(x, y) = real(g, t, false, offsets).p;
            (y, x)
        });
        for chunk in targets.chunks(12) {
            let ends = chunk
                .iter()
                .map(|&t| (real(g, t, false, offsets).p, g.sink(t).rate))
                .collect::<Vec<_>>();
            let (trees, roots) = select(
                &ends,
                cap,
                threshold.clamp(1., 40.).round() as i32 + 4,
                spans.get(&item).copied().unwrap_or(i32::MAX),
            );
            let wiring = Wiring {
                item: &item,
                ports: chunk,
                trees: &trees,
            };
            for mask in roots {
                let first = wiring.insert(g, offsets, mask, true)?;
                g.external.push(first);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pair_of_adjacent_receivers_can_share_a_distant_branch() {
        let (_, mut roots) = select(
            &[(P(4, 40), 5.), (P(96, 44), 3.), (P(98, 42), 3.)],
            10.,
            9,
            i32::MAX,
        );
        roots.sort_unstable();
        assert_eq!(roots, [1, 6]);
    }
    #[test]
    fn a_limited_span_regroups_terminals_across_the_feed_edge() {
        let ends = [
            (P(75, 2), 2.),
            (P(77, 5), 3.),
            (P(21, 37), 1.5),
            (P(78, 43), 0.75),
        ];
        let (_, mut groups) = select(&ends, 14., 6, 6);
        groups.sort_unstable();
        assert_eq!(groups, [3, 12]);
    }

    #[test]
    fn each_terminal_appears_once_and_each_combined_load_fits() {
        let ends = (0..12)
            .map(|i| (P(40 + i, 2 * i), if i == 1 { 15. } else { 2.25 }))
            .collect::<Vec<_>>();
        let (trees, roots) = select(&ends, 13.95, 7, i32::MAX);
        let mut served = 0;
        for root in roots {
            assert!(root.is_power_of_two() || trees[root].rate <= 13.95);
            assert_eq!(served & root, 0);
            served |= root;
        }
        assert_eq!(served, 4095);
    }
}
