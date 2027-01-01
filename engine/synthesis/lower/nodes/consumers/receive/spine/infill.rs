//! Choose receiver positions in their inserter reach intervals while
//! reserving complete bays for other production blocks. Precedence on a
//! row depends only on the last receiver and the prefix of blocks placed.
use super::*;

#[derive(Clone)]
struct Path {
    cost: i64,
    devices: Vec<i32>,
    starts: Vec<i32>,
}

fn spacing(
    n: usize,
    span: i32,
    width: i32,
    reach: i32,
    bays: &[i32],
    phase: usize,
) -> Option<Path> {
    within(n, span, width, reach, bays, phase, i32::MAX)
}

fn within(
    n: usize,
    span: i32,
    width: i32,
    reach: i32,
    bays: &[i32],
    phase: usize,
    last: i32,
) -> Option<Path> {
    let centers = (0..n).map(|i| i as i32 * span).collect::<Vec<_>>();
    spaced(&centers, width, reach, bays, phase, last)
}

fn spaced(
    centers: &[i32],
    width: i32,
    reach: i32,
    bays: &[i32],
    phase: usize,
    last: i32,
) -> Option<Path> {
    let n = centers.len();
    if n == 0 || reach < 0 || bays.len() >= n {
        return None;
    }
    let mut states = BTreeMap::new();
    for x in -reach..=reach {
        states.insert(
            (0, x),
            Path {
                cost: i64::from(x * x),
                devices: vec![x],
                starts: vec![],
            },
        );
    }
    for (j, &mid) in centers.iter().enumerate().skip(1) {
        let mut next = BTreeMap::<_, Path>::new();
        for ((used, prev), path) in states {
            for take in 0..=usize::from(used < bays.len()) {
                let count = used + take;
                if count + n - j - 1 < bays.len() {
                    continue;
                }
                let w = if take == 1 { bays[used] } else { 0 };
                let first = prev + width + w;
                for x in first.max(mid - reach)..=mid + reach {
                    let waste = i64::from(x - first);
                    let off = i64::from(x - mid);
                    let delta = if take == 1 {
                        (j * (bays.len() + 1)).abs_diff((used + 1) * n) as i64
                    } else {
                        0
                    };
                    let cost = path.cost
                        + off * off
                        + i64::from(width * width) * (waste * waste + delta * delta);
                    let key = (count, x);
                    if next.get(&key).is_some_and(|p| p.cost <= cost) {
                        continue;
                    }
                    let mut p = path.clone();
                    p.cost = cost;
                    p.devices.push(x);
                    if take == 1 {
                        let slack = x - first;
                        let left = prev + (width + 1) / 2;
                        p.starts.push(
                            left + match phase % 3 {
                                1 => slack,
                                2 => 0,
                                _ => slack / 2,
                            },
                        );
                    }
                    next.insert(key, p);
                }
            }
        }
        states = next;
    }
    states
        .into_values()
        .filter(|p| p.devices.last().is_some_and(|&x| x <= last))
        .min_by_key(|p| (p.cost, *p.devices.last().unwrap()))
}

/// Solve one repeating interval and close its final seam. A complete
/// period restores the offset of every receiver relative to its producer.
fn repeated(
    n: usize,
    span: i32,
    width: i32,
    reach: i32,
    bays: &[i32],
    phase: usize,
) -> Option<Path> {
    if bays.is_empty() {
        return None;
    }
    let mut best = None;
    for copies in (2..=n.min(bays.len())).rev() {
        if n % copies != 0 || bays.len() % copies != 0 {
            continue;
        }
        let k = n / copies;
        let m = bays.len() / copies;
        if !bays.chunks_exact(m).all(|v| v == &bays[..m]) {
            continue;
        }
        let period = k as i32 * span;
        let Some(unit) = spacing(k, span, width, reach, &bays[..m], phase) else {
            continue;
        };
        let spare = period + unit.devices[0] - unit.devices[k - 1] - width;
        if spare < 0 {
            continue;
        }
        let mut row = Path {
            cost: (unit.cost + i64::from(width * spare).pow(2)) * copies as i64,
            devices: Vec::new(),
            starts: Vec::new(),
        };
        for part in 0..copies as i32 {
            row.devices
                .extend(unit.devices.iter().map(|x| x + part * period));
            row.starts
                .extend(unit.starts.iter().map(|x| x + part * period));
        }
        if phase % 2 == 1 && bays.iter().eq(bays.iter().rev()) {
            let end = (n as i32 - 1) * span;
            row.devices.reverse();
            for x in &mut row.devices {
                *x = end - *x;
            }
            row.starts.reverse();
            for (x, &w) in row.starts.iter_mut().zip(bays) {
                *x = end - *x - w + 1;
            }
        }
        if best.as_ref().is_none_or(|p: &Path| row.cost < p.cost) {
            best = Some(row);
        }
    }
    best
}

/// A repeated module may include a single central bay. Every other
/// reserved block needs a peer of the same width on the far side.
fn opposing(series: Series, width: i32, reach: i32, bays: &[i32], phase: usize) -> Option<Path> {
    let axis = series.axis?;
    if !bays.iter().eq(bays.iter().rev()) {
        return None;
    }
    let m = bays.len() / 2;
    let middle = if bays.len() % 2 == 1 { bays[m] } else { 0 };
    let last = (axis - width - middle).div_euclid(2);
    let mut half = within(
        series.first_half(),
        series.pitch,
        width,
        reach,
        &bays[..m],
        phase,
        last,
    )?;
    let other = half
        .devices
        .iter()
        .rev()
        .map(|x| axis - x)
        .collect::<Vec<_>>();
    let reverse = half
        .starts
        .iter()
        .zip(bays)
        .rev()
        .map(|(x, w)| axis - x - w + 1)
        .collect::<Vec<_>>();
    half.devices.extend(other);
    if middle > 0 {
        half.starts.push((axis + 1 - middle) / 2);
    }
    half.starts.extend(reverse);
    Some(half)
}

pub(super) fn seam(
    f: &Face,
    presses: &[Block],
    count: usize,
    pitch: i32,
    phase: usize,
) -> Option<i32> {
    let mut bound = 0;
    for side in 0..2 {
        let portion = &presses[side * presses.len() / 2..(side + 1) * presses.len() / 2];
        let sizes = portion.iter().map(|p| p.cell.size.0).collect::<Vec<_>>();
        let limit = (f.width + f.size) / 2 - 1;
        let m = sizes.len() / 2;
        let left = spacing(count / 2, pitch, f.width, limit, &sizes[..m], phase)?;
        let middle = if sizes.len() % 2 == 1 { sizes[m] } else { 0 };
        bound = bound.max(2 * left.devices.last()? + f.width + middle);
    }
    Some(bound)
}

/// A supplier feeding several columns can overhang a neighbour's empty
/// middle. Bound each joint by the rows both members actually occupy.
pub(super) fn separation(
    base: &Block,
    pool: Option<&pool::Pool>,
    count: usize,
    minimum: i32,
) -> i32 {
    let outline = |g: &Block| {
        let b = &g.cell.board;
        let mut rows = BTreeMap::<i32, (i32, i32)>::new();
        for &P(x, y) in b.occ.keys().chain(&b.reserved) {
            let pair = rows.entry(y).or_insert((x, x));
            pair.0 = pair.0.min(x);
            pair.1 = pair.1.max(x);
        }
        rows
    };
    let Some(pool) = pool else {
        return minimum.max(base.cell.size.0);
    };
    let mut prev = outline(base);
    let mut distance = minimum;
    for i in 1..count {
        let next = outline(&pool.member(base, i));
        for (y, (_, x)) in prev {
            if let Some(&(other, _)) = next.get(&y) {
                distance = distance.max(1 + x - other);
            }
        }
        prev = next;
    }
    distance
}

/// Pack the receiver row first, then project the production columns into
/// the reachable intervals. An equal pitch is not required across bays.
/// A state at the same column depends only on its last machine center.
fn project(
    receivers: &[i32],
    low: i32,
    reach: i32,
    left: i32,
    right: i32,
    stiffness: i64,
) -> Option<Vec<i32>> {
    if receivers.is_empty() || reach < 0 {
        return None;
    }
    let min_x = left;
    let max_x = receivers.last()? + right;
    let mut states = BTreeMap::new();
    let spill = |x: i32| i64::from((min_x - x).max(0) + (x - max_x).max(0));
    for x in -reach..=reach {
        states.insert(x, ((spill(x), i64::from(x * x)), vec![x]));
    }
    for &center in &receivers[1..] {
        let mut next = BTreeMap::new();
        for x in center - reach..=center + reach {
            let best = states
                .range(..=x - low)
                .map(|(&last, ((external, cost), prefix))| {
                    let offset = i64::from(x - center);
                    let gap = i64::from(x - last - low);
                    (
                        (
                            *external + spill(x),
                            *cost + offset * offset + stiffness * gap * gap,
                        ),
                        prefix,
                    )
                })
                .min_by_key(|v| v.0);
            if let Some((cost, prefix)) = best {
                let mut path = prefix.clone();
                path.push(x);
                next.insert(x, (cost, path));
            }
        }
        states = next;
    }
    let (_, mut points) = states.into_values().min_by_key(|v| v.0)?;
    let origin = points[0];
    for x in &mut points {
        *x -= origin;
    }
    Some(points)
}

pub(super) fn columns(
    f: &Face,
    base: &Block,
    presses: &[Block],
    n: usize,
    low: i32,
    trial: usize,
) -> Option<Vec<i32>> {
    if presses.len() < 2 || !presses.len().is_multiple_of(2) {
        return None;
    }
    let m = presses.len() / 2;
    if m >= n {
        return None;
    }
    let mut centers = Vec::with_capacity(n);
    let mut next_bay = 0;
    let mut x = 0;
    for i in 0..n {
        if next_bay < m && i == ((next_bay + 1) * n + (m + 1) / 2) / (m + 1) {
            x += presses[next_bay]
                .cell
                .size
                .0
                .max(presses[m + next_bay].cell.size.0);
            next_bay += 1;
        }
        centers.push(x);
        x += f.width;
    }
    let left = -f.width / 2 - base.cell.origin.0;
    let right = (f.width + 1) / 2 - base.cell.origin.0 - base.cell.size.0;
    let reach = (f.width + f.size) / 2 - 1;
    project(&centers, low, reach, left, right, (trial % 3) as i64)
}

pub(super) fn pitch(
    f: &Face,
    presses: &[Block],
    n: usize,
    lower: i32,
    initial: i32,
    trial: usize,
    repeat: bool,
) -> Option<i32> {
    let sizes = presses[..presses.len() / 2]
        .iter()
        .map(|p| p.cell.size.0)
        .collect::<Vec<_>>();
    let limit = (f.width + f.size) / 2 - 1;
    let budget = f.width + sizes.iter().copied().max()?;
    (lower..=budget.max(lower))
        .filter_map(|pitch| {
            let path = if repeat {
                repeated(n, pitch, f.width, limit, &sizes, trial)?
            } else {
                spacing(n, pitch, f.width, limit, &sizes, trial)?
            };
            let used = (*path.devices.last()? - path.devices[0]) + f.width;
            let width = used.max((n as i32 - 1) * pitch + lower);
            Some((
                path.cost + i64::from(width) * i64::from(f.width),
                pitch.abs_diff(initial),
                pitch,
            ))
        })
        .min()
        .map(|v| v.2)
}

/// A rotated two-sided row still draws from the same boundary. A straight
/// pickup belt can be reversed without changing any of its inserter pads.
fn face_inlet(unit: &mut Block) -> Option<()> {
    let [flow] = unit.cell.inputs.as_mut_slice() else {
        return None;
    };
    let b = &mut unit.cell.board;
    let y = flow.pin.p.1;
    let mut taps = BTreeSet::new();
    let mut remove = BTreeSet::new();
    for e in &b.entities {
        if let Some(stroke) = e.stroke() {
            if stroke.pickup.tile.1 == y && e.cargo.contains(&flow.name) {
                taps.insert(stroke.pickup.tile.0);
            }
        }
        if e.pos.1 == y && e.cargo.contains(&flow.name) && BeltTier::by_name(&e.name).is_some() {
            remove.insert(e.pos);
        }
    }
    b.remove_unwired(&remove);
    b.tunnels.retain(|t| !remove.contains(&t.a));
    b.reserved.remove(&P(taps.first()? - 1, y));
    flow.pin = rows::trunk::run(b, &flow.name, y, *taps.first()?, &taps)?;
    Some(())
}

fn close(job: &Job, mut b: Block) -> Option<Block> {
    let out = b.cell.outputs.pop()?;
    if !b.cell.outputs.is_empty() {
        return None;
    }
    b.cell.board.remove_unwired(&BTreeSet::from([out.pin.p]));
    if let Some(next) = crate::recovery::attach(&b.cell.board, out.pin, &out.name, out.rate, job) {
        b.cell.board = next;
    } else {
        let sink = crate::recovery::single_sink(&out.name, out.rate, job)?;
        b.cell.board.append(&sink, out.pin.p).ok()?;
    }
    b.finish().ok()
}

pub(super) fn prepare(job: &Job, plan: &Plan, trial: usize) -> Option<Vec<Block>> {
    if plan.nodes.len() != 1 || !casting::stone_loop(plan) {
        return None;
    }
    casting::presses(job, plan, trial, true)?
        .into_iter()
        .map(|b| close(job, b))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    group: &mut Block,
    bank: &mut [Vec<P>; 2],
    f: &Face,
    job: &Job,
    plan: &Plan,
    policy: &Policy,
    series: Series,
    trial: usize,
    parts: &[Block],
    repeat: bool,
) -> Option<()> {
    let pitch = series.pitch;
    if f.width % 2 != 1 {
        return None;
    }
    let n = bank[1].len();
    if series.count == 0 || !n.is_multiple_of(series.count) {
        return None;
    }
    let fan = n / series.count;
    if fan == 0 || (fan > 1 && !parts.is_empty()) {
        return None;
    }
    let height = dimensions(&f.device.entity, N).1;
    let contact = hands::choose(
        "direct",
        &[(f.item, f.rate / f.open)],
        f.size as usize,
        policy,
    )?
    .hands
    .len() as i32;
    let reach = (f.width + f.size) / 2 - contact;
    let gap = if f.store { 3 } else { 1 };
    for (side, row) in bank.iter_mut().enumerate() {
        if row.is_empty(){continue;}
        let dir = if side == 0 { N } else { S };
        let portion = &parts[side * parts.len() / 2..(side + 1) * parts.len() / 2];
        let widths = portion.iter().map(|p| p.cell.size.0).collect::<Vec<_>>();
        let path = if fan > 1 {
            let positions = (0..n).map(|i| series.x(i / fan, 0)).collect::<Vec<_>>();
            spaced(&positions, f.width, reach, &[], trial, i32::MAX)?
        } else if !series.centers.is_empty() {
            spaced(series.centers, f.width, reach, &widths, trial, i32::MAX)?
        } else if series.axis.is_some() {
            opposing(series, f.width, reach, &widths, trial)?
        } else if repeat {
            repeated(n, pitch, f.width, reach, &widths, trial)?
        } else {
            spacing(n, pitch, f.width, reach, &widths, trial)?
        };
        let y = row[0].1;
        let start = P(0, y).step(dir ^ 2, height / 2 + gap);
        let b = &mut group.cell.board;
        let mut clear = BTreeSet::new();
        for (i, &p) in row.iter().enumerate() {
            let source = P(series.x(i / fan, 0), start.1);
            let m = b.get(source.step(dir ^ 2, 1))?;
            if m.pos.0 != source.0 || m.recipe != plan.processes[f.step].recipe {
                return None;
            }
            clear.insert(p);
            for x in source.0 - f.size / 2..=source.0 + f.size / 2 {
                let at = P(x, start.1);
                if b.get(at).is_some_and(|e| {
                    e.stroke()
                        .is_some_and(|s| s.pickup.tile == at.step(dir ^ 2, 1))
                }) {
                    for j in 0..gap {
                        clear.insert(at.step(dir, j));
                    }
                }
            }
        }
        b.remove_unwired(&clear);
        for (i, (p, x)) in row.iter_mut().zip(path.devices).enumerate() {
            p.0 = x;
            put(b, f.device, *p, N).ok()?;
            let mid = series.x(i / fan, 0);
            let lo = (mid - f.size / 2).max(x - f.width / 2);
            let hi = (mid + f.size / 2).min(x + f.width / 2);
            let axis = if trial % 2 == 0 { mid } else { x };
            let pads = weave::pads(b, lo..=hi, axis, start.1);
            if f.store {
                f.buffer(b, plan, policy, &pads, f.rate, dir)?;
            } else {
                hands::transfer(b, &pads, dir, f.item, f.rate / f.open, policy, None)?;
            }
        }
        if job.design.get("shared_inlets").is_some_and(|v| v == true) && portion.len() > 1 {
            let mut strip = Vec::new();
            for (left, block) in path.starts.into_iter().zip(portion) {
                let unit = if side == 0 {
                    block.clone()
                } else {
                    turned(block)?.finish().ok()?
                };
                let anchor = unit.cell.services.first()?.centers[0];
                strip.push((P(left - unit.cell.origin.0, y - anchor.1), unit));
            }
            let start = row[0].0 - f.width / 2;
            let inlet = strip[0].1.cell.inputs.first()?.pin.p.1 + strip[0].0 .1;
            let advance = (inlet - y).signum();
            let moves = (0..=height / 2).map(|i| i * advance);
            rows::trunk::gather(group, strip, start, moves)?;
            continue;
        }
        for (left, block) in path.starts.into_iter().zip(portion) {
            let unit = if side == 0 {
                block.clone()
            } else {
                let mut other = turned(block)?;
                face_inlet(&mut other)?;
                other.finish().ok()?
            };
            let anchor = unit.cell.services.first()?.centers[0];
            let delta = P(left - unit.cell.origin.0, y - anchor.1);
            append(group, unit, delta)?;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_bank_reassigns_the_transfer_slots_of_neighbouring_pairs() {
        let columns = [0, 0, 19, 19, 38, 38, 57, 57];
        let row = spaced(&columns, 9, 6, &[], 0, i32::MAX).unwrap();
        assert!(row.devices.windows(2).all(|s| s[1] - s[0] == 9));
        for (&device, &site) in row.devices.iter().zip(&columns) {
            assert!(device.abs_diff(site) <= 6);
        }
        let far = [0, 0, 20, 20, 39, 39, 59, 59];
        let row = spaced(&far, 9, 6, &[], 0, i32::MAX).unwrap();
        assert!(row.devices.windows(2).any(|p| p[1] - p[0] > 9));
    }

    #[test]
    fn production_columns_follow_wider_bays_without_spreading_every_gap() {
        let receivers = [0, 9, 33, 42, 66, 75];
        let centers = project(&receivers, 12, 6, 0, -3, 1).unwrap();
        let compact = spaced(&centers, 9, 6, &[15, 15], 0, i32::MAX).unwrap();
        assert!(centers.windows(2).all(|p| p[1] - p[0] >= 12));
        assert!(centers[5] + 12 < 5 * 15 + 12);
        for (&a, b) in centers.iter().zip(&compact.devices) {
            assert!(a.abs_diff(*b) <= 6);
        }
        assert_eq!(compact.devices[5] - compact.devices[0], 75);
        assert!(project(&receivers, 24, 1, 0, 0, 1).is_none());
    }

    #[test]
    fn opposite_modules_share_the_central_bay_only_when_it_fits() {
        let series = Series {
            centers: &[],
            pitch: 14,
            count: 6,
            axis: Some(82),
        };
        for sizes in [vec![15, 15], vec![15, 7, 15]] {
            let path = opposing(series, 9, 6, &sizes, 0).unwrap();
            assert!(path
                .devices
                .iter()
                .zip(path.devices.iter().rev())
                .all(|(p, q)| p + q == 82));
            for (i, &x) in path.devices.iter().enumerate() {
                assert!(x.abs_diff(series.x(i, 0)) <= 6);
                for (&left, &width) in path.starts.iter().zip(&sizes) {
                    assert!(x + 4 < left || left + width <= x - 4);
                }
            }
        }
        assert!(opposing(series, 9, 6, &[15, 14], 0).is_none());
        assert!(opposing(
            Series {
                axis: Some(60),
                ..series
            },
            9,
            6,
            &[15, 15, 15],
            0
        )
        .is_none());
    }

    #[test]
    fn periodic_rows_keep_offsets_across_the_seam() {
        for phase in 0..2 {
            let p = repeated(6, 14, 9, 6, &[15, 15], phase).unwrap();
            assert_eq!(p.devices.len(), 6);
            for i in 0..3 {
                assert_eq!(p.devices[i + 3] - p.devices[i], 42);
            }
            assert_eq!(p.starts[1] - p.starts[0], 42);
            for (i, &x) in p.devices.iter().enumerate() {
                assert!((x - i as i32 * 14).abs() <= 6);
                assert!(p
                    .starts
                    .iter()
                    .all(|&left| x + 4 < left || left + 15 <= x - 4));
            }
        }
        assert!(repeated(6, 13, 9, 6, &[15, 15], 0).is_none());
        assert!(repeated(6, 14, 9, 6, &[14, 15], 0).is_none());
    }

    #[test]
    fn equal_bays_follow_reach_and_do_not_cross_neighbours() {
        let path = spacing(6, 15, 9, 6, &[15, 15], 0).unwrap();
        for (i, &x) in path.devices.iter().enumerate() {
            assert!((x - 15 * i as i32).abs() <= 6);
        }
        assert_eq!(
            path.devices
                .windows(2)
                .map(|w| w[1] - w[0])
                .collect::<Vec<_>>(),
            [9, 24, 9, 24, 9]
        );
        for left in path.starts {
            for &x in &path.devices {
                assert!(x + 4 < left || left + 15 <= x - 4);
            }
        }
        assert!(spacing(6, 12, 9, 6, &[15, 15], 0).is_none());
    }
}
