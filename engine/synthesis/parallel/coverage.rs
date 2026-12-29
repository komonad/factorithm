//! Equal local coverage patterns are indivisible across repeated columns.
//! A proposed removal must leave the target speed at each recipient.
use super::*;
use std::cmp::Reverse;
use std::collections::BTreeSet;

struct Recipient {
    anchor: P,
    step: usize,
    lo: P,
    area: P,
    fields: usize,
    spare: usize,
}

pub(super) fn reduce(b: &mut Board, plan: &Plan, utilization: f64, percent: u8) {
    let mut consumers = vec![];
    for (step, op) in plan.processes.iter().enumerate() {
        let group = b
            .entities
            .iter()
            .filter(|e| e.recipe == op.recipe && e.name == op.machine)
            .collect::<Vec<_>>();
        if group.is_empty() {
            continue;
        }
        let required =
            op.runs_s * (1. + f64::from(percent) / 100.) / (utilization * group.len() as f64);
        let mut recipients = vec![];
        let side = data().beacon.reach + 1;
        for e in group {
            let fields = crate::towers::coverage_on(b, e.pos, e.size);
            recipients.push(Recipient {
                step,
                anchor: e.pos,
                lo: e.pos - P(e.size.0 / 2 + side, e.size.1 / 2 + side),
                area: e.size + P(side * 2, side * 2),
                fields,
                spare: 0,
            });
        }
        // A heterogeneous row can rely on faster neighbors to compensate
        // for a slower tap. Its surplus is already committed to that tap.
        if recipients
            .iter()
            .all(|m| op.capacity(m.fields) + EPS >= required)
        {
            for m in &mut recipients {
                m.spare = (1..=m.fields)
                    .take_while(|n| op.capacity(m.fields - n) + EPS >= required)
                    .count();
            }
        }
        consumers.extend(recipients);
    }
    let mut patterns = BTreeMap::<_, Vec<_>>::new();
    let wired: BTreeSet<_> = b.wires.iter().flat_map(|w| [w[0], w[2]]).collect();
    for (i, e) in b.entities.iter().enumerate() {
        if e.name != BEACON || wired.contains(&(i + 1)) {
            continue;
        }
        let mut signature = consumers
            .iter()
            .filter(|m| (e.pos - m.lo).inside(m.area))
            .map(|m| (m.step, m.anchor - e.pos))
            .collect::<Vec<_>>();
        signature.sort_unstable();
        patterns.entry(signature).or_default().push(e.pos);
    }
    let mut groups = patterns.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(targets, positions)| (Reverse(positions.len()), targets.len()));
    let mut removals = BTreeSet::new();
    for (_, positions) in groups {
        let drops = consumers
            .iter()
            .map(|m| {
                positions
                    .iter()
                    .filter(|&&p| (p - m.lo).inside(m.area))
                    .count()
            })
            .collect::<Vec<_>>();
        if consumers.iter().zip(&drops).all(|(m, &n)| m.spare >= n) {
            removals.extend(positions);
            for (m, n) in consumers.iter_mut().zip(drops) {
                m.spare -= n;
            }
        }
    }
    b.remove_unwired(&removals);
}

/// One anchor can serve any position in the intersection of its recipients'
/// influence rectangles. The assigned field is preserved on each recipient.
#[derive(Clone)]
pub(super) struct Mobile {
    pub origin: P,
    pub slots: Vec<P>,
    targets: Vec<(P, P, usize)>,
}

pub(super) fn release(b: &mut Board, protect: &BTreeSet<P>) -> Vec<Mobile> {
    let mut mobile = vec![];
    let mut removed = BTreeSet::new();
    let wired: BTreeSet<_> = b.wires.iter().flat_map(|w| [w[0], w[2]]).collect();
    let side = dimensions(BEACON, N).0;
    let margin = data().beacon.reach + side / 2;
    let surfaces = b
        .entities
        .iter()
        .filter(|e| !e.recipe.is_empty())
        .map(|e| {
            let delta = P(margin, margin);
            let lo = e.pos - P(e.size.0 / 2, e.size.1 / 2) - delta;
            (lo, lo + e.size + delta + delta)
        })
        .collect::<Vec<_>>();
    for (i, e) in b.entities.iter().enumerate() {
        if e.name != BEACON || wired.contains(&(i + 1)) {
            continue;
        }
        let range = surfaces
            .iter()
            .copied()
            .filter(|&(lo, hi)| (e.pos - lo).inside(hi - lo))
            .reduce(|(a, z), (p, q)| {
                (P(a.0.max(p.0), a.1.max(p.1)), P(z.0.min(q.0), z.1.min(q.1)))
            });
        let Some((lo, hi)) = range else {
            continue;
        };
        let mut slots = rect(lo, hi)
            .filter(|&p| {
                square(p, side).all(|q| {
                    !protect.contains(&q)
                        && !b.reserved.contains(&q)
                        && b.occ.get(&q).is_none_or(|&owner| {
                            owner == i
                                || (b.entities[owner].name == BEACON
                                    && !wired.contains(&(owner + 1)))
                        })
                })
            })
            .collect::<Vec<_>>();
        if slots.len() <= 1 {
            continue;
        }
        slots.sort_by_key(|&q| (q.distance(e.pos), q.square(e.pos), q));
        removed.insert(e.pos);
        let targets = b
            .entities
            .iter()
            .filter(|m| !m.recipe.is_empty())
            .filter_map(|m| {
                let lo = m.pos - P(m.size.0 / 2 + margin, m.size.1 / 2 + margin);
                (e.pos - lo)
                    .inside(m.size + P(2 * margin, 2 * margin))
                    .then(|| (m.pos, m.size, crate::towers::coverage_on(b, m.pos, m.size)))
            })
            .collect();
        mobile.push(Mobile {
            origin: e.pos,
            slots,
            targets,
        });
    }
    b.remove_unwired(&removed);
    mobile
}

fn assign(options: &[Vec<P>], selected: &mut Vec<P>, remaining: &mut usize) -> bool {
    let Some(sites) = options.get(selected.len()) else {
        return true;
    };
    let side = dimensions(BEACON, N).0;
    for &p in sites {
        if *remaining == 0 {
            break;
        }
        *remaining -= 1;
        if selected
            .iter()
            .any(|q| (q.0 - p.0).abs() < side && (q.1 - p.1).abs() < side)
        {
            continue;
        }
        selected.push(p);
        if assign(options, selected, remaining) {
            return true;
        }
        selected.pop();
    }
    false
}

pub(super) fn restore(
    b: &mut Board,
    protected: &BTreeSet<P>,
    list: &[(usize, Mobile)],
    offsets: &[P],
    size: P,
    shared: bool,
) -> Answer<Vec<(P, P)>> {
    let side = dimensions(BEACON, N).0;
    let mut locations = vec![];
    let mut surplus = BTreeMap::<P, i32>::new();
    for (id, unit) in list {
        let delta = offsets[*id];
        let mut targets = Vec::new();
        if shared {
            for &(p, body, n) in &unit.targets {
                let center = p + delta;
                *surplus.entry(center).or_insert_with(|| {
                    crate::towers::coverage_on(b, center, body) as i32 - n as i32
                }) += 1;
                targets.push(center);
            }
        }
        let slots = unit
            .slots
            .iter()
            .map(|p| *p + delta)
            .filter(|&p| {
                square(p, side).all(|q| {
                    q.inside(size)
                        && q.0 > 0
                        && q.0 + 1 < size.0
                        && !b.occ.contains_key(&q)
                        && !b.reserved.contains(&q)
                        && !protected.contains(&q)
                })
            })
            .collect::<Vec<_>>();
        locations.push((unit.origin + delta, slots, targets));
    }
    locations.sort_by_key(|(origin, options, targets)| (options.len(), targets.len(), *origin));
    // Every remaining site covers all its original receivers. A field
    // supplied by another block can only retire one obligation per receiver.
    let mut needed = Vec::new();
    for (origin, slots, targets) in locations {
        if shared && targets.iter().all(|p| surplus[p] > 0) {
            for p in targets {
                *surplus.get_mut(&p).unwrap() -= 1;
            }
            continue;
        }
        if slots.is_empty() {
            return Err(format!("无等效覆盖站址 {origin:?}"));
        }
        needed.push((origin, slots));
    }
    let (origins, slots): (Vec<_>, Vec<_>) = needed.into_iter().unzip();
    let mut chosen = Vec::new();
    let mut remaining = 16384;
    require(assign(&slots, &mut chosen, &mut remaining), "塔位相互遮挡")?;
    let mut shifts = vec![];
    for (p, z) in origins.into_iter().zip(chosen) {
        if p != z {
            shifts.push((p, z));
        }
        b.beacon(z)?;
    }
    Ok(shifts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_components_preserve_each_receivers_field_count() -> Answer<()> {
        let center = P(12, 9);
        let mut b = Board::default();
        b.add("assembling-machine-3", center, N, json!({}))?;
        b.beacon(P(12, 5))?;
        let unit = |pos: P, free: bool| {
            (
                0,
                Mobile {
                    origin: pos,
                    slots: if free { vec![pos] } else { vec![] },
                    targets: vec![(center, P(3, 3), 2)],
                },
            )
        };
        let left = P(8, 9);
        let right = P(16, 9);
        let test = |b: &mut Board, free, shared| {
            restore(
                b,
                &BTreeSet::new(),
                &[unit(left, false), unit(right, free)],
                &[P(0, 0)],
                P(25, 19),
                shared,
            )
        };
        assert!(test(&mut b.clone(), false, true).is_err());
        assert!(test(&mut b.clone(), true, false).is_err());
        test(&mut b, true, true)?;
        assert_eq!(crate::towers::coverage_on(&b, center, P(3, 3)), 2);
        Ok(())
    }
}
