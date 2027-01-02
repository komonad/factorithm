//! Each device can thaw at any contact. Producing and moving the first
//! refill requires an overlapping interval across the chosen supply path.
use super::*;
use crate::heat::charge::Field;

type Interval = (u32, u32);

fn union(intervals: &mut Vec<Interval>) {
    intervals.sort_unstable();
    let mut n = 0;
    for i in 0..intervals.len() {
        let (start, end) = intervals[i];
        if n > 0 && intervals[n - 1].1 >= start {
            intervals[n - 1].1 = intervals[n - 1].1.max(end);
        } else {
            intervals[n] = (start, end);
            n += 1;
        }
    }
    intervals.truncate(n);
}

fn intersection(a: &[Interval], b: &[Interval], out: &mut Vec<Interval>) {
    let (mut i, mut j) = (0, 0);
    out.clear();
    while let (Some(&(s, t)), Some(&(u, v))) = (a.get(i), b.get(j)) {
        let overlap = (s.max(u), t.min(v));
        if overlap.0 < overlap.1 {
            out.push(overlap);
        }
        if t <= v {
            i += 1;
        } else {
            j += 1;
        }
    }
}

pub(super) fn shared(b: &Board, field: &Field, chain: &Chain) -> f64 {
    let mut common = vec![(0, u32::MAX)];
    let mut scratch = Vec::new();
    let mut times = Vec::new();
    for &id in &chain.devices {
        let e = &b.entities[id];
        if data().heat_watts.get(&e.name).is_none_or(|&w| w <= 0.) {
            continue;
        }
        times.clear();
        for p in e.contact() {
            if let Some(v) = b.get(p).and_then(|q| field.trace.get(&q.pos)) {
                times.extend_from_slice(&v.warm);
            }
        }
        union(&mut times);
        intersection(&common, &times, &mut scratch);
        if scratch.is_empty() {
            return 0.;
        }
        std::mem::swap(&mut common, &mut scratch);
    }
    let longest = common.iter().map(|(s, t)| t - s).max().unwrap_or(0);
    f64::from(longest) * field.dt
}

/// Sum one production cycle per fluid stage and the transfer time to
/// the burner. An underground belt advances over its full physical span.
pub(super) fn cycle(b: &Board, plan: &Plan, chain: &Chain) -> f64 {
    let db = data();
    let mut seconds = 0.;
    for &i in &chain.devices {
        let e = &b.entities[i];
        if let Some(tier) = BeltTier::by_name(&e.name) {
            let length = b
                .tunnels
                .iter()
                .find(|t| t.a == e.pos)
                .map_or(1, |t| t.a.distance(t.b));
            seconds += length as f64 / (60. * db.belts[tier.key].speed);
        } else if e.name.ends_with("inserter") {
            let mode = if e
                .stroke()
                .and_then(|h| b.get(h.pickup.tile))
                .is_some_and(delivery)
            {
                "feed"
            } else {
                "direct"
            };
            let q = crate::inserters::throughput(&e.name, mode);
            if q > 0. {
                seconds += crate::inserters::hand_capacity(&e.name) as f64 / q;
            }
        } else if let Some(op) = plan
            .processes
            .iter()
            .find(|op| op.recipe == e.recipe && op.machine == e.name)
        {
            let radius = e.size.0 / 2 + db.beacon.reach + 1;
            let towers = b
                .entities
                .iter()
                .filter(|v| {
                    v.name == BEACON
                        && (e.pos.0 - v.pos.0).abs().max((e.pos.1 - v.pos.1).abs()) <= radius
                })
                .count();
            seconds += 1. / op.capacity(towers);
        } else if let (Some(recipe), Some(m)) =
            (db.recipes.get(&e.recipe), db.machines.get(&e.name))
        {
            seconds += recipe.time / m.speed;
        }
    }
    seconds.max(1. / 60.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heat::charge::Trace;

    #[test]
    fn separated_warm_peaks_do_not_form_a_refill_window() -> Answer<()> {
        let mut b = Board::default();
        b.pipe(P(1, 1), "water")?;
        b.pipe(P(5, 1), "water")?;
        let mut field = Field {
            dt: 0.5,
            trace: BTreeMap::new(),
        };
        let chain = Chain {
            depth: 0,
            devices: vec![0, 1],
        };
        for (x, interval) in [(1, (0, 5)), (5, (5, 12))] {
            b.add(HEAT, P(x, 2), N, json!({}))?;
            field.trace.insert(
                P(x, 2),
                Trace {
                    rise: 40.,
                    warm: vec![interval],
                },
            );
        }
        assert_eq!(shared(&b, &field, &chain), 0.);
        b.add(HEAT, P(2, 2), N, json!({}))?;
        field.trace.insert(
            P(2, 2),
            Trace {
                rise: 40.,
                warm: vec![(3, 8), (10, 11)],
            },
        );
        assert_eq!(shared(&b, &field, &chain), 1.5);
        Ok(())
    }
}
