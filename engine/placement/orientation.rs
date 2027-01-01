//! Optimize the two faces of each assembly row independently. A reflected
//! face must preserve the packed core and leave its reserved tiles clear.

use super::{ports::estimate, strips::core, topology::Origin, Answer, Graph, Pin, Topology, P};
use crate::board::E;
use crate::synthesis::Block;
use serde_json::json;
pub(super) mod lanes;
pub(super) mod rails;
pub(crate) use rails::{exchange,retarget};

pub(crate) fn reflect(block: &Block, top: bool, bottom: bool) -> Option<(Block, i32)> {
    let c = &block.cell;
    let first = c.board.get(*c.services.first()?.centers.first()?)?;
    let y = first.pos.1 - first.size.1 / 2;
    let centers = block.details["centers"].as_array()?;
    let axis = (centers.first()?.as_i64()? + centers.last()?.as_i64()?) as i32
        - i32::from(first.size.0 % 2 == 0);
    let selected = |p: P| (top && p.1 < y) || (bottom && p.1 >= y + first.size.1);
    let mirror = |p: P| if selected(p) { P(axis - p.0, p.1) } else { p };
    let flip = |d: u8| (4 - d) % 4;
    let before = core(block);
    let mut copy = block.clone();
    let cell = &mut copy.cell;
    let b = &mut cell.board;
    b.occ.clear();
    for (id, e) in b.entities.iter_mut().enumerate() {
        if selected(e.pos) && (e.name.ends_with("belt") || e.name.ends_with("inserter")) {
            e.pos = mirror(e.pos);
            e.d = flip(e.d);
            // On an axial discharge the mirror bit breaks the centerline tie.
            if e.stroke().is_some_and(|s| {
                c.board.get(mirror(s.drop.tile)).is_some_and(|target| {
                    crate::board::BeltTier::by_name(&target.name).is_some()
                        && target.d % 2 == e.d % 2
                })
            }) && crate::catalog::data().inserters[&e.name].use_mirroring {
                e.set_mirror(e.attrs["mirror"] != true);
            }
        }
        for p in e.tiles() {
            if b.occ.insert(p, id).is_some() {
                return None;
            }
        }
    }
    b.reserved = b.reserved.iter().copied().map(mirror).collect();
    b.tunnel_barriers=b.tunnel_barriers.iter().map(|(&p,&mask)|(mirror(p),mask)).collect();
    if b.reserved.iter().any(|p| b.occ.contains_key(p)) {
        return None;
    }
    for t in &mut b.tunnels {
        if selected(t.a) != selected(t.b) {
            return None;
        }
        if selected(t.a) && t.layer != 3 {
            t.a = mirror(t.a);
            t.b = mirror(t.b);
            t.d = flip(t.d);
        }
    }
    for (anchors, slots) in &mut b.hands {
        for p in anchors.iter_mut().chain(slots) {
            *p = mirror(*p);
        }
    }
    for t in &mut b.tails {
        if selected(t.drop) {
            t.drop = mirror(t.drop);
            t.forward = flip(t.forward);
            t.toward = flip(t.toward);
        }
    }
    for flow in cell.inputs.iter_mut().chain(&mut cell.outputs) {
        if selected(flow.pin.p) {
            flow.pin.p = mirror(flow.pin.p);
            flow.pin.d = flip(flow.pin.d);
        }
    }
    let (lo, hi) = b.bounds();
    cell.origin = lo;
    cell.size = hi - lo;
    let after = core(&copy);
    if (before.top, before.width, before.height) != (after.top, after.width, after.height) {
        return None;
    }
    let labels = [("top", top), ("bottom", bottom)]
        .into_iter()
        .filter_map(|(k, used)| used.then_some(k))
        .collect::<Vec<_>>();
    copy.details["reversed"] = json!(labels);
    Some((copy, before.left - after.left))
}

pub(super) fn can_reflect(b: &Block, top: bool, bottom: bool) -> bool {
    let d = &b.details;
    let continuous = b.kind == "duplex" && top && !bottom
        && d["centers"].as_array().is_some_and(|centers| {
            let pitch = centers.windows(2).next().map(|p| p[1].as_i64().zip(p[0].as_i64()));
            let Some(Some((end,start))) = pitch else {return false;};
            centers.windows(2).all(|p| p[1].as_i64().zip(p[0].as_i64()).is_some_and(|(x,y)|x-y==end-start))
        });
    !((b.kind != "row" && !continuous)
        || b.quarter_turns != 0
        || d["centers"].as_array().is_none_or(|v| v.is_empty())
        || d["switch"] == true
        || (d["chain"].as_array().is_some_and(|v| !v.is_empty())
            && d["bridge"].as_i64().is_none_or(|n| n <= 0)
            && d["bridge"] != true)
        || top && b.cell.inputs.is_empty()
        || bottom
            && (b.cell.outputs.is_empty()
                || d.get("buffer").is_some()
                || d.get("opposed").is_some()))
}

pub(super) fn choose(g: &mut Graph, order: &[usize], offsets: &mut [P], width: i32) -> Answer<()> {
    let paths = Topology::new(g)?.paths;
    let mut incident = vec![Vec::new(); g.blocks.len()];
    for path in &paths {
        if let Origin::Local(a) = path.start {
            incident[a.owner].push(path);
        }
        incident[path.end.owner].push(path);
    }
    let mut alternatives = vec![Vec::new(); g.blocks.len()];
    for &i in order {
        let b = &g.blocks[i];
        for (top, bottom) in [(true, false), (false, true), (true, true)] {
            if !can_reflect(b, top, bottom) {
                continue;
            }
            if let Some(pair) = reflect(b, top, bottom) {
                alternatives[i].push(pair)
            }
        }
    }
    let mut chosen = vec![0; g.blocks.len()];
    for _ in 0..3 {
        for &id in order {
            if alternatives[id].is_empty() {
                continue;
            }
            let price = |choice: usize| {
                let resolve = |i: usize| {
                    let choice = if i == id { choice } else { chosen[i] };
                    if choice == 0 {
                        (&g.blocks[i].cell, offsets[i])
                    } else {
                        let (b, dx) = &alternatives[i][choice - 1];
                        (&b.cell, offsets[i] + P(*dx, 0))
                    }
                };
                incident[id]
                    .iter()
                    .map(|path| {
                        let z = path.end;
                        let (sink, by) = resolve(z.owner);
                        let end = sink.inputs[z.port].pin.shift(by);
                        let distance = match path.start {
                            Origin::External(_) => end.p.0,
                            Origin::Local(a) => {
                                let (source, by) = resolve(a.owner);
                                let start = source.outputs[a.port].pin.shift(by);
                                let to = if g.blocks[z.owner].kind == "goal" {
                                    Pin::new(P(width - 5, start.p.1), E)
                                } else {
                                    end
                                };
                                estimate(start, to)
                            }
                        };
                        f64::from(distance) * path.direction_weight
                    })
                    .sum::<f64>()
            };
            chosen[id] = (0..=alternatives[id].len())
                .map(|i| (i, price(i)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap()
                .0;
        }
    }
    for &id in order {
        if chosen[id] != 0 {
            let (block, dx) = alternatives[id].swap_remove(chosen[id] - 1);
            offsets[id].0 += dx;
            g.blocks[id] = block;
        }
    }
    if !crate::inserters::allowed(crate::board::STACK) {
        lanes::choose(g, &paths, order, offsets, width);
    }
    Ok(())
}
