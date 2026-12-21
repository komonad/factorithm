//! Open a crossing in a long fixed belt when the primary tier cannot
//! span the full equipment strip. An unused crossing is expanded back
//! onto the surface after detailed routing.
use super::{Board, Link, P};
use crate::board::{BeltTier, Tunnel, N, S};
use serde_json::json;
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
struct Window {
    x: i32,
    top: i32,
    bottom: i32,
    cuts: [Option<P>; 2],
}

pub(super) fn open(b: &mut Board, size: P, links: &[Link]) -> usize {
    let reach = crate::inserters::tiers().primary().reach();
    if reach < 4 || size.0 < 10 || size.1 < reach + 2 || links.is_empty() {
        return 0;
    }
    let mut fixed = b.reserved.clone();
    for l in links {
        fixed.extend([l.from.p, l.to.p, l.from.next(), l.to.before()]);
    }
    for e in &b.entities {
        if e.name.ends_with("inserter") {
            let r = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            fixed.extend([e.pos.step(e.d, r), e.pos.step(e.d, -r)]);
        }
    }
    for &[a, _, z, _] in &b.wires {
        fixed.extend([b.entities[a - 1].pos, b.entities[z - 1].pos]);
    }
    for t in &b.tails {
        fixed.insert(t.drop);
    }
    let free = |p: P| p.inside(size) && b.get(p).is_none() && !fixed.contains(&p);
    let can_lift = |p: P| {
        let Some(e) = b.get(p) else { return false };
        if fixed.contains(&p) || e.d % 2 == 0 || !e.name.ends_with("transport-belt") {
            return false;
        }
        for i in -1..=1 {
            let q = p.step(e.d, i);
            if !b.get(q).is_some_and(|v| {
                v.d == e.d
                    && v.name == e.name
                    && v.attrs.get("control_behavior").is_none()
                    && v.cargo == e.cargo
            }) {
                return false;
            }
            if [N, S].into_iter().any(|d| {
                b.get(q.step(d, -1)).is_some_and(|s| {
                    s.d == d
                        && s.attrs["type"] != "input"
                        && (s.name.ends_with("belt") || s.name.ends_with("splitter"))
                })
            }) {
                return false;
            }
        }
        if [-1, 1].into_iter().any(|n| {
            fixed.contains(&p.step(e.d, n))
                && links
                    .iter()
                    .any(|l| l.from.p == p.step(e.d, n) || l.to.p == p.step(e.d, n))
        }) {
            return false;
        }
        (-5..=5).all(|i| {
            b.get(p.step(e.d, i))
                .is_some_and(|v| v.name == e.name && v.d == e.d)
        })
    };
    let mut windows = Vec::new();
    for x in 2..size.0 - 2 {
        for y in 1..size.1 - reach - 1 {
            let top = P(x, y);
            let bottom = P(x, y + reach);
            if !free(top.step(N, 1)) || !free(bottom.step(S, 1)) || free(top) && free(bottom) {
                continue;
            }
            if !free(top) && !can_lift(top) || !free(bottom) && !can_lift(bottom) {
                continue;
            }
            if !(1..reach).any(|j| b.get(top.step(S, j)).is_some_and(|e| !e.recipe.is_empty())) {
                continue;
            }
            windows.push(Window {
                x,
                top: y,
                bottom: y + reach,
                cuts: [
                    (!free(top)).then_some(top),
                    (!free(bottom)).then_some(bottom),
                ],
            });
        }
    }
    if windows.is_empty() {
        return 0;
    }
    let mut busy = BTreeSet::new();
    let mut cuts = BTreeSet::new();
    let mut demands = links.iter().collect::<Vec<_>>();
    demands.sort_by_key(|l| l.from.p.0.abs_diff(l.to.p.0));
    for l in demands {
        let a = l.from.p;
        let z = l.to.p;
        if a.1.abs_diff(z.1) <= reach as u32 {
            continue;
        }
        let mut options = Vec::new();
        for win in &windows {
            if win.top <= a.1.min(z.1) || win.bottom >= a.1.max(z.1) {
                continue;
            }
            let x = win.x;
            let miss = (a.0.min(z.0) - x).max(x - a.0.max(z.0)).max(0);
            if miss > 6 || (win.top..=win.bottom).any(|y| busy.contains(&P(x, y))) {
                continue;
            }
            options.push(win);
        }
        let mut last = -20;
        options.sort_by_key(|w| w.top);
        let mut start = 0;
        while start < options.len() {
            let y = options[start].top;
            let end = options.partition_point(|w| w.top <= y + reach);
            let best = options[start..end]
                .iter()
                .min_by_key(|win| {
                    let x = win.x;
                    (
                        win.cuts.iter().flatten().count(),
                        (a.0.min(z.0) - x).max(x - a.0.max(z.0)).max(0),
                        (a.0 + z.0 - 2 * x).abs(),
                        x,
                    )
                })
                .unwrap();
            if best.top > last {
                cuts.extend(best.cuts.iter().flatten().copied());
                for dx in -3..=3 {
                    for y in best.top..=best.bottom {
                        busy.insert(P(best.x + dx, y));
                    }
                }
                last = best.bottom;
            }
            start = end;
        }
    }
    for &p in &cuts {
        let e = b.get(p).unwrap();
        let d = e.d;
        let tier = BeltTier::by_name(&e.name).unwrap();
        let (a, z) = (p.step(d, -1), p.step(d, 1));
        for (q, role) in [(a, "input"), (z, "output")] {
            let end = &mut b.entities[b.occ[&q]];
            end.name = tier.underground.into();
            end.attrs["type"] = json!(role);
        }
        b.tunnels.push(Tunnel {
            a,
            b: z,
            d,
            layer: tier.layer,
        });
    }
    b.remove_unwired(&cuts);
    cuts.len()
}
