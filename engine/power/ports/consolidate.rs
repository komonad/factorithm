//! Projection intervals where one or two pads are the only providers.
//! A single replacement must contain the bounding box of their joint loss.
use super::{within, BTreeMap, LINK, P, SIDE};

#[derive(Clone, Copy)]
struct Rect(P, P);

impl Rect {
    fn union(self, other: Self) -> Self {
        Self(
            P(self.0 .0.min(other.0 .0), self.0 .1.min(other.0 .1)),
            P(self.1 .0.max(other.1 .0), self.1 .1.max(other.1 .1)),
        )
    }
    fn covered(self, p: P, r: i32) -> bool {
        p.0 - r <= self.0 .0 && p.1 - r <= self.0 .1 && p.0 + r >= self.1 .0 && p.1 + r >= self.1 .1
    }
}

fn witnesses(size: P, ports: &[P], r: i32) -> Vec<Vec<Option<Rect>>> {
    let cuts = |n: i32, axis: fn(&P) -> i32| {
        let mut edges = vec![0, n];
        for x in ports.iter().map(axis) {
            edges.extend([x - r, x + r].into_iter().filter(|&x| 0 < x && x < n));
        }
        edges.sort_unstable();
        edges.dedup();
        edges
    };
    let xs = cuts(size.0, |p| p.0);
    let ys = cuts(size.1, |p| p.1);
    let mut lost = vec![vec![None::<Rect>; ports.len()]; ports.len()];
    for x in xs.windows(2) {
        let strip = ports
            .iter()
            .enumerate()
            .filter(|(_, p)| (p.0 - r..p.0 + r).contains(&x[0]))
            .collect::<Vec<_>>();
        for y in ys.windows(2) {
            let mut providers = strip
                .iter()
                .filter(|(_, p)| (p.1 - r..p.1 + r).contains(&y[0]))
                .map(|&(i, _)| i);
            let Some(i) = providers.next() else { continue };
            let j = providers.next().unwrap_or(i);
            if providers.next().is_some() {
                continue;
            }
            let bounds = Rect(P(x[0], y[0]), P(x[1], y[1]));
            lost[i][j] = Some(lost[i][j].map_or(bounds, |old| old.union(bounds)));
        }
    }
    lost
}

fn connected(ports: &[P]) -> bool {
    let Some((&first, rest)) = ports.split_first() else {
        return false;
    };
    let mut queue = vec![first];
    let mut pending = rest.to_vec();
    while let Some(q) = queue.pop() {
        pending.retain(|&p| {
            if within(p, q, LINK) {
                queue.push(p);
                false
            } else {
                true
            }
        });
    }
    pending.is_empty()
}

pub(super) fn reduce(size: P, r: i32, mut ports: Vec<P>, costs: &BTreeMap<P, i32>) -> Vec<P> {
    loop {
        if ports.len() <= 1 {
            break;
        }
        let lost = witnesses(size, &ports, r);
        let mut removable = (0..ports.len())
            .filter(|&i| lost[i][i].is_none())
            .collect::<Vec<_>>();
        removable.sort_by_key(|&i| std::cmp::Reverse(costs[&ports[i]]));
        if let Some(i) = removable.into_iter().find(|&i| {
            let mut next = ports.clone();
            next.remove(i);
            connected(&next)
        }) {
            ports.remove(i);
            continue;
        }
        let mut best = None;
        for i in 0..ports.len() {
            for j in i + 1..ports.len() {
                let Some(rect) = [lost[i][i], lost[i][j], lost[j][j]]
                    .into_iter()
                    .flatten()
                    .reduce(Rect::union)
                else {
                    continue;
                };
                if rect.1 .0 - rect.0 .0 > 2 * r || rect.1 .1 - rect.0 .1 > 2 * r {
                    continue;
                }
                let mut kept = ports.clone();
                kept.remove(j);
                kept.remove(i);
                let old = costs[&ports[i]].max(costs[&ports[j]]);
                for (&p, &cost) in
                    costs.range(P(rect.1 .0 - r, i32::MIN)..=P(rect.0 .0 + r, i32::MAX))
                {
                    if cost > old
                        || !rect.covered(p, r)
                        || kept.iter().any(|&q| within(p, q, SIDE - 1))
                    {
                        continue;
                    }
                    let off_axis = kept.iter().filter(|q| p.0 != q.0 && p.1 != q.1).count();
                    let score = (
                        cost - costs[&ports[i]] - costs[&ports[j]],
                        off_axis,
                        i,
                        j,
                        p,
                    );
                    if best.is_some_and(|b| b <= score) {
                        continue;
                    }
                    kept.push(p);
                    if connected(&kept) {
                        best = Some(score);
                    }
                    kept.pop();
                }
            }
        }
        let Some((_, _, i, j, p)) = best else { break };
        ports.remove(j);
        ports[i] = p;
    }
    ports
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_pair_must_cover_the_strip_between_its_exclusive_cells() {
        let sites = [P(24, 25), P(61, 25), P(72, 25), P(106, 25), P(65, 25)];
        let costs = sites
            .into_iter()
            .map(|p| (p, 100))
            .collect::<BTreeMap<_, _>>();
        let result = reduce(P(130, 50), 25, sites[0..4].to_vec(), &costs);
        assert_eq!(result.len(), 3);
        assert!(connected(&result));
        assert!((0..130).all(|x| result.iter().any(|p| (p.0 - 25..p.0 + 25).contains(&x))));
    }

    #[test]
    fn a_bridge_without_exclusive_building_area_keeps_the_network_connected() {
        let sites = [P(30, 20), P(80, 20), P(130, 20)];
        let costs = sites
            .into_iter()
            .map(|p| (p, 100))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(reduce(P(160, 40), 55, sites.to_vec(), &costs), sites);
    }
}
