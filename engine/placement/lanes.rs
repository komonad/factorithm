//! A mixed belt has two independent directional demands and one physical path.
//! Pair after rotations so lane order agrees with the incoming belt heading.
use super::*;
use crate::contacts::Lane;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(crate) struct Pair {
    pub left: Endpoint,
    pub right: Endpoint,
    pub pin: Pin,
    pub item: String,
    pub rate: f64,
}
impl Pair {
    pub fn find(g: &Graph, plan: &Plan, offsets: &[P]) -> BTreeMap<Endpoint, Self> {
        Self::from_endpoints(g, plan, g.external.iter().copied(), Some(offsets))
    }

    pub(crate) fn from_endpoints(
        g: &Graph,
        plan: &Plan,
        ends: impl Iterator<Item = Endpoint>,
        offsets: Option<&[P]>,
    ) -> BTreeMap<Endpoint, Self> {
        if !g.mixed_inlets {
            return BTreeMap::new();
        }
        let mut pins = BTreeMap::<(usize, P), Vec<Endpoint>>::new();
        for ep in ends {
            let f = g.sink(ep);
            pins.entry((ep.owner, f.pin.p)).or_default().push(ep);
        }
        let mut pairs = BTreeMap::new();
        for ((owner, p), set) in pins {
            let tile = offsets.map_or(p, |v| p + v[owner]);
            let &[a, z] = set.as_slice() else { continue };
            if a.owner != z.owner {
                continue;
            }
            let block = &g.blocks[a.owner];
            if block.full.contains(&a.port) || block.full.contains(&z.port) {
                continue;
            }
            let f = g.sink(a);
            let h = g.sink(z);
            if f.name == h.name
                || f.pin.arrivals != 0
                || h.pin.arrivals != 0
                || f.pin.d ^ h.pin.d != 2
            {
                continue;
            }
            let Some(belt) = block
                .cell
                .board
                .get(f.pin.p)
                .filter(|e| e.name.ends_with("transport-belt"))
            else {
                continue;
            };
            let (left, right) = match Lane::deposited(belt.d, f.pin.d) {
                Some(Lane::Left) => (a, z),
                Some(Lane::Right) => (z, a),
                None => continue,
            };
            let (l, r) = (g.sink(left), g.sink(right));
            if [l, r]
                .iter()
                .any(|v| v.rate * 2. > plan.belts.input.rate(data(), &v.name) + crate::plan::EPS)
            {
                continue;
            }
            // Every lane keeps its own rate even when the adjacent lane is idle.
            let rate = 2. * l.rate.max(r.rate);
            let pair = Self {
                left,
                right,
                pin: Pin::new(tile, belt.d),
                item: format!("{}|{}", l.name, r.name),
                rate,
            };
            pairs.insert(left, pair.clone());
            pairs.insert(right, pair);
        }
        pairs
    }
}
