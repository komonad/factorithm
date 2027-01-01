//! Parallel receiving faces determine the two ends of a strip.
//! Back-propagate the positions of the receiving contacts through the
//! production graph, then fit whole supply tiers between them.
use super::*;
use crate::board::{E, N, S};
use crate::solver::floor::{Floor, Move, Proposal, Shape, Unit};

struct Site<'a> {
    u: &'a Unit,
    target: P,
}

fn oriented<'a>(site: &Site<'a>, axis: usize, flip: bool) -> &'a Shape {
    let target = if (site.target.1 < 0) ^ flip { N } else { S };
    site.u
        .shapes
        .iter()
        .min_by_key(|s| {
            let outlets = s.outputs.iter().filter(|p| p.d != target).count() as i32;
            let inputs = s.inputs.iter().filter(|p| p.d != E).count() as i32;
            let cost = match axis {
                0 => s.size.0,
                1 => s.size.1,
                _ => s.size.0 + s.size.1,
            };
            (cost, 2 * outlets + inputs, s.code)
        })
        .unwrap()
}

fn arrangement(
    faces: [&Unit; 2],
    tiers: &[Vec<&Site>],
    axis: usize,
    flip: bool,
    gap: i32,
    margin: i32,
) -> Proposal {
    let mut rows = Vec::new();
    let mut span = faces[0].shapes[0].size.0.max(faces[1].shapes[0].size.0);
    for tier in tiers.iter().filter(|v| !v.is_empty()) {
        let mut row = Vec::new();
        let mut width = 0;
        let mut height = 0;
        for site in tier {
            let s = oriented(site, axis, flip);
            if !row.is_empty() {
                width += gap;
            }
            width += s.size.0;
            height = height.max(s.size.1);
            row.push((site.u.id, s));
        }
        rows.push((row, width, height));
        span = span.max(width);
    }
    let start = 1 + margin;
    let mut changes = vec![Move {
        id: faces[0].id,
        code: 0,
        at: P(start, 0),
    }];
    let mut y = faces[0].shapes[0].size.1;
    for (row, width, height) in rows {
        let n = row.len() as i32;
        let slack = span - width;
        y += gap;
        let mut x = start;
        for (i, (id, s)) in row.into_iter().enumerate() {
            let at = P(
                x + slack * (2 * i as i32 + 1) / (2 * n),
                y + (height - s.size.1) / 2,
            );
            changes.push(Move {
                id,
                code: s.code,
                at,
            });
            x += s.size.0 + gap;
        }
        y += height;
    }
    y += gap;
    changes.push(Move {
        id: faces[1].id,
        code: 0,
        at: P(start, y),
    });
    let size = P(start + span + margin + 1, y + faces[1].shapes[0].size.1);
    changes.sort_unstable();
    Proposal {
        size,
        changes,
        pads: vec![],
        cost: 0,
    }
}

pub(super) fn layouts(g: &Graph, floor: &Floor, trial: usize) -> Answer<Vec<Proposal>> {
    let face = |d: u8| {
        floor
            .units
            .iter()
            .find(|u| g.blocks[u.id].details["rail"] == d)
    };
    let faces = [
        face(N).ok_or("缺少上排外轨")?,
        face(S).ok_or("缺少下排外轨")?,
    ];
    let mut anchors = BTreeMap::new();
    // A port on a receiving face is a fixed terminal. A supplier inherits
    // the barycentre of downstream terminals reachable through its output.
    use crate::solver::floor::Target;
    let mut sites = Vec::new();
    for _ in 0..floor.units.len() {
        let mut next = Vec::new();
        for (i, u) in floor.units.iter().enumerate() {
            if faces.iter().any(|f| f.id == u.id) || anchors.contains_key(&i) {
                continue;
            }
            let mut p = P::default();
            let mut weight = 0;
            for net in floor.nets.iter().filter(|e| e.start.0 == i) {
                let Target::Peer(to) = net.to else { continue };
                let peer = &floor.units[to.0];
                let point = if let Some(n) = faces.iter().position(|f| f.id == peer.id) {
                    P(peer.shapes[0].at(to.1, P::default()).p.0, 2 * n as i32 - 1)
                } else if let Some(&point) = anchors.get(&to.0) {
                    point
                } else {
                    continue;
                };
                p = p + P(point.0 * net.weight, point.1 * net.weight);
                weight += net.weight;
            }
            if weight > 0 {
                next.push((i, P(p.0 / weight, p.1.signum())))
            }
        }
        if next.is_empty() {
            break;
        }
        anchors.extend(next);
    }
    for (i, u) in floor.units.iter().enumerate() {
        if faces.iter().any(|f| f.id == u.id) {
            continue;
        }
        let target = anchors
            .get(&i)
            .copied()
            .unwrap_or(P(faces[0].shapes[0].size.0 / 2, 0));
        sites.push(Site { u, target });
    }
    sites.sort_by_key(|s| (s.target.0, s.target.1, s.u.id));
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for layers in [1, 3, 2] {
        let mut tiers = vec![Vec::new(); layers];
        for site in &sites {
            let level = match layers {
                1 => 0,
                2 if site.target.1 == 0 => usize::from(tiers[0].len() > tiers[1].len()),
                2 => usize::from(site.target.1 > 0),
                _ => (site.target.1 + 1) as usize,
            };
            tiers[level].push(site);
        }
        for axis in 0..2 {
            for gap in 1..=4 {
                let margin = 2 + ((trial + axis + gap as usize) % 3) as i32;
                let proposal = arrangement(faces, &tiers, axis, trial % 2 == 0, gap, margin);
                if crate::fabric::check_grid(proposal.size).is_ok()
                    && seen.insert(proposal.changes.clone())
                {
                    out.push(proposal);
                }
            }
        }
    }
    Ok(out)
}
