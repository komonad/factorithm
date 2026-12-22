//! Supply columns carry identical items, but their order can force a belt
//! to cross an entire production line before returning to a nearby inlet.
use super::*;

fn swap(d: &mut Draft, i: usize, j: usize) {
    let (a, b) = (d.links[i].from, d.links[j].from);
    d.links[i].from = b;
    d.links[j].from = a;
    let x = d.b.feeder_load.remove(&a.p);
    let y = d.b.feeder_load.remove(&b.p);
    if let Some(x) = x {
        d.b.feeder_load.insert(b.p, x);
    }
    if let Some(y) = y {
        d.b.feeder_load.insert(a.p, y);
    }
}

pub(crate) fn rewire(draft: &Draft) -> Vec<Draft> {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut pairs = Vec::new();
    for (i, l) in draft.links.iter().enumerate() {
        if l.from.p.0 == 0
            && l.from.d == E
            && !l.item.contains('|')
            && draft.b.get(l.from.p).is_some_and(|e| {
                e.name == LOAD
                    && e.attrs["type"] == "output"
                    && e.attrs.get("control_behavior").is_none()
            })
        {
            groups.entry(&l.item).or_default().push(i);
        }
    }
    for ids in groups.values().filter(|v| v.len() > 1) {
        for &i in ids {
            let l = &draft.links[i];
            let delta = (l.to.p.1 - l.from.p.1).abs();
            if l.to.p.0 > 7 || delta <= l.to.p.0 {
                continue;
            }
            let &j = ids
                .iter()
                .min_by_key(|&&j| (draft.links[j].from.p.1 - l.to.p.1).abs())
                .unwrap();
            if i != j {
                pairs.push((Reverse(delta - l.to.p.0), i.min(j), i.max(j)));
            }
        }
    }
    pairs.sort_unstable();
    let mut seen = BTreeSet::new();
    pairs
        .into_iter()
        .filter(|&(_, i, j)| seen.insert((i, j)))
        .take(2)
        .map(|(_, i, j)| {
            let mut other = draft.clone();
            swap(&mut other, i, j);
            other
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reassignments_keep_independent_loads_and_items() {
        let mut draft = Draft {
            b: Board::default(),
            size: P(30, 26),
            links: vec![],
            offsets: vec![],
        };
        for (k, y, dest, rate) in [
            ("iron-plate", 1, P(3, 19), 3.),
            ("iron-plate", 2, P(24, 4), 6.),
            ("copper-plate", 18, P(24, 19), 4.),
        ] {
            let source = P(0, y);
            draft.b.port(source, k, false).unwrap();
            draft.b.feeder_load.insert(source, rate * 16.);
            draft.links.push(Link {
                from: Pin::new(source, E),
                to: Pin::new(dest, E),
                item: k.into(),
                rate,
            });
        }
        let options = rewire(&draft);
        assert_eq!(options.len(), 1);
        let alt = &options[0];
        assert_eq!(alt.links[0].from.p, P(0, 2));
        assert_eq!(alt.links[1].from.p, P(0, 1));
        assert_eq!(alt.links[2].from.p, P(0, 18));
        assert_eq!(draft.links[0].from.p, P(0, 1));
        for l in &alt.links {
            assert_eq!(alt.b.feeder_load[&l.from.p], l.rate * 16.);
        }
    }
}
