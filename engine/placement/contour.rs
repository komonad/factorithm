//! Project a fixed strip order onto a set of integer separation constraints.
//! Each outline includes the first free tile beyond every transport terminal.

use super::anneal::Cell as Core;
use super::{Answer, Cell, Settings, Topology, P};
use crate::catalog::data;
use std::collections::{BTreeMap, BTreeSet};

mod stitch;

type Profile = BTreeMap<i32, (i32, i32)>;

fn footprint(c: &Cell) -> impl Iterator<Item = P> + '_ {
    c.board
        .occ
        .keys()
        .chain(&c.board.reserved)
        .copied()
        .chain(c.inputs.iter().map(|f| f.pin.before()))
        .chain(c.outputs.iter().map(|f| f.pin.next()))
}

/// Production slots include all occupied tiles, arm reservations and the
/// first tile at every exposed feed. Outputs and junctions are movable.
pub(super) fn margins(t: &Topology, size: P, offsets: &[P], minimum: i32) -> Vec<[i32; 4]> {
    let mut room = [size.0, size.1, size.0, size.1];
    for &id in &t.shelves {
        for p in footprint(&t.g.blocks[id].cell) {
            let P(x, y) = p + offsets[id];
            for (d, clearance) in room
                .iter_mut()
                .zip([x - 1, y, size.0 - 2 - x, size.1 - 1 - y])
            {
                *d = (*d).min(clearance.max(0));
            }
        }
    }
    let mut options = Vec::new();
    // The inlet may need both a turn and a splitter. Opposing output
    // lanes share their last tile. Widen the approach if routing fails.
    for allowance in [
        [0, 0, 1, 0],
        [2, 1, 1, 1],
        [room[0], 1, 1, 1],
        [room[0], room[1], 1, room[3]],
    ] {
        let mut cut = std::array::from_fn(|i| (room[i] - allowance[i]).max(0));
        let excess = (cut[1] + cut[3] - (size.1 - minimum)).max(0);
        let top = (excess / 2).max(excess - cut[3]).min(cut[1]);
        cut[1] -= top;
        cut[3] -= excess - top;
        if cut != [0; 4] && !options.contains(&cut) {
            options.push(cut);
        }
    }
    // A belt approach can use less space when the original beacon strips
    // remain available. Vary horizontal clearance independently of height.
    let east = (room[2] - 1).max(0);
    for west in (0..=room[0]).rev() {
        let cut = [west, 0, east, 0];
        if cut != [0; 4] && !options.contains(&cut) {
            options.push(cut);
        }
    }
    options.sort_by_key(|&[l, t, r, b]| (size.0 - l - r) * (size.1 - t - b));
    options
}

fn include(profile: &mut Profile, axis: i32, point: i32) {
    let interval = profile.entry(axis).or_insert((point, point));
    interval.0 = interval.0.min(point);
    interval.1 = interval.1.max(point);
}

#[derive(Clone, Copy)]
struct Window {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

struct Strip {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    profile: Profile,
    zones: Vec<Window>,
    rows: BTreeMap<(usize, i32), i64>,
}

impl Strip {
    fn new(c: &Cell, d: Core, x: i32, interlock: bool) -> Self {
        let mut profile = Profile::new();
        for p in footprint(c) {
            include(&mut profile, x + p.0, p.1 - d.top);
        }
        let mut rows = BTreeMap::new();
        for group in &c.services {
            for p in &group.centers {
                *rows.entry((group.step, p.1 - d.top)).or_default() += 1;
            }
        }
        let mut zones = Vec::new();
        for m in c
            .board
            .entities
            .iter()
            .filter(|e| data().machines.contains_key(&e.name))
        {
            let left = x + m.pos.0 - m.size.0 / 2;
            let top = m.pos.1 - d.top - m.size.1 / 2;
            // Integer beacon anchors cover the machine footprint expanded
            // four tiles in each direction, including both end coordinates.
            zones.push(Window {
                left: left - 4,
                right: left + m.size.0 + 3,
                top: top - 4,
                bottom: top + m.size.1 + 3,
            });
        }
        let top = if interlock {
            zones.iter().map(|v| v.top + 2).min().unwrap_or(0).max(0)
        } else {
            0
        };
        let bottom = if interlock {
            zones
                .iter()
                .map(|v| v.bottom - 2)
                .max()
                .unwrap_or(d.height - 1)
                .min(d.height - 1)
        } else {
            d.height - 1
        };
        Self {
            left: x + d.left,
            // The overlapping-column tests use inclusive tile coordinates.
            right: x + d.left + d.width - 1,
            top,
            bottom,
            profile,
            zones,
            rows,
        }
    }

    fn gap(&self, next: &Self) -> i32 {
        let reserve = if self.left <= next.right && next.left <= self.right {
            self.bottom + 4 - next.top
        } else {
            0
        };
        self.profile
            .iter()
            .filter_map(|(x, &(_, high))| next.profile.get(x).map(|&(low, _)| high + 1 - low))
            .max()
            .unwrap_or_default()
            .max(reserve)
    }
}

/// Count only intervals whose leading clearance starts at the core origin.
/// For two such cores sharing a column, gap() reserves bottom + 4 tiles
/// regardless of order. The last interval may extend three tiles past its
/// core, which the height bound subtracts once per column.
pub(super) fn column_load(c: &Cell, d: Core, interlock: bool) -> i64 {
    let pitch = if interlock {
        let strip = Strip::new(c, d, 0, true);
        if strip.top > 0 {
            return 0;
        }
        (strip.bottom + 4).max(0)
    } else {
        d.height + 3
    };
    i64::from(d.width) * i64::from(pitch)
}

pub(super) fn vertical(
    t: &Topology,
    f: &Settings,
    dims: &[Core],
    offsets: &mut [P],
    minimum: i32,
    order: &mut [usize],
) -> i32 {
    order.sort_by_key(|&id| offsets[id].1 + dims[id].top);
    let profiles = order
        .iter()
        .map(|&id| Strip::new(&t.g.blocks[id].cell, dims[id], offsets[id].0, f.interlock))
        .collect::<Vec<_>>();
    let mut top = vec![f.border; order.len()];
    let mut arcs = Vec::new();
    for j in 0..order.len() {
        let leading = profiles[j]
            .profile
            .values()
            .map(|v| v.0)
            .min()
            .unwrap_or_default();
        if f.interlock {
            top[j] = top[j].max(-leading);
        }
        for i in 0..j {
            let a = &profiles[i];
            let b = &profiles[j];
            // A non-interlocking row keeps its full pitch wherever an
            // approach tile crosses the neighboring core's outline.
            let gap = a.gap(b);
            let gap = if !f.interlock && gap > 0 {
                gap.max(dims[order[i]].height + 3)
            } else {
                gap
            };
            if gap > 0 {
                arcs.push((i, j, gap));
                top[j] = top[j].max(top[i] + gap);
            }
        }
    }
    let depth = order
        .iter()
        .enumerate()
        .map(|(j, &id)| {
            let protrudes = profiles[j]
                .profile
                .values()
                .map(|v| v.1 + 1)
                .max()
                .unwrap_or(0);
            (dims[id].height + f.border).max(if f.interlock { protrudes } else { 0 })
        })
        .collect::<Vec<_>>();
    let height = top
        .iter()
        .zip(&depth)
        .map(|(a, b)| a + b)
        .max()
        .unwrap_or_default()
        .max(minimum);
    if f.stitch && !arcs.is_empty() {
        let mut upper = depth.iter().map(|&n| height - n).collect::<Vec<_>>();
        for &(a, b, gap) in arcs.iter().rev() {
            upper[a] = upper[a].min(upper[b] - gap);
        }
        if top != upper {
            stitch::optimize(&profiles, &arcs, &mut top, &upper, f.align_rows);
        }
    }
    for (j, &id) in order.iter().enumerate() {
        offsets[id].1 = top[j] - dims[id].top;
    }
    height
}

pub(super) fn horizontal(
    t: &Topology,
    f: &Settings,
    dims: &[Core],
    offsets: &mut [P],
    width: i32,
) -> Answer<i32> {
    let mut order = t.shelves.clone();
    order.sort_by_key(|&id| offsets[id].0 + dims[id].left);
    let n = order.len();
    let mut profiles = Vec::<Profile>::new();
    let mut starts = Vec::<i32>::new();
    let mut ends = Vec::<i32>::new();
    let mut preds = vec![Vec::new(); n];
    let mut successors = vec![Vec::new(); n];
    for (j, &id) in order.iter().enumerate() {
        let c = &t.g.blocks[id].cell;
        let mut profile = Profile::new();
        let adj = c
            .board
            .terminals
            .values()
            .flatten()
            .flat_map(|p| p.neighbors());
        for p in footprint(c).chain(adj) {
            let q = p + offsets[id];
            include(&mut profile, q.1, q.0);
        }
        let left = profile.values().map(|v| v.0).min().unwrap();
        let right = profile.values().map(|v| v.1).max().unwrap();
        starts.push((f.border.max(2) - left).min(0));
        ends.push((width - 7 - right).max(0));
        for (i, prior) in profiles.iter().enumerate() {
            let gap = profile
                .iter()
                .filter_map(|(y, &(lo, _))| prior.get(y).map(|&(_, hi)| lo - hi - 1))
                .min();
            if let Some(gap) = gap {
                let shift = (gap - 1).max(0);
                preds[j].push((i, shift));
                successors[i].push((j, shift));
                starts[j] = starts[j].max(starts[i] - shift);
            }
        }
        profiles.push(profile);
    }
    let trim = starts
        .iter()
        .zip(&ends)
        .map(|(a, b)| b - a)
        .min()
        .unwrap_or(0)
        .clamp(0, f.trim);
    for i in (0..n).rev() {
        ends[i] -= trim;
        for &(j, shift) in &successors[i] {
            ends[i] = ends[i].min(ends[j] + shift);
        }
    }
    let mut moved = vec![0; n];
    for (j, &id) in order.iter().enumerate() {
        let lo = preds[j]
            .iter()
            .map(|&(i, gap)| moved[i] - gap)
            .fold(starts[j], i32::max);
        if lo > ends[j] {
            return Err("横向轮廓间距约束不相容".into());
        }
        let center = offsets[id].0 + dims[id].left + dims[id].width / 2;
        let target = -(trim as f64 * center as f64 / width as f64).round_ties_even() as i32;
        moved[j] = target.clamp(lo, ends[j]);
        offsets[id].0 += moved[j];
    }
    Ok(width - trim)
}

pub(super) fn fit(
    t: &Topology,
    f: &Settings,
    size: &mut P,
    offsets: &mut [P],
    minimum: i32,
) -> Answer<()> {
    let [west, north, east, south] = f.crop;
    *size = *size - P(west + east, north + south);
    if size.0 < 8 || size.1 < minimum {
        return Err("裁边后接口空间不足".into());
    }
    let mut occupied = BTreeMap::<P, usize>::new();
    let mut profiles = Vec::new();
    for &id in &t.shelves {
        offsets[id] = offsets[id] - P(west, north);
        let profile = footprint(&t.g.blocks[id].cell)
            .map(|p| p + offsets[id])
            .collect::<BTreeSet<_>>();
        for &p in &profile {
            *occupied.entry(p).or_default() += 1;
        }
        profiles.push((id, profile));
    }
    profiles.sort_by_key(|(_, points)| std::cmp::Reverse(points.len()));
    for (id, points) in profiles {
        let xs = points.iter().map(|p| p.0);
        let ys = points.iter().map(|p| p.1);
        let left = 1 - xs.clone().min().unwrap();
        let right = size.0 - if f.compact_sinks { 3 } else { 2 } - xs.max().unwrap();
        let top = -ys.clone().min().unwrap();
        let bottom = size.1 - 1 - ys.max().unwrap();
        if left <= 0 && right >= 0 && top <= 0 && bottom >= 0 {
            continue;
        }
        for p in &points {
            *occupied.get_mut(p).unwrap() -= 1;
        }
        let delta = (left.max(-8)..=right.min(8))
            .flat_map(|x| (top.max(-6)..=bottom.min(6)).map(move |y| P(x, y)))
            .filter(|&d| {
                points
                    .iter()
                    .all(|&p| occupied.get(&(p + d)).is_none_or(|&n| n == 0))
            })
            .min_by_key(|p| (p.0.abs() + p.1.abs(), p.1.abs(), *p))
            .ok_or_else(|| format!("单元 {id} 无法移入裁剪后的区域"))?;
        for p in points {
            *occupied.entry(p + delta).or_default() += 1;
        }
        offsets[id] = offsets[id] + delta;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touching_cores_share_a_row_until_a_terminal_crosses_the_seam() {
        let mut cell = crate::synthesis::Block::new("row", 0).cell;
        let core = Core {
            width: 3,
            height: 4,
            left: -1,
            top: 0,
        };
        for x in -1..2 {
            cell.board.reserved.insert(P(x, 1));
        }
        let left = Strip::new(&cell, core, 0, true);
        let right = Strip::new(&cell, core, 3, true);
        assert_eq!(left.gap(&right), 0);
        assert_eq!(right.gap(&left), 0);
        let crossing = Strip::new(&cell, core, 2, true);
        assert!(left.gap(&crossing) > 0);
        cell.board.reserved.insert(P(-2, 1));
        let extended = Strip::new(&cell, core, 3, true);
        assert!(left.gap(&extended) > 0);
    }
}
