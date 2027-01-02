//! Belt flow induces precedence constraints between individual taps. The
//! longest paths in the resulting difference graph give the minimum extent
//! for an order; a positive cycle rules the order out.
use super::topology::Assignment;
use super::*;
use crate::solver::assembly::placement::mix;

#[derive(Debug, Clone)]
pub(super) struct Fold {
    pub row: usize,
    pub keep: usize,
    pub opposite: P,
    pub outlet: usize,
    pub return_y: i32,
}

#[derive(Debug, Clone)]
pub(super) struct Floor<'a> {
    pub assignment: &'a Assignment,
    pub sites: Vec<P>,
    pub pitch: Vec<i32>,
    pub dir: Vec<u8>,
    pub tracks: Vec<i32>,
    pub span: P,
    pub price: i64,
    pub clearance: i32,
    pub fold: Option<Fold>,
}

impl Floor<'_> {
    pub fn bank(&self, i: usize, j: usize) -> (P, bool) {
        if let Some(v) = &self.fold {
            if v.row == i && j >= v.keep {
                return (
                    v.opposite.step(E, self.pitch[i] * (j - v.keep) as i32),
                    true,
                );
            }
        }
        (self.sites[i].step(E, self.pitch[i] * j as i32), false)
    }
}

fn solve(x: &mut [i32], edges: &[(usize, usize, i32)]) -> bool {
    for _ in 0..x.len() {
        let mut changed = false;
        for &(a, z, delta) in edges {
            let min = x[a] + delta;
            if x[z] < min {
                x[z] = min;
                changed = true;
            }
        }
        if !changed {
            return true;
        }
    }
    false
}

fn flow(
    model: &Model<'_>,
    item: usize,
    d: u8,
    x: &[i32],
    pitch: &[i32],
    floor: Option<&Floor<'_>>,
    edges: &mut Vec<(usize, usize, i32)>,
) -> Option<()> {
    let m = &model.items[item];
    let Some(src) = m.source else { return Some(()) };
    let donor = &model.rows[src];
    let receivers = model
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.feed & (1 << item) != 0);
    let sign = if d == E { 1 } else { -1 };
    let mut taps = vec![];
    for (i, row) in receivers {
        let q = if let Site::Process(step) = row.site {
            let op = &model.plan.processes[step];
            op.runs_s * op.inputs[m.item] / row.count as f64
        } else {
            0.
        };
        for t in 0..row.count {
            let dx = floor.map_or_else(
                || t as i32 * pitch[i],
                |placed| placed.bank(i, t).0 .0 - x[i],
            );
            taps.push((sign * (x[i] + dx), i, dx, q));
        }
    }
    taps.sort_unstable_by_key(|&(p, i, dx, _)| (p, i, dx));
    let mut total = 0.;
    for (_, i, dx, q) in taps {
        total += q;
        // The installed rate is shared equally by the repeated donors.
        if total > m.rate + EPS {
            return None;
        }
        let rank =
            ((total / m.rate * donor.count as f64 - EPS).ceil() as usize).clamp(1, donor.count);
        let from = if d == E { rank - 1 } else { donor.count - rank };
        let offset = from as i32 * pitch[src];
        if d == E {
            edges.push((src, i, offset - dx))
        } else {
            edges.push((i, src, dx - offset));
        }
    }
    Some(())
}

/// Reserve one advancing tile before crediting a deposit toward a
/// downstream pickup. Each variable is the shared arm phase of an
/// entire production row, independent on its two faces.
pub(super) fn phase(model: &Model<'_>, f: &Floor<'_>) -> Answer<Vec<Vec<i32>>> {
    let x = f.sites.iter().map(|p| p.0).collect::<Vec<_>>();
    let mut result = vec![vec![0; f.tracks.len()]; model.rows.len()];
    let movable = |i: usize| matches!(model.rows[i].site, Site::Process(_));
    for (rail, &set) in f.assignment.tracks.iter().enumerate() {
        let mut edges = Vec::new();
        for id in bits(set) {
            flow(model, id, f.dir[rail], &x, &f.pitch, Some(f), &mut edges)
                .ok_or("料带前缀供料不足")?;
        }
        for (a, z, offset) in edges {
            // Auxiliary taps use separate supply and inventory controls.
            if !movable(a) || !movable(z) {
                continue;
            }
            let gap = offset + 1 + x[a] + result[a][rail] - x[z] - result[z][rail];
            if gap <= 0 {
                continue;
            }
            let left = model.rows[a].size.0 / 2 + result[a][rail];
            let right = model.rows[z].size.0 / 2 - result[z][rail];
            if gap > left + right {
                return Err("取放臂之间缺少有效供料段".into());
            }
            let before = if f.dir[rail] == E {
                gap.min(left)
            } else {
                (gap - right).max(0)
            };
            result[a][rail] -= before;
            result[z][rail] += gap - before;
        }
    }
    Ok(result)
}

/// Price the heat needed to commission the shortest fuel path. Each layer
/// farther from a tower requires the already heated part to be hotter too.
fn cold_path(model: &Model<'_>, sites: &[P], span: P) -> i64 {
    let Some(fuel) = model.fuel else {
        return 0;
    };
    let towers = model
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r.site, Site::Burner))
        .map(|(i, _)| sites[i])
        .collect::<Vec<_>>();
    let work = |p: P| {
        towers
            .iter()
            .map(|q| q.distance(p))
            .min()
            .unwrap_or_default()
    };
    let mut frontier = vec![(fuel, None)];
    let mut span_cost = 0;
    let mut reached = BTreeSet::new();
    let mut depth = 0;
    let mut sum = 0;
    while let Some((current, receiver)) = frontier.pop() {
        if !reached.insert(current) {
            continue;
        }
        let Some((i, op)) = model
            .plan
            .processes
            .iter()
            .enumerate()
            .filter(|(_, op)| op.outputs.contains_key(current))
            .min_by_key(|&(i, _)| work(sites[i]))
        else {
            continue;
        };
        let d = work(sites[i]);
        if let Some(site) = receiver {
            span_cost += sites[i].distance(site);
        }
        depth = depth.max(d);
        sum += d;
        for key in op.inputs.keys() {
            if model.plan.inputs_s.contains_key(key) {
                span_cost += sites[i].0;
                let distance = work(P(0, sites[i].1));
                depth = depth.max(distance);
                sum += distance;
            } else {
                frontier.push((key, Some(sites[i])));
            }
        }
    }
    let center = |p: P| P(p.0.min(span.0 - 1 - p.0), p.1.min(span.1 - 1 - p.1));
    let radius = model
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| work(sites[i]) + r.size.0 / 2)
        .max()
        .unwrap_or_default();
    let tower = dimensions(TOWER, N);
    // An internal tower can reach several routing aisles. On a boundary
    // its footprint supplies the same length of the rim directly.
    let reach = towers
        .iter()
        .map(|&p| {
            let P(dx, dy) = center(p);
            if dx == tower.0 / 2 || dy == tower.1 / 2 {
                tower.0
            } else {
                dx.min(dy)
            }
        })
        .sum::<i32>();
    i64::from((3 * depth + span_cost) * (span.0 + span.1) / 6 + radius * 2 + sum - reach)
}

/// Penalize a large unoccupied bay even if the same number of machines
/// would fit along a much shorter span in every other band.
fn slack(model: &Model<'_>, a: &Assignment, sites: &[P], pitch: &[i32], span: P) -> i64 {
    let mut bounds = vec![(span.0, 0); a.height.len()];
    for (i, r) in model.rows.iter().enumerate() {
        let (l, z) = &mut bounds[a.band[i]];
        let x = sites[i].0 - r.size.0 / 2;
        *l = (*l).min(x - model.extension(i)[0]);
        *z = (*z).max(x + r.width(pitch[i]) + model.extension(i)[1]);
    }
    let mut worst = 0;
    for first in 0..bounds.len() {
        let (mut left, mut right, mut h) = (span.0, 0, 0);
        for (j, &(l, z)) in bounds.iter().enumerate().skip(first) {
            left = left.min(l);
            right = right.max(z);
            h += a.height[j];
            worst = worst.max(h * (left - 1).max(span.0 - 1 - right));
        }
    }
    i64::from(worst)
}

fn place<'a>(
    model: &Model<'_>,
    a: &'a Assignment,
    seed: u32,
    dir: Vec<u8>,
    ordinal: usize,
) -> Option<Floor<'a>> {
    let mut bands = vec![vec![]; a.height.len()];
    let mut edges = vec![];
    let mut x = vec![];
    let mut pitch = vec![];
    let cols = seed as usize;
    let mut tracks = vec![];
    let mut tops = vec![];
    let side_margin = i32::from(model.rows.iter().any(|r| !r.fluids.is_empty()));
    let clearance = side_margin + (ordinal % 3) as i32;
    let mut y = clearance;
    for (j, &h) in a.height.iter().enumerate() {
        tops.push(y);
        y += h;
        if j < a.tracks.len() {
            tracks.push(y);
            y += 1;
        }
    }
    for (i, r) in model.rows.iter().enumerate() {
        let mut lead = clearance + model.extension(i)[0];
        if model.compact
            && model
                .fuel
                .is_some_and(|k| bits(r.output).any(|j| model.items[j].item == k))
            && model.extension(i)[0] == 0
            && seed & 1 == 0
        {
            lead = lead.max(dimensions(TOWER, N).0 + 1);
        }
        x.push(1 + lead + r.size.0 / 2);
        let reserve = if r.fluids.is_empty() {
            0
        } else {
            (ordinal / 3 % 2) as i32
        };
        pitch.push(r.pitch() + reserve);
        bands[a.band[i]].push(i);
    }
    for band in &mut bands {
        let weight = |i: usize| {
            let r = &model.rows[i];
            let feed = bits(r.feed).any(|k| model.items[k].source.is_none());
            let end = bits(r.output).any(|k| model.items[k].boundary);
            let tail = matches!(r.site, Site::Recovery) as u32;
            let mut key = mix((i as u32).wrapping_add(seed));
            let ignition = model
                .fuel
                .is_some_and(|fuel| bits(r.output).any(|k| model.items[k].item == fuel));
            if ignition && seed.is_multiple_of(2) {
                return 0;
            }
            if ordinal % 3 != 2 {
                key = (key >> 2) + (((!feed) as u32 + end as u32 + tail) << 30);
            }
            key
        };
        band.sort_unstable_by_key(|&i| weight(i));
        for pair in band.windows(2) {
            let (i, j) = (pair[0], pair[1]);
            let (r, s) = (&model.rows[i], &model.rows[j]);
            let gap = if !r.fluids.is_empty() || !s.fluids.is_empty() {
                clearance
            } else {
                (cols % 2) as i32
            };
            edges.push((
                i,
                j,
                r.width(pitch[i]) - r.size.0 / 2
                    + s.size.0 / 2
                    + gap
                    + model.extension(i)[1]
                    + model.extension(j)[0],
            ));
        }
    }
    if !solve(&mut x, &edges) {
        return None;
    }
    for _ in 0..model.rows.len() {
        let before = x.clone();
        for k in 0..model.items.len() {
            flow(model, k, dir[a.track(k)], &x, &pitch, None, &mut edges)?;
        }
        if !solve(&mut x, &edges) {
            return None;
        }
        if x == before {
            break;
        }
    }
    let mut width = 0;
    let mut sites = Vec::new();
    let mut fluid = BTreeMap::<_, Vec<P>>::new();
    let mut access = vec![vec![]; a.tracks.len()];
    for (i, r) in model.rows.iter().enumerate() {
        let slot = a.band[i];
        let upper = slot != 0 && r.solid() & a.tracks[slot - 1] != 0;
        let lower = slot < a.tracks.len() && r.solid() & a.tracks[slot] != 0;
        let start = tops[slot]
            + if upper && !lower {
                1
            } else if !upper && lower {
                a.height[slot] - 1 - r.size.1
            } else {
                (a.height[slot] - r.size.1) / 2
            };
        let p = P(x[i], start + r.size.1 / 2);
        sites.push(p);
        let last = p.step(E, (r.count as i32 - 1) * pitch[i]);
        width = width.max(last.0 + r.size.0 - r.size.0 / 2 + model.extension(i)[1]);
        for k in &r.fluids {
            fluid.entry(*k).or_default().extend([p, last]);
        }
        for k in bits(r.solid()) {
            access[a.track(k)].extend([p.0, last.0]);
        }
    }
    let span = P(width + clearance + 1, y + clearance);
    if crate::fabric::check_grid(span).is_err() {
        return None;
    }
    let mut price =
        span.area() as i64 + cold_path(model, &sites, span) + slack(model, a, &sites, &pitch, span);
    for (i, line) in access.iter_mut().enumerate() {
        for item in bits(a.tracks[i]) {
            let m = &model.items[item];
            if m.boundary {
                line.push(if m.source.is_some() { span.0 - 1 } else { 0 });
            }
        }
        price += i64::from(*line.iter().max()? - *line.iter().min()?);
    }
    for (k, sites) in &mut fluid {
        if model.plan.inputs_s.contains_key(*k) {
            sites.push(P(0, sites[0].1));
        }
        price += i64::from(
            sites.iter().map(|p| p.0).max()? - sites.iter().map(|p| p.0).min()?
                + sites.iter().map(|p| p.1).max()?
                - sites.iter().map(|p| p.1).min()?,
        );
    }
    for (i, row) in model.rows.iter().enumerate() {
        if let Some((k, _)) = row.valve {
            let nearest = fluid.get(k)?.iter().map(|p| p.distance(sites[i])).min()?;
            price += i64::from(nearest + span.1 * (nearest - 12).max(0));
        }
    }
    if let Some(w) = model.job.max_depth {
        price += i64::from((span.0 - 2 - w).max(0) * span.1);
    }
    if let Some(h) = model.job.max_interface {
        price += i64::from((span.1 - h).max(0) * span.0);
    }
    Some(Floor {
        assignment: a,
        sites,
        pitch,
        dir,
        tracks,
        span,
        price,
        clearance,
        fold: None,
    })
}

/// A material owns the interval between its first and last tap. Past
/// that interval the same band can serve a second, disconnected belt.
/// A terminal row can straddle its feeder when both faces fit and the
/// second discharge can enter the opposite lane of the first.
fn fold<'a>(model: &Model<'_>, p: &Floor<'a>, out: &mut Vec<Floor<'a>>) {
    let a = p.assignment;
    let tr = |mask| bits(mask).next().map(|k| a.track(k));
    for (i, r) in model.rows.iter().enumerate() {
        if r.count < 2
            || r.output.count_ones() != 1
            || r.output & model.nonlocal == 0
            || r.feed == 0
        {
            continue;
        }
        let (Some(feed), Some(exit)) = (tr(r.feed), tr(r.output)) else {
            continue;
        };
        if a.tracks[exit] != r.output || r.feed & !a.tracks[feed] != 0 || exit.abs_diff(feed) != 1 {
            continue;
        }
        let Some(second) = feed
            .checked_mul(2)
            .and_then(|k| k.checked_sub(exit))
            .filter(|&k| k < a.tracks.len())
        else {
            continue;
        };
        if bits(a.tracks[second])
            .any(|k| model.items[k].boundary && model.items[k].source.is_some())
        {
            continue;
        }
        if bits(a.tracks[feed]).any(|k| model.items[k].source.is_some() && p.dir[feed] != E) {
            continue;
        }
        let primary = p.tracks[exit];
        let axis = p.tracks[feed];
        let return_y = p.tracks[second];
        if primary + return_y != 2 * axis {
            continue;
        }
        let band = if exit < feed { second } else { feed };
        let mut edge = 1;
        let mut other = 1;
        let mut old = 1;
        for (j, s) in model.rows.iter().enumerate() {
            let right = p.sites[j].0 - s.size.0 / 2 + s.width(p.pitch[j]) + model.extension(j)[1];
            old = old.max(right);
            if j == i {
                continue;
            }
            other = other.max(right);
            if a.band[j] == band {
                edge = edge.max(right);
            } else if s.solid() & (a.tracks[feed] | a.tracks[second]) != 0 {
                edge = edge.max(p.sites[j].0 + (s.count as i32 - 1) * p.pitch[j] + 1);
            }
        }
        let margin = p.span.0 - old;
        let gap = (margin - 1).max(i32::from(!r.fluids.is_empty()));
        let first = edge + gap + r.size.0 / 2;
        let rank = (1..r.count)
            .map(|keep| {
                let last = p.sites[i].0 + (keep as i32 - 1) * p.pitch[i];
                let end = first + (r.count as i32 - keep as i32 - 1) * p.pitch[i];
                let width = (last.max(end) + r.size.0 - r.size.0 / 2).max(other) + margin.max(2);
                (width, (last - end).abs(), keep)
            })
            .min();
        let Some((width, _, keep)) = rank else {
            continue;
        };
        if width >= p.span.0 {
            continue;
        }
        if model
            .rows
            .iter()
            .enumerate()
            .any(|(k, _)| a.band[k] == a.band[i] && p.sites[k].0 > p.sites[i].0)
        {
            continue;
        }
        let mut twin = p.clone();
        let tail = width - margin.max(2) - (r.size.0 - r.size.0 / 2);
        twin.sites[i].0 = tail - (keep as i32 - 1) * p.pitch[i];
        let first = tail - (r.count as i32 - keep as i32 - 1) * p.pitch[i];
        let saving = p.span.0 - width;
        twin.price -= i64::from(saving * (p.span.1 + 1));
        twin.price += i64::from((return_y - primary).abs());
        twin.span.0 = width;
        twin.fold = Some(Fold {
            row: i,
            keep,
            opposite: P(first, 2 * axis - p.sites[i].1),
            outlet: exit,
            return_y,
        });
        out.push(twin);
    }
}

pub(super) fn search<'a>(
    model: &Model<'_>,
    assignments: &'a [Assignment],
    step: usize,
) -> Vec<Floor<'a>> {
    let mut floors = vec![];
    let mut seen = BTreeSet::new();
    let base = mix(model.job.seed.wrapping_add(step as u32));
    let limit = assignments.len().clamp(1, 128);
    for a in assignments.iter().take(limit) {
        let reversible = a
            .tracks
            .iter()
            .filter(|&&v| v & model.nonlocal == 0)
            .count();
        let work = (6144 / limit).clamp(16, 256);
        for ordinal in 0..work {
            let seed = mix(base.wrapping_add(ordinal as u32));
            let mut phase = if reversible < 8 {
                (ordinal / 3 + ordinal % 3) % (1 << reversible)
            } else {
                seed as usize
            };
            let dir = a
                .tracks
                .iter()
                .map(|&set| {
                    if set & model.nonlocal != 0 {
                        return E;
                    }
                    let v = phase & 1;
                    phase >>= 1;
                    if v == 0 {
                        E
                    } else {
                        W
                    }
                })
                .collect::<Vec<_>>();
            if let Some(p) = place(model, a, seed, dir, ordinal) {
                if seen.insert((
                    p.sites.clone(),
                    p.pitch.clone(),
                    p.dir.clone(),
                    a.tracks.clone(),
                )) {
                    if model.compact {
                        fold(model, &p, &mut floors);
                    }
                    floors.push(p);
                }
            }
        }
    }
    floors.sort_by_key(|p| p.price);
    if !model.compact {
        return floors;
    }
    // Leave a routing budget for every clearance regime. A narrow
    // lower bound may have no space for the mouths of the shortest pipes.
    let mut pools = BTreeMap::new();
    let mut offers = Vec::new();
    for floor in floors {
        let key = (floor.clearance, floor.fold.is_some());
        let n = pools.entry(key).or_insert(0usize);
        offers.push((*n, floor));
        *n += 1;
    }
    offers.sort_by_key(|(rank, p)| (*rank, p.price));
    offers.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_propagates_latest_taps_and_rejects_positive_cycles() {
        let mut x = [2, 1, 1];
        assert!(solve(&mut x, &[(1, 2, 3), (0, 1, 4)]));
        assert_eq!(x, [2, 6, 9]);
        assert!(!solve(&mut x, &[(1, 2, 3), (0, 1, 4), (2, 0, -6)]));
    }
}
