//! A two-lane supply can enter a single-predecessor corner or the
//! entrance of a paired underground belt at the requested boundary speed.
use crate::board::{BeltTier, Board, E, LOAD, N, P, S};
use crate::contacts::Lane;
use std::collections::BTreeSet;

fn feeds_both(b: &Board, p: P) -> bool {
    let Some(e) = b.get(p) else {
        return false;
    };
    [Lane::Left, Lane::Right]
        .into_iter()
        .all(|lane| b.entrance(e, E, lane) == Some(lane))
}

fn side_feed(b: &Board, p: P) -> bool {
    [N, S].into_iter().any(|d| b.feeds_belt(p.step(d, -1), d))
}

/// The decoded exchange string has no planned tunnel list. Walk to the
/// nearest parallel mouth on the specified tier and check its actual role.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) fn matches_tier(b: &Board, loader: P, tier: BeltTier) -> bool {
    let p = loader.step(E, 1);
    let Some(e) = b.get(p) else {
        return false;
    };
    if !feeds_both(b, p) {
        return false;
    }
    if e.name == tier.ground {
        return e.d == E || b.bend(e) == Some(E);
    }
    if e.name != tier.underground || e.d != E || e.attrs["type"] != "input" || side_feed(b, p) {
        return false;
    }
    for span in 1..=tier.reach() {
        let q = p.step(E, span);
        if let Some(z) = b
            .get(q)
            .filter(|v| v.name == tier.underground && v.d % 2 == E % 2)
        {
            return span >= 2 && z.d == E && z.attrs["type"] == "output" && !side_feed(b, q);
        }
    }
    false
}

/// Pending paths have no final tier or hand assignment. Charge an extra
/// column only for a known obstacle, then re-evaluate after negotiation.
pub(crate) fn projects_extension(
    b: &Board,
    preview: &crate::fabric::Preview,
    config: super::Belts,
) -> bool {
    if config.input.tier == config.allowed.primary().key {
        return false;
    }
    let reach = config.input.belt().reach();
    b.ports.iter().any(|&(p, _, output)| {
        if output || b.get(p).is_none_or(|e| e.name != LOAD) {
            return false;
        }
        let at = p.step(E, 1);
        if let Some(e) = b.get(at) {
            if e.name.ends_with("transport-belt") {
                return e.d != E && !feeds_both(b, at);
            }
            if e.d != E || !e.name.ends_with("underground-belt") || e.attrs["type"] != "input" {
                return true;
            }
        }
        let end = preview
            .inlet_spans
            .iter()
            .find(|(q, _)| *q == at)
            .map(|v| v.1)
            .or_else(|| {
                b.tunnels
                    .iter()
                    .find(|t| t.a == at && t.d == E && t.layer != 3)
                    .map(|t| t.b)
            });
        let second = at.step(E, 1);
        end.is_some_and(|q| q.distance(at) > reach)
            && (b.occ.contains_key(&second)
                || b.reserved.contains(&second)
                || preview.occupied.contains(&second))
    })
}

pub(super) fn install(b: &mut Board, tier: BeltTier) -> bool {
    let mut protected = BTreeSet::new();
    for &[a, _, z, _] in &b.wires {
        protected.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
    }
    for e in &b.entities {
        if let Some(stroke) = e.stroke() {
            protected.extend([stroke.pickup.tile, stroke.drop.tile]);
        }
        if let Some(point) = e.ejection() {
            protected.insert(point.tile);
        }
    }
    let mut changes = vec![];
    let mut tunnels = vec![];
    let mut prefixes = vec![];
    for &(loader, ref item, out) in &b.ports {
        if out || b.get(loader).is_none_or(|e| e.name != LOAD) {
            continue;
        }
        let p = loader.step(E, 1);
        let Some(&i) = b.occ.get(&p) else {
            return false;
        };
        let e = &b.entities[i];
        if !feeds_both(b, p)
            || e.attrs.get("control_behavior").is_some()
            || e.cargo.iter().any(|k| k != item)
        {
            return false;
        }
        if e.name.ends_with("transport-belt") {
            if e.d != E && (b.bend(e) != Some(E) || protected.contains(&p)) {
                return false;
            }
            changes.push((i, tier.ground));
        } else {
            let Some((n, t)) = b
                .tunnels
                .iter()
                .enumerate()
                .find(|(_, t)| t.a == p && t.d == E && t.layer != 3)
            else {
                return false;
            };
            let span = t.a.distance(t.b);
            if span < 2 || protected.contains(&p) || side_feed(b, p) {
                return false;
            }
            let pair_ok = span <= tier.reach()
                && !protected.contains(&t.b)
                && !side_feed(b, t.b)
                && b.get(t.b).is_some_and(|z| {
                    z.attrs.get("control_behavior").is_none() && z.cargo.iter().all(|k| k == item)
                })
                && !b.tunnels.iter().any(|other| {
                    other.layer == tier.layer
                        && other.d % 2 == t.d % 2
                        && other.a.1 == t.a.1
                        && other.a != p
                        && other.a.0.min(other.b.0) <= t.b.0
                        && other.a.0.max(other.b.0) >= t.a.0
                });
            if !pair_ok {
                // Move only the entrance. The original faster tunnel keeps
                // its exit, landing lane and every downstream connection.
                let start = p.step(E, 1);
                if span <= 2
                    || b.occ.contains_key(&start)
                    || b.reserved.contains(&start)
                    || b.heat_clearance.contains(&start)
                    || protected.contains(&start)
                    || b.openings.contains_key(&start)
                    || side_feed(b, start)
                    || !t.inside().any(|q| b.occ.contains_key(&q))
                {
                    return false;
                }
                prefixes.push((i, n, start));
                continue;
            }
            for q in [t.a, t.b] {
                changes.push((b.occ[&q], tier.underground));
            }
            tunnels.push(n);
        }
    }
    // A bank changes atomically. Recheck every parallel pairing after
    // shortening selected spans and remapping the remaining tunnel layers.
    let mut next = b.clone();
    for (i, name) in changes {
        next.entities[i].name = name.into();
    }
    for i in tunnels {
        next.tunnels[i].layer = tier.layer;
    }
    for (i, n, start) in prefixes {
        let p = next.entities[i].pos;
        next.occ.remove(&p);
        next.entities[i].pos = start;
        next.occ.insert(start, i);
        next.tunnels[n].a = start;
        let Ok(j) = next.add(tier.ground, p, E, serde_json::json!({})) else {
            return false;
        };
        next.entities[j].cargo = next.entities[i].cargo.clone();
    }
    if next.check_belt_pairs().is_err() {
        return false;
    }
    *b = next;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, W};
    use serde_json::json;

    fn launch(d: u8) -> Board {
        let mut b = Board::default();
        b.port(P(0, 2), "iron-ore", false).unwrap();
        b.belt(P(1, 2), d).unwrap();
        b
    }

    #[test]
    fn both_lanes_enter_only_an_unopposed_curve() {
        for tier in BeltTier::ALL {
            for d in [N, E, S, W] {
                let mut b = launch(d);
                assert_eq!(install(&mut b, tier), d != W);
                assert_eq!(matches_tier(&b, P(0, 2), tier), d != W);
                if d == E || d == W {
                    continue;
                }
                let mut blocked = launch(d);
                blocked.belt(P(1, 2).step(d, -1), d).unwrap();
                assert!(!install(&mut blocked, tier));
                assert!(!matches_tier(&blocked, P(0, 2), tier));
                let mut contact = launch(d);
                contact.add(BULK, P(2, 2), E, json!({})).unwrap();
                assert!(!install(&mut contact, tier));
            }
        }
    }

    #[test]
    fn a_bank_switches_only_when_both_mouths_can_change_tier() {
        let low = BeltTier::by_key("basic").unwrap();
        for distance in 2..=11 {
            let mut b = launch(S);
            b.port(P(0, 4), "coal", false).unwrap();
            b.underground(P(1, 4), P(1 + distance, 4), E, 1).unwrap();
            let expected = distance <= low.reach();
            assert_eq!(install(&mut b, low), expected);
            for y in [2, 4] {
                assert_eq!(matches_tier(&b, P(0, y), low), expected);
            }
            assert_eq!(b.tunnels[0].layer, if expected { low.layer } else { 1 });
            b.check_belt_pairs().unwrap();
        }
    }

    #[test]
    fn intersecting_collinear_mouths_roll_back_the_whole_bank() {
        let low = BeltTier::by_key("basic").unwrap();
        let mut b = launch(N);
        b.port(P(0, 5), "coal", false).unwrap();
        b.underground(P(1, 5), P(6, 5), E, 1).unwrap();
        b.underground(P(5, 5), P(2, 5), W, low.layer).unwrap();
        assert!(!install(&mut b, low));
        assert_eq!(b.get(P(1, 2)).unwrap().name, crate::board::TURBO);
        b.check_belt_pairs().unwrap();
    }

    #[test]
    fn a_longer_tunnel_can_leave_its_first_tile_at_the_supply_speed() {
        let mut b = Board::default();
        let low = BeltTier::by_key("basic").unwrap();
        b.port(P(0, 3), "coal", false).unwrap();
        b.underground(P(1, 3), P(8, 3), E, 1).unwrap();
        b.tag(P(1, 3), "coal");
        b.add("steel-chest", P(5, 3), N, json!({})).unwrap();
        let mut other = b.clone();
        other.belt(P(2, 2), S).unwrap();
        assert!(!install(&mut other, low));
        assert!(install(&mut b, low));
        b.check_belt_spans().unwrap();
        assert_eq!(b.get(P(1, 3)).unwrap().name, low.ground);
        assert_eq!(b.get(P(1, 3)).unwrap().cargo, ["coal"]);
        assert_eq!(b.tunnels[0].a, P(2, 3));
        assert_eq!(b.tunnels[0].b, P(8, 3));
        assert_eq!(b.tunnels[0].layer, 1);
    }

    #[test]
    fn preview_prices_the_first_tunnel_by_span_and_available_surface() {
        let job = crate::plan::Job::parse(
            r#"{"spm":60,"belts":{"allowed":["basic","fast"],"input":{"tier":"basic"}}}"#,
        )
        .unwrap();
        let mut b = Board::default();
        let p = P(0, 2);
        let end = P(9, 2);
        b.port(p, "iron-plate", false).unwrap();
        b.belt(end, E).unwrap();
        for x in 2..=6 {
            for y in 0..5 {
                b.add("steel-chest", P(x, y), N, json!({})).unwrap();
            }
        }
        let link = crate::fabric::Link {
            item: "iron-plate".into(),
            rate: 3.,
            from: crate::board::Pin::new(p, E),
            to: crate::board::Pin::new(end, E),
        };
        let mut preview = crate::fabric::probe(
            &b,
            P(11, 5),
            &[link],
            0,
            &job,
            &mut crate::fabric::Conflict::default(),
        )
        .unwrap();
        assert_eq!(preview.inlet_spans.len(), 1);
        assert!(projects_extension(&b, &preview, job.effective_belts()));
        b.remove_unwired(&BTreeSet::from([P(2, 2)]));
        assert!(!projects_extension(&b, &preview, job.effective_belts()));
        preview.occupied.insert(P(2, 2));
        assert!(projects_extension(&b, &preview, job.effective_belts()));
        preview.inlet_spans[0].1 = P(6, 2);
        assert!(!projects_extension(&b, &preview, job.effective_belts()));
    }
}
