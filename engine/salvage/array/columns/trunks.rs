//! Parallel filters share a northbound collector. A tunnel crosses the
//! mixed belt and its pickup arms. Its exit also receives local drops.
use super::{Answer, Board, Map, Rack, Sorter, EPS, N, P, S};
use crate::board::E;
use crate::salvage::Role;
use std::collections::{BTreeMap, BTreeSet};

/// The first pickup is displaced by any preceding priority splitters.
/// Align output columns by their actual pins, then translate the chain
/// until each selector clears its upstream turn.
pub(super) fn align(sorters: &[&Sorter], turns: &[i32]) -> Answer<Vec<i32>> {
    let mut anchors = Map::<i32>::new();
    let mut starts = Vec::new();
    for sorter in sorters {
        let mut board = Board::default();
        let mut exits = Map::new();
        sorter.place(&mut board, P::default(), N, &mut exits)?;
        let mut votes = BTreeMap::<i32, usize>::new();
        for (item, p) in &exits {
            if let Some(x) = anchors.get(item) {
                *votes.entry(*x - p.0).or_default() += 1;
            }
        }
        let delta = votes
            .into_iter()
            .min_by_key(|(x, n)| (std::cmp::Reverse(*n), x.abs()))
            .map_or(0, |(x, _)| x);
        starts.push(delta);
        for (item, p) in exits {
            anchors.entry(item).or_insert(p.0 + delta);
        }
    }
    let origin = turns
        .iter()
        .zip(&starts)
        .map(|(a, b)| a - b)
        .max()
        .unwrap_or(0);
    for x in &mut starts {
        *x += origin;
    }
    Ok(starts)
}

fn eligible(b: &Board, item: &str, points: &[P], span: i32) -> bool {
    let Some(first) = points.first() else {
        return false;
    };
    let mut arrivals = 0.;
    for &p in points {
        let Some(e) = b.get(p) else { return false };
        if p.0 != first.0 || e.d != N || !e.attrs["type"].is_null() {
            return false;
        }
        let tap = e.recovery.as_deref();
        if let Some(Role::Tap {
            item: k,
            hands: 1..,
            capture_s,
            ..
        }) = tap
        {
            if k != item {
                return false;
            }
            arrivals += capture_s;
        } else if points.last() == Some(&p) {
            // A filter feeds the first surface tile directly. A tunnel
            // outlet at any other row would discard its incoming face.
            let filter = b.get(p + P(-1, 2)).and_then(|q| q.recovery.as_deref());
            let Some(Role::Tap {
                item: k,
                kind: "filter",
                arrivals_s,
                ..
            }) = filter
            else {
                return false;
            };
            if k != item || b.get(p.step(S, 1)).is_none_or(|t| t.d != N) {
                return false;
            }
            arrivals += arrivals_s;
        } else {
            return false;
        }
    }
    // The local arms can all drop on the same lane.
    if arrivals > crate::salvage::production::lane_rate() + EPS {
        return false;
    }
    points.windows(2).all(|pair| {
        let [a, z] = [pair[0], pair[1]];
        z.1 >= a.1 + span + 1
            && (a.1 + span..z.1).all(|y| {
                let p = P(a.0, y);
                b.get(p).is_none() && !b.reserved.contains(&p)
            })
    })
}

/// A side feed into an underground mouth can lose one incoming lane.
/// Turn after the filter and join the surface tile beyond the tunnel.
/// The two unused tiles behind the merger must stay clear of spill.
fn priority_column(b: &mut Board, item: &str, pins: &[P]) -> Answer<Option<P>> {
    let Some(&first) = pins.first() else {
        return Ok(None);
    };
    let free = |p| b.get(p).is_none() && !b.reserved.contains(&p);
    let trunk = |p: P| p.step(E, 1).step(N, 1);
    let mut sum = 0.;
    for &p in pins {
        let Some(e) = b.get(p) else { return Ok(None) };
        let selector = b.get(p + P(-2, 2)).and_then(|s| s.recovery.as_deref());
        let Some(Role::Tap {
            item: name,
            kind: "priority",
            arrivals_s,
            ..
        }) = selector
        else {
            return Ok(None);
        };
        if name != item || p.0 != first.0 || e.d != N || !free(p.step(N, 1)) || !free(trunk(p)) {
            return Ok(None);
        }
        sum += arrivals_s;
    }
    if sum > crate::salvage::production::lane_rate() + EPS || !free(trunk(first).step(N, 1)) {
        return Ok(None);
    }
    for pair in pins.windows(2) {
        let a = trunk(pair[0]);
        let z = trunk(pair[1]);
        if z.1 - a.1 < 5
            || !free(a.step(S, 1))
            || !free(a.step(S, 2))
            || !(a.1 + 4..z.1).all(|y| free(P(a.0, y)))
        {
            return Ok(None);
        }
    }
    for (i, &pin) in pins.iter().enumerate() {
        let p = trunk(pin);
        let turn = pin.step(N, 1);
        b.belt(turn, E)?;
        b.tag(turn, item);
        b.belt(p, N)?;
        b.tag(p, item);
        if let Some(&next) = pins.get(i + 1) {
            let exit = p.step(S, 1);
            let mouth = p.step(S, 4);
            b.underground(mouth, exit, N, 1)?;
            b.tag(mouth, item);
            b.tag(exit, item);
            for y in mouth.1 + 1..trunk(next).1 {
                let q = P(p.0, y);
                b.belt(q, N)?;
                b.tag(q, item);
            }
        }
    }
    Ok(Some(trunk(first)))
}

pub(super) fn collect(rack: &mut Rack) -> Answer<()> {
    let b = &mut rack.board;
    for (item, pins) in &mut rack.ports {
        if pins.len() < 2 {
            continue;
        }
        if let Some(out) = priority_column(b, item, pins)? {
            *pins = vec![out];
            continue;
        }
        let span = if rack.bypass.is_empty() { 3 } else { 4 };
        if !eligible(b, item, pins, span) {
            continue;
        }
        let transfer = pins
            .windows(2)
            .map(|w| (w[0], w[1], b.get(w[0]).and_then(|e| e.recovery.clone())))
            .collect::<Vec<_>>();
        let removed = transfer.iter().map(|v| v.0).collect::<BTreeSet<_>>();
        b.remove_unwired(&removed);
        for (exit, from, tap) in transfer {
            let mouth = exit.step(S, span);
            b.underground(mouth, exit, N, 1)?;
            b.tag(mouth, item);
            b.tag(exit, item);
            b.entities[b.occ[&exit]].recovery = tap;
            for y in mouth.1 + 1..from.1 {
                let tile = P(exit.0, y);
                b.belt(tile, N)?;
                b.tag(tile, item);
            }
        }
        pins.truncate(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::salvage::sorting::Mode;

    fn banks() -> Answer<Rack> {
        let mut a = Sorter::default();
        let mut b = Sorter::default();
        a.add(Mode::Parallel, "steel-plate", 1., 1., true);
        for sorter in [&mut a, &mut b] {
            sorter.add(Mode::Parallel, "ice", 2., 0.05, false);
            sorter.add(Mode::Parallel, "stone", 2., 0.05, false);
        }
        let rows = [&a, &b, &a];
        let offsets = align(&rows, &[0, 1, 0])?;
        assert_eq!(offsets, [0, 2, 0]);
        let mut rack = Rack::default();
        for (i, (sorter, x)) in rows.iter().zip(offsets).enumerate() {
            let mut exits = Map::new();
            sorter.place(&mut rack.board, P(x, 6 * i as i32 + 2), N, &mut exits)?;
            for (name, pin) in exits {
                rack.ports.entry(name).or_default().push(pin);
            }
        }
        Ok(rack)
    }

    #[test]
    fn matching_taps_share_a_column_without_merging_priority_filters() -> Answer<()> {
        let mut rack = banks()?;
        collect(&mut rack)?;
        assert_eq!(rack.ports["steel-plate"].len(), 2);
        assert_eq!(rack.board.tunnels.len(), 4);
        for name in ["ice", "stone"] {
            assert_eq!(rack.ports[name].len(), 1);
            let top = rack.ports[name][0];
            for i in [0, 6] {
                let p = top.step(S, i);
                let exit = rack.board.get(p).unwrap();
                assert_eq!(exit.attrs["type"], "output");
                assert!(exit.recovery.is_some());
                assert_eq!(rack.board.get(p.step(S, 3)).unwrap().attrs["type"], "input");
            }
        }
        rack.board.check_belt_spans()
    }

    #[test]
    fn only_the_first_tile_of_a_collector_accepts_a_filter() -> Answer<()> {
        let mut head = Sorter::default();
        head.add(Mode::Parallel, "stone", 1., 0.8, true);
        let mut mid = Sorter::default();
        mid.add(Mode::Parallel, "stone", 2., 0.05, false);
        for origin in 0..3 {
            let mut rack = Rack::default();
            for i in 0..3 {
                let mut exits = Map::new();
                let row = if i == origin { &head } else { &mid };
                row.place(
                    &mut rack.board,
                    P(i32::from(i != origin), i * 6 + 2),
                    N,
                    &mut exits,
                )?;
                rack.ports
                    .entry("stone".into())
                    .or_default()
                    .push(exits["stone"]);
            }
            collect(&mut rack)?;
            if origin == 2 {
                assert_eq!(rack.ports["stone"].len(), 1);
                assert_eq!(rack.board.tunnels.len(), 2);
                assert_eq!(rack.board.get(P(1, 12)).unwrap().d, N);
                rack.board.check_belt_spans()?;
            } else {
                assert_eq!(rack.ports["stone"].len(), 3);
                assert!(rack.board.tunnels.is_empty());
            }
        }
        Ok(())
    }

    fn priority(rate: f64) -> Answer<Rack> {
        let mut rack = Rack::default();
        let mut sorter = Sorter::default();
        sorter.add(Mode::Filters, "stone", rate, rate / 2., false);
        for row in [3, 9, 15] {
            let mut exits = Map::new();
            sorter.place(&mut rack.board, P(0, row), N, &mut exits)?;
            rack.ports
                .entry("stone".into())
                .or_default()
                .push(exits["stone"]);
        }
        Ok(rack)
    }

    #[test]
    fn selectors_feed_a_surface_merge_after_each_tunnel() -> Answer<()> {
        let mut rack = priority(0.3)?;
        let pins = rack.ports["stone"].clone();
        collect(&mut rack)?;
        assert_eq!(rack.ports["stone"], [pins[0] + P(1, -1)]);
        assert_eq!(rack.board.tunnels.len(), 2);
        for pin in pins {
            let corner = pin.step(N, 1);
            assert_eq!(rack.board.get(corner).unwrap().d, E);
            let receive = rack.board.get(corner.step(E, 1)).unwrap();
            assert_eq!(receive.d, N);
            assert!(receive.attrs["type"].is_null());
        }
        rack.board.check_belt_spans()
    }

    #[test]
    fn a_shared_selector_cannot_overbook_one_lane() -> Answer<()> {
        let mut rack = priority(crate::salvage::production::lane_rate() * 0.4)?;
        collect(&mut rack)?;
        assert_eq!(rack.ports["stone"].len(), 3);
        assert!(rack.board.tunnels.is_empty());
        Ok(())
    }

    #[test]
    fn a_blocked_column_keeps_independent_outlets() -> Answer<()> {
        let mut rack = banks()?;
        let p = rack.ports["ice"][0].step(S, 4);
        rack.board.reserved.insert(p);
        collect(&mut rack)?;
        assert_eq!(rack.ports["ice"].len(), 3);
        assert_eq!(rack.ports["stone"].len(), 1);
        assert!(rack.board.get(p).is_none());
        Ok(())
    }
}
