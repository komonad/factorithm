//! A tall production block consumes the same horizontal interval in each
//! band it crosses. Other blocks can move within the remaining intervals.

use super::anneal::{Band, Cell as Core};
use super::{contour, estimate, Answer, Job, Plan, Settings, Topology, P};
use crate::catalog::data;
use crate::fabric::{check_grid, GRID_TILES};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

mod partition;

const DRAFT_TILES: i64 = 2 * GRID_TILES;

/// Prune only this band assignment. Other assignments can have a different
/// width, a different inlet count, or an interlocking vertical profile.
fn check_draft(
    P(w, h): P,
    minimum: i32,
    f: &Settings,
    column_loads: impl Iterator<Item = i64>,
) -> Answer<()> {
    let area = i64::from(w) * i64::from(h);
    if area > DRAFT_TILES {
        return Err(format!(
            "本轮分带预排 {w}×{h}（{area} 格），超过预排预算 {DRAFT_TILES} 格。压缩后单区布线预算为 {GRID_TILES} 格。"
        ));
    }
    if area <= GRID_TILES {
        return Ok(());
    }
    let [west, north, east, south] = f.crop;
    let width = (w - f.trim - west - east).max(0);
    let depth = if !f.stitch && !f.squeeze {
        i64::from(h)
    } else {
        // Vertical separation uses the full pre-trim width.
        let tiled: i64 = column_loads.sum();
        (tiled + i64::from(w) - 1) / i64::from(w) - 3 + 2 * i64::from(f.border)
    };
    let height = (depth - i64::from(north + south)).max(i64::from(minimum));
    let bound = i64::from(width) * height;
    if bound > GRID_TILES {
        return Err(format!(
            "本轮分带预排 {w}×{h}，按当前分带和裁边压缩后至少 {width}×{height}（{bound} 格），超过单区布线预算 {GRID_TILES} 格。"
        ));
    }
    Ok(())
}

#[derive(Clone)]
struct Tall {
    id: usize,
    side: usize,
    row: usize,
    span: usize,
    offset: i32,
}

pub(super) fn core(block: &crate::synthesis::Block) -> Core {
    let c = &block.cell;
    let mut top = c.origin.1;
    if block.kind == "row" && block.quarter_turns == 0 {
        if let Some(m) = c
            .services
            .first()
            .and_then(|s| s.centers.first())
            .and_then(|p| c.board.get(*p))
            .or_else(|| {
                c.board
                    .entities
                    .iter()
                    .find(|e| data().machines.contains_key(&e.name))
            })
        {
            // A leading elbow can protrude into the tower band.
            top = (m.pos.1 - m.size.1 / 2 - 2).clamp(top, top + 1);
        }
    }
    Core {
        left: c.origin.0,
        top,
        width: c.size.0,
        height: c.size.1 + c.origin.1 - top,
    }
}

fn balance(
    bands: &mut [Vec<usize>],
    fill: &mut [i32],
    levels: &[i32],
    weights: &[i32],
    dims: &[Core],
    align: bool,
) {
    for _ in 0..8 {
        let Some(j) = (0..bands.len()).min_by_key(|&i| -fill[i]) else {
            break;
        };
        let mut best = None;
        for (ia, &a) in bands[j].iter().enumerate() {
            for k in 0..bands.len() {
                if fill[k] >= fill[j] - 1 || align && dims[a].height > levels[k] {
                    continue;
                }
                for ib in 0..=bands[k].len() {
                    let b = ib.checked_sub(1).map(|u| &bands[k][u]);
                    if align && b.is_some_and(|&u| dims[u].height > levels[j]) {
                        continue;
                    }
                    let delta = weights[a] - b.map_or(0, |&u| weights[u]);
                    if delta <= 0 || fill[k] + delta >= fill[j] {
                        continue;
                    }
                    let loss = (fill[j] - fill[k] - 2 * delta).abs()
                        + 4 * j.abs_diff(k) as i32
                        + 3 * (dims[a].height - levels[k]).max(0);
                    let key = (loss, ia, k, ib, delta);
                    best =
                        Some(best.map_or(key, |old: (i32, usize, usize, usize, i32)| old.min(key)));
                }
            }
        }
        let Some((_, a, k, b, delta)) = best else {
            break;
        };
        let item = bands[j].remove(a);
        if b != 0 {
            let other = bands[k].remove(b - 1);
            bands[j].push(other);
        }
        bands[k].push(item);
        fill[j] -= delta;
        fill[k] += delta;
    }
}

struct Cut {
    shift: i32,
    extra: i32,
    tails: BTreeMap<usize, BTreeSet<usize>>,
}

fn split(
    bands: &[Vec<usize>],
    weights: &[i32],
    ends: &[Vec<i32>; 2],
    longest: i32,
    inset: f64,
) -> Cut {
    let mut result = Cut {
        shift: 0,
        extra: 0,
        tails: BTreeMap::new(),
    };
    if inset <= 0. || ends[1].iter().all(|&n| n == 0) {
        return result;
    }
    // Store one back-pointer per attainable width to recover the cells moving
    // across the common cut without copying a subset at every transition.
    let mut opts = Vec::new();
    let mut bound = longest;
    for (j, band) in bands.iter().enumerate() {
        if ends[1][j] == 0 {
            continue;
        }
        let available = longest - ends[0][j] - ends[1][j];
        bound = bound.min(available);
        let mut states = BTreeMap::from([(0, 0usize)]);
        for &i in band.iter().rev() {
            for s in states.keys().copied().collect::<Vec<_>>() {
                states.entry(s + weights[i]).or_insert(i);
            }
        }
        let slack = available - *states.last_key_value().unwrap().0;
        opts.push((j, states, slack));
    }
    let mut best = f64::INFINITY;
    for shift in 12..bound - 6 {
        let mut extra = 0;
        for (_, states, slack) in &opts {
            let (&width, _) = states.range(..=shift).next_back().unwrap();
            extra = extra.max(shift - width - *slack);
        }
        let loss = (shift as f64 - inset * longest as f64).abs() + 9. * extra as f64;
        if loss < best {
            best = loss;
            result.shift = shift;
            result.extra = extra;
        }
    }
    if result.shift > 0 {
        for (j, states, _) in &opts {
            let mut width = *states.range(..=result.shift).next_back().unwrap().0;
            let set = result.tails.entry(*j).or_default();
            while width > 0 {
                let id = states[&width];
                set.insert(id);
                width -= weights[id];
            }
        }
    }
    result
}

pub(super) fn arrange(job: &Job, plan: &Plan, t: &Topology, f: &Settings) -> Answer<(P, Vec<P>)> {
    let (size, offsets, _, minimum) = initial(job, plan, t, f, None)?;
    finish(t, f, size, offsets, minimum)
}

pub(super) fn initial(
    job: &Job,
    plan: &Plan,
    t: &Topology,
    f: &Settings,
    turns: Option<&mut Vec<(usize, u8)>>,
) -> Answer<(P, Vec<P>, Vec<usize>, i32)> {
    let g = t.g;
    let n = g.blocks.len();
    let dims = g.blocks.iter().map(core).collect::<Vec<_>>();
    let weights = dims.iter().map(|d| d.width + f.gap).collect::<Vec<_>>();
    let mut pitches = t
        .shelves
        .iter()
        .map(|&i| dims[i].height + 3)
        .collect::<Vec<_>>();
    pitches.sort_unstable();
    let pitch = pitches[pitches.len() / 2];
    let mut span = vec![1usize; n];
    let mut length = 0i64;
    for &id in &t.shelves {
        let h = dims[id].height;
        span[id] = if f.contour && !job.beacons && !crate::inserters::allowed(crate::board::STACK) {
            ((h + f.aisle) as usize)
                .div_ceil((14 + f.aisle) as usize)
                .max(1)
        } else if f.contour {
            ((h + 3) as f64 / pitch as f64).round_ties_even().max(1.) as usize
        } else if h > 11 {
            ((h + f.aisle + 7 + f.aisle) / (8 + f.aisle)) as usize
        } else {
            1
        };
        length += weights[id] as i64 * span[id] as i64;
    }
    if length > DRAFT_TILES {
        return Err(format!(
            "本轮生产单元分带总长 {length} 格，超过预排预算 {DRAFT_TILES} 格。"
        ));
    }
    let aligned = crate::power::strict(job);
    // Equal-height bands must accommodate the tallest per-band share of a core.
    let pitch = if aligned {
        t.shelves
            .iter()
            .map(|&i| {
                let bands = span[i] as i32;
                (dims[i].height + f.aisle + bands - 1) / bands
            })
            .max()
            .unwrap()
            .max(7 + f.aisle)
    } else {
        7 + f.aisle
    };
    let mut rows = f.rows;
    if rows == 0 {
        rows = if !f.supplies.lateral && f.supplies.size.0 > 0 {
            let base = f.supplies.size;
            (1..=t.shelves.len())
                .min_by_key(|&n| {
                    let width =
                        (length + n as i64 - 1) / (n as i64) + i64::from(2 * f.border + 6 - f.gap);
                    let width = width.max(i64::from(base.0));
                    let height = i64::from(base.1) + n as i64 * i64::from(pitch);
                    (width.max(height) * height, width * height)
                })
                .unwrap_or(1)
        } else {
            (length as f64 / (f.aspect * pitch as f64))
                .sqrt()
                .round_ties_even() as usize
        };
        if let Some(h) = job.max_interface {
            rows = rows.min(((h - 2 * f.border + f.aisle) / pitch).max(1) as usize);
        }
        if let Some(w) = job.max_depth {
            let width = (w - 2 * f.border - 6 + f.gap).max(1) as usize;
            rows = rows.max((length as usize).div_ceil(width));
        }
    }
    if aligned {
        if let Some(h) = job.max_interface {
            rows = rows.min(((h - 2 * f.border + f.aisle) / pitch).max(1) as usize);
        }
    }
    rows = rows.min(t.shelves.len()).max(*span.iter().max().unwrap());
    if rows as i64 * i64::from(pitch) > DRAFT_TILES {
        return Err(format!(
            "本轮预排 {rows} 行，行距 {pitch} 格，超过预排预算 {DRAFT_TILES} 格。"
        ));
    }
    let inlet_height = if f.supplies.ports.is_empty() {
        g.external.len() as i32
    } else {
        0
    } + 2 * plan.inputs_s.keys().filter(|k| data().is_fluid(k)).count() as i32
        + 1;
    let min_height = inlet_height.max(t.goals.len() as i32 * 4 + 4).max(5);
    if job.floor.contains_key("packing") || super::setting(job, "sequence_pair", false)? {
        if let Some(floor) = super::pair::place(job, plan, t, f, &dims, min_height, turns) {
            return Ok(floor);
        }
    }
    let pitch = t
        .shelves
        .iter()
        .map(|&i| g.blocks[i].cell.size.1)
        .max()
        .unwrap()
        + f.aisle;
    let natural_length: i64 = t.shelves.iter().map(|&i| i64::from(weights[i])).sum();
    let rank_rows = if !f.supplies.lateral && f.supplies.size.0 > 0 {
        rows
    } else if f.rows > 0 {
        f.rows.min(t.shelves.len())
    } else {
        (natural_length as f64 / (f.aspect * f64::from(pitch)))
            .sqrt()
            .round_ties_even()
            .clamp(1., t.shelves.len() as f64) as usize
    };
    let ideal_height = (rank_rows as i32 * pitch - f.aisle + 2 * f.border).max(min_height);
    let distance = t.distances(pitch as f64, ideal_height as f64);
    let jitter = super::jitter::by_shelf(f.seed, n, &t.shelves);
    let mut ends = [vec![0; rows], vec![0; rows]];
    let mut fill = vec![0; rows];
    let mut levels = vec![0; rows];
    let mut bands = vec![Vec::new(); rows];
    let (mut small, mut large): (Vec<_>, Vec<_>) =
        t.shelves.iter().copied().partition(|&i| span[i] == 1);
    let mut tall = Vec::new();
    large.sort_by_key(|&i| Reverse(weights[i]));
    for id in large {
        let demand = t.demand[id];
        let side = if g.blocks[id].details["process_rows"].is_number() {
            0
        } else if f.regional {
            usize::from(demand.intake <= demand.exit)
        } else {
            usize::from(demand.exit > 0. || demand.intake == 0.)
        };
        let count = span[id];
        let best = (0..=rows - count)
            .map(|j| {
                let offset = *ends[side][j..j + count].iter().max().unwrap();
                let cost = (j..j + count)
                    .map(|k| fill[k] + offset - ends[side][k])
                    .max()
                    .unwrap();
                let price = cost as f64
                    + 5. * (j as f64 + count as f64 / 2. - rows as f64 * distance[id].y).abs();
                (price, j, offset)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap();
        let (_, row, offset) = best;
        for k in row..row + count {
            fill[k] += offset + weights[id] - ends[side][k];
            ends[side][k] = offset + weights[id];
            levels[k] = levels[k].max(7);
        }
        tall.push(Tall {
            id,
            side,
            row,
            span: count,
            offset,
        });
    }
    if f.supply_order && !f.regional && tall.len() > 1 {
        let mut sorted = tall.clone();
        sorted.sort_by(|a, b| {
            let rank = |p: &Tall| {
                if p.side == 0 {
                    -t.demand[p.id].raw_rate
                } else {
                    t.demand[p.id].raw_rate
                }
            };
            rank(a).total_cmp(&rank(b))
        });
        let mut claims = [vec![0; rows], vec![0; rows]];
        for p in &mut sorted {
            let occupied = &mut claims[p.side][p.row..p.row + p.span];
            p.offset = *occupied.iter().max().unwrap();
            occupied.fill(p.offset + weights[p.id]);
        }
        let lengths = (0..rows)
            .map(|i| claims[0][i] + claims[1][i])
            .collect::<Vec<_>>();
        if lengths.iter().max() <= fill.iter().max() {
            tall = sorted;
            ends = claims;
            fill = lengths;
        }
    }
    let target = length as f64 / rows as f64;
    small.sort_by(|&i, &j| {
        let first = |id: usize| (if f.align { -dims[id].height } else { 0 }, -weights[id]);
        first(i)
            .cmp(&first(j))
            .then_with(|| distance[i].depth.total_cmp(&distance[j].depth))
            .then_with(|| jitter[i].total_cmp(&jitter[j]))
    });
    for id in small {
        let h = dims[id].height;
        let y = if g.blocks[id].kind == "fluid" {
            0.6
        } else {
            distance[id].y
        };
        let desired = rows as f64 * y - 0.5 + jitter[id];
        let score = |j: usize| {
            let overflow = ((fill[j] + weights[id]) as f64 - target).max(0.);
            let off = (j as f64 - desired).abs();
            if f.align {
                let mismatch = if bands[j].is_empty() {
                    1.
                } else if levels[j] == h {
                    0.
                } else {
                    2.
                };
                overflow * 16. + fill[j] as f64 * 0.11 + off * 1.8 + 45. * mismatch
            } else {
                let rise = if bands[j].is_empty() {
                    0
                } else {
                    (h - levels[j]).max(0)
                };
                overflow * 7. + fill[j] as f64 * 0.45 + off * 8. + rise as f64 * 6.
            }
        };
        let j = (0..rows)
            .min_by(|&a, &b| score(a).total_cmp(&score(b)))
            .unwrap();
        fill[j] += weights[id];
        levels[j] = levels[j].max(h);
        bands[j].push(id);
    }
    balance(&mut bands, &mut fill, &levels, &weights, &dims, f.align);
    if f.flow_rows {
        partition::align(t,f,&dims,&weights,&mut fill,&mut bands);
    }
    for (j, band) in bands.iter_mut().enumerate() {
        levels[j] = band.iter().map(|&i| dims[i].height).max().unwrap_or(7);
        let rank = |i: usize| {
            if g.blocks[i].kind == "fluid" {
                if !job.beacons && !crate::inserters::allowed(crate::board::STACK) {
                    100.
                } else {
                    -100.
                }
            } else {
                -distance[i].depth
            }
        };
        band.sort_by(|&a, &b| rank(a).total_cmp(&rank(b)));
    }
    for p in &tall {
        let slices = &mut levels[p.row..p.row + p.span];
        let short = dims[p.id].height - slices.iter().sum::<i32>() - f.aisle * (p.span as i32 - 1);
        for k in 0..short {
            slices[k as usize % p.span] += 1;
        }
    }
    if aligned {
        // A common strip pitch leaves the same clearance band at each lattice phase.
        let height = *levels.iter().max().unwrap();
        levels.fill(height);
    }
    // The incoming floor already pays for its full width. Let shorter
    // strips use that same interval for shared beacons and live outlets.
    let mut longest = *fill.iter().max().unwrap();
    if f.span_supply && !f.supplies.lateral && f.supplies.size.0>0 {
        longest=longest.max(f.supplies.size.0+3-8-2*f.border+f.gap);
    }
    let cut = split(&bands, &weights, &ends, longest, f.inset);
    let longest = longest + cut.extra;
    let width = longest - f.gap + 2 * f.border + 8;
    let height =
        (levels.iter().sum::<i32>() + f.aisle * (rows as i32 - 1) + 2 * f.border).max(min_height);
    check_draft(
        P(width, height),
        min_height,
        f,
        t.shelves
            .iter()
            .map(|&id| contour::column_load(&g.blocks[id].cell, dims[id], f.interlock)),
    )?;
    let mut offsets = vec![P::default(); n];
    let mut order = Vec::with_capacity(t.shelves.len());
    for p in tall {
        order.push(p.id);
        let d = dims[p.id];
        let x = if p.side == 1 {
            width - f.border - 6 - d.width - p.offset - cut.shift
        } else {
            f.border + 2 + p.offset
        };
        let base = f.border + levels[..p.row].iter().sum::<i32>() + p.row as i32 * f.aisle;
        let height =
            levels[p.row..p.row + p.span].iter().sum::<i32>() + f.aisle * (p.span as i32 - 1);
        offsets[p.id] = P(x - d.left, base + (height - d.height) / 2 - d.top);
    }
    let mut y = f.border;
    let mut strips = Vec::new();
    let mut members = Vec::new();
    for (j, band) in bands.into_iter().enumerate() {
        let x = f.border + 2 + ends[0][j];
        let room = longest - ends[0][j] - ends[1][j];
        let mut add = |x, width, band| {
            strips.push(Band {
                x,
                y,
                width,
                height: levels[j],
            });
            members.push(band);
        };
        if let Some(set) = cut.tails.get(&j) {
            let (before, after) = band.into_iter().partition(|i| !set.contains(i));
            add(x, room - cut.shift, before);
            add(f.border + 2 + longest - cut.shift, cut.shift, after);
        } else {
            add(x, room, band);
        }
        y += levels[j] + f.aisle;
    }
    let mut size = P(width, height);
    if f.anneal > 0 && members.iter().map(Vec::len).sum::<usize>() > 1 {
        let geometry = estimate::Geometry {
            dims: &dims,
            strips: &strips,
            offsets: &offsets,
            size,
        };
        members = estimate::improve(t, plan, f, geometry, members);
    }
    // Intermediate suppliers without a product goal can otherwise be
    // placed beyond all their consumers on the far side of the floor.
    if f.supplies.lateral && f.supply_order {
        let mut upstream = vec![false; n];
        for source in &g.supply {
            upstream[source.owner] = true;
        }
        for band in &mut members {
            band.sort_by_key(|&i| !upstream[i]);
        }
    }
    for (strip, ids) in strips.iter().zip(members) {
        let free = strip.width - ids.iter().map(|&i| weights[i]).sum::<i32>();
        if free < 0 {
            return Err("分带长度不足".into());
        }
        let mut x = strip.x;
        for (k, &id) in ids.iter().enumerate() {
            order.push(id);
            let d = dims[id];
            let extra = if ids.len() == 1 {
                free / 2
            } else {
                free * k as i32 / (ids.len() as i32 - 1)
            };
            offsets[id] = P(
                x + extra - d.left,
                strip.y + (strip.height - d.height) / 2 - d.top,
            );
            x += weights[id];
        }
    }
    if !aligned && (f.squeeze || f.stitch) {
        size.1 = contour::vertical(t, f, &dims, &mut offsets, min_height, &mut order);
    }
    Ok((size, offsets, order, min_height))
}

pub(super) fn finish(
    t: &Topology,
    f: &Settings,
    mut size: P,
    mut offsets: Vec<P>,
    min_height: i32,
) -> Answer<(P, Vec<P>)> {
    let dims = t.g.blocks.iter().map(core).collect::<Vec<_>>();
    if f.trim > 0 {
        size.0 = contour::horizontal(t, f, &dims, &mut offsets, size.0)?;
    }
    if f.crop != [0; 4] {
        contour::fit(t, f, &mut size, &mut offsets, min_height)?;
    }
    if size.0 < 4 {
        return Err(format!("布局深度仅 {} 格，含接口至少需要 4 格。", size.0));
    }
    check_grid(size)?;
    Ok((size, offsets))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        let job = Job::parse(r#"{"spm":60}"#).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        Settings::new(&job, &plan, &crate::synthesis::Graph::default(), 0).unwrap()
    }

    #[test]
    fn draft_and_routing_budgets_apply_at_different_stages() {
        let mut f = settings();
        f.trim = 0;
        f.squeeze = false;
        f.stitch = false;
        let message = check_draft(P(600, 401), 5, &f, std::iter::empty()).unwrap_err();
        assert!(
            message.contains("600×401") && message.contains("240600") && message.contains("240000")
        );
        let size = P(600, 201);
        let message = check_draft(size, 5, &f, std::iter::empty()).unwrap_err();
        assert!(message.contains("120600") && message.contains("120000"));
        f.crop = [0, 1, 0, 0];
        check_draft(size, 5, &f, std::iter::empty()).unwrap();
        f.crop = [0; 4];
        f.trim = 3;
        check_draft(size, 5, &f, std::iter::empty()).unwrap();
    }

    #[test]
    fn rectangular_clearance_does_not_constrain_interlocking_strips() {
        let mut f = settings();
        f.squeeze = true;
        f.interlock = false;
        f.trim = 0;
        let row = Core {
            width: 586,
            height: 7,
            ..Core::default()
        };
        let size = P(600, 230);
        let mut block = crate::synthesis::Block::new("row", 0);
        block
            .cell
            .board
            .add(
                "assembling-machine-3",
                P(1, 2),
                crate::board::N,
                serde_json::json!({}),
            )
            .unwrap();
        let load = |d, interlock| contour::column_load(&block.cell, d, interlock);
        let loads = |interlock| std::iter::repeat_n(load(row, interlock), 21);
        assert_eq!(load(row, false), 5860);
        assert!(check_draft(size, 5, &f, loads(false)).is_err());
        f.interlock = true;
        assert_eq!(load(row, true), 586 * 9);
        check_draft(size, 5, &f, loads(true)).unwrap();
        assert!(check_draft(size, 201, &f, loads(true)).is_err());
        assert_eq!(load(Core { top: -2, ..row }, true), 0);
        assert!(check_draft(size, 5, &f, std::iter::repeat_n(load(row, true), 23)).is_err());
    }
}
