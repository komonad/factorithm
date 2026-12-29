//! A splitter preserves lane identity across both inputs and outputs.

use super::*;

/// Signed left-minus-right flow when the near lane feeds a pickup first.
/// Each lane carries at most half of the belt's rated throughput.
fn pickup_skew(board: &Board, flow: &Flow) -> f64 {
    let pin = flow.pin;
    let pickup = |side: u8| {
        let d = (pin.d + side) % 4;
        [1, 2].into_iter().any(|reach| {
            board.get(pin.p.step(d, reach)).is_some_and(|arm| {
                arm.stroke().is_some_and(|s|s.pickup.tile==pin.p)
            })
        })
    };
    let sign = i32::from(pickup(3)) - i32::from(pickup(1));
    let spare = (data().belt_rate(&flow.name) - flow.rate).max(0.);
    f64::from(sign) * flow.rate.min(spare)
}

struct Merge {
    left: usize,
    right: usize,
    skew: f64,
    detour: i32,
}

impl Merge {
    fn at(links: &[Link], trunk: &Flow) -> Option<Self> {
        let inlet = |turn: u8| {
            links.iter().position(|link| {
                link.to.p == trunk.pin.p
                    && link.to.d == (trunk.pin.d + turn) % 4
                    && link.item == trunk.name
            })
        };
        let left = inlet(1)?;
        let right = inlet(3)?;
        let (a, b) = (&links[left], &links[right]);
        let distance = |from: &Link, to: &Link| from.from.next().distance(to.to.before());
        Some(Self {
            left,
            right,
            skew: a.rate - b.rate,
            detour: distance(a, b) + distance(b, a) - distance(a, a) - distance(b, b),
        })
    }
}

/// Both merges have two legal approaches. Select the upstream lane assignments
/// together so that downstream pickups can draw from their preferred sides.
pub(super) fn align(board: &Board, links: &mut [Link], inputs: [&Flow; 2], sinks: &[Flow]) {
    let [Some(a), Some(b)] = inputs.map(|source| Merge::at(links, source)) else {
        return;
    };
    let target: f64 = sinks.iter().map(|sink| pickup_skew(board, sink)).sum();
    if target.abs() <= EPS {
        return;
    }
    let mut best = ((a.skew + b.skew - target).abs(), 0, [false, false]);
    for flip in [[false, true], [true, false], [true, true]] {
        let skew = if flip[0] { -a.skew } else { a.skew } + if flip[1] { -b.skew } else { b.skew };
        let loss = (skew - target).abs();
        let extra = i32::from(flip[0]) * a.detour + i32::from(flip[1]) * b.detour;
        if loss + EPS < best.0 || ((loss - best.0).abs() <= EPS && extra < best.1) {
            best = (loss, extra, flip);
        }
    }
    for (node, flip) in [a, b].into_iter().zip(best.2) {
        if flip {
            let old = links[node.left].to;
            links[node.left].to = links[node.right].to;
            links[node.right].to = old;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn junction(p: P) -> [Link; 2] {
        [(S, 80.), (N, 40.)].map(|(d, rate)| Link {
            item: "iron-plate".into(),
            rate,
            from: Pin::new(p.step(d ^ 2, 3), d),
            to: Pin::new(p, d),
        })
    }

    #[test]
    fn downstream_pickup_selects_both_upstream_lanes() {
        let mut board = Board::default();
        let sinks = [P(30, 5), P(30, 11)].map(|p| Flow::new("iron-plate", 120., p, E));
        let inputs = [P(5, 5), P(5, 11)].map(|p| Flow::new("iron-plate", 120., p, E));
        let mut links = inputs
            .iter()
            .flat_map(|i| junction(i.pin.p))
            .collect::<Vec<_>>();
        let assign =
            |b: &Board, links: &mut [Link]| align(b, links, [&inputs[0], &inputs[1]], &sinks);
        assign(&board, &mut links);
        assert_eq!(links[0].to.d, S);
        for sink in &sinks {
            board
                .add("bulk-inserter", sink.pin.p.step(S, 1), N, json!({}))
                .unwrap();
        }
        assign(&board, &mut links);
        for pair in links.chunks_exact(2) {
            assert_eq!((pair[0].to.d, pair[1].to.d), (N, S));
            assert_eq!((pair[0].rate, pair[1].rate), (80., 40.));
        }
        assign(&board, &mut links);
        assert_eq!(links[0].to.d, N);
    }

    #[test]
    fn pickup_reach_direction_and_lane_capacity_bound_skew() {
        let p = P(6, 3);
        let mut board = Board::default();
        board
            .add(crate::inserters::LONG, p.step(W, 2), E, json!({}))
            .unwrap();
        board
            .add("bulk-inserter", p.step(E, 1), E, json!({}))
            .unwrap();
        let cap = data().belt_rate("iron-plate");
        let rate = |d, q| pickup_skew(&board, &Flow::new("iron-plate", q, p, d));
        assert_eq!(rate(N, cap * 0.75), cap * 0.25);
        assert_eq!(rate(S, cap * 0.75), -cap * 0.25);
        assert_eq!(rate(N, cap), 0.);
        assert_eq!(rate(W, cap * 0.25), 0.);
    }
}
