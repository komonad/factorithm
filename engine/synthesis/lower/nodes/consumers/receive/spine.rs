//! Two facing production chains can share an intermediate provider.
//! Within each chain a terminal producer can reach more than one device.
//! Allocate the common upstream work before choosing socket positions.
use super::*;
use crate::synthesis::upstream::Allocation;
mod rails;
mod series;
use series::Series;
mod infill;
mod liquid;
mod pool;

struct Chain {
    graph: Allocation,
    inside: [usize; 2],
    along: [usize; 2],
    hub: Option<usize>,
}

fn chains(plan: &Plan, policy: &Policy, g: &Allocation, depth: usize) -> Vec<Chain> {
    if g.outputs != 2
        || !(5..=6).contains(&g.units.len())
        || g.edges.len() != 4
        || g.units[..2].iter().any(|u| !u.feed.is_empty())
    {
        return vec![];
    }
    let mut feeds = BTreeMap::<usize, [usize; 2]>::new();
    for e in &g.edges {
        if e.dst >= 2 {
            return vec![];
        }
        feeds.entry(g.units[e.src].step).or_default()[e.dst] = e.src;
    }
    let branches = feeds.into_values().collect::<Vec<_>>();
    let [a, b] = branches.as_slice() else {
        return vec![];
    };
    if a.contains(&0) || b.contains(&0) {
        return vec![];
    }
    let mut results = Vec::new();
    for (&inside, &along) in [(a, b), (b, a)] {
        if along[0] == along[1] {
            continue;
        }
        if depth == 2 {
            results.push(Chain {
                graph: g.clone(),
                inside,
                along,
                hub: None,
            });
        } else if inside[0] != inside[1] {
            for graph in upstream::shared_input(plan, policy, g, inside) {
                results.push(Chain {
                    graph,
                    inside,
                    along,
                    hub: Some(g.units.len()),
                });
            }
        }
    }
    results
}

struct Shape {
    positions: Vec<P>,
    shift: i32,
    score: i32,
}

impl Chain {
    /// Restrict a symmetric supply graph to one set of consumers. Each
    /// shared supplier keeps the rate of its remaining outgoing edges.
    fn single(mut self, shapes: &mut [Shape]) -> Option<Self> {
        let mut ids = vec![1, self.inside[1], self.along[1]];
        ids.extend(self.hub);
        let mut g = Allocation {
            outputs: 1,
            units: Vec::new(),
            edges: Vec::new(),
        };
        for (i, &source) in ids.iter().enumerate() {
            let mut u = self.graph.units[source].clone();
            if i != 0 {
                let mut rate = 0.;
                for edge in self.graph.edges.iter().filter(|e| e.src == source) {
                    if let Some(j) = ids[..i].iter().position(|&k| k == edge.dst) {
                        g.edges.push(upstream::Edge {
                            src: i,
                            dst: j,
                            rate: edge.rate,
                        });
                        rate += edge.rate;
                    }
                }
                if rate <= EPS || u.rate <= EPS {
                    return None;
                }
                let fraction = rate / u.rate;
                u.work *= fraction;
                for q in u.feed.values_mut().chain(u.fluids.values_mut()) {
                    *q *= fraction;
                }
                u.rate = rate;
            }
            g.units.push(u);
        }
        for s in shapes {
            s.positions = ids.iter().map(|&i| s.positions[i]).collect();
        }
        self.graph = g;
        self.inside = [1; 2];
        self.along = [2; 2];
        self.hub = self.hub.map(|_| 3);
        Some(self)
    }

    fn forms(&self, f: &Face, plan: &Plan, fan: i32) -> Vec<Shape> {
        let mut forms = Vec::new();
        let radius = self
            .graph
            .units
            .iter()
            .map(|u| data().machines[&plan.processes[u.step].machine].size / 2)
            .collect::<Vec<_>>();
        let r = radius[0];
        let a = radius[self.inside[0]];
        let b = radius[self.along[0]];
        let hub = self.hub.map_or(a + 1, |i| radius[i]);
        let width = f.width * fan;
        // Leave the inside faces available for either a shared supplier
        // or the pickup rows of a belt-fed intermediate.
        let shared = self.inside[0] == self.inside[1];
        let depths = if shared { 0..=0 } else { a + 1..=a + hub + 2 };
        for offset in -(r + a)..=r + a {
            for separation in depths.clone() {
                let links = match separation {
                    _ if self.hub.is_none() => vec![0],
                    t if t == a + hub + 2 => (-(a + hub)..=a + hub).collect::<Vec<_>>(),
                    t if t <= a + hub => vec![-(a + hub + 2), a + hub + 2],
                    _ => continue,
                };
                for dx in links {
                    for slide in -(r + b)..=r + b {
                        let d = separation + r + a + 2;
                        let mut ps = vec![P::default(); radius.len()];
                        for (i, s) in [-1, 1].into_iter().enumerate() {
                            ps[i] = P(0, s * d);
                            ps[self.inside[i]] = P(offset, s * separation);
                            ps[self.along[i]] = P(r + b + 2, s * (d + slide));
                        }
                        if let Some(i) = self.hub {
                            ps[i] = P(offset + dx, 0);
                        }
                        if ps.iter().enumerate().any(|(i, &p)| {
                            ps[..i].iter().enumerate().any(|(j, &q)| {
                                let v = p - q;
                                v.0.abs().max(v.1.abs()) <= radius[i] + radius[j]
                            })
                        }) {
                            continue;
                        }
                        let min = ps.iter().zip(&radius).map(|(p, r)| p.0 - r).min().unwrap();
                        let max = ps.iter().zip(&radius).map(|(p, r)| p.0 + r).max().unwrap();
                        let extent = (max - min + 1).max(width);
                        for shift in -r..=r {
                            let lo = min.min(shift - width / 2);
                            let hi = max.max(shift + (width - 1) / 2);
                            let eccentric = (offset.abs() - r - a).abs();
                            let score = (extent - width) * 8
                                + 3 * (hi - lo + 1 - extent)
                                + 2 * slide.abs()
                                + 2 * eccentric
                                + (shift * 2 - 1).abs()
                                + d;
                            forms.push(Shape {
                                positions: ps.clone(),
                                shift,
                                score,
                            });
                        }
                    }
                }
            }
        }
        forms.sort_by_key(|s| s.score);
        forms
    }
}

struct Docks {
    rows: [Vec<P>; 2],
    outside: i32,
}

impl Docks {
    fn at(f: &Face, shape: &Shape, fan: i32, sides: usize) -> Option<Self> {
        let height = dimensions(&f.device.entity, N).1;
        if height % 2 != 1 || f.width % 2 != 1 {
            return None;
        }
        let top = shape.positions[sides - 1].1 + f.size / 2 + 1 + if f.store { 3 } else { 1 };
        let start = shape.shift - (fan * f.width) / 2 + f.width / 2;
        let rows = [-1, 1].map(|s| {
            if s < 0 && sides == 1 {
                return Vec::new();
            }
            (0..fan)
                .map(|j| P(start + j * f.width, s * (top + height / 2)))
                .collect()
        });
        Some(Self {
            rows,
            outside: top + height,
        })
    }

    fn put(&self, f: &Face, b: &mut Board, plan: &Plan, policy: &Policy, ps: &[P]) -> Option<()> {
        for ((i, row), &source) in self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.is_empty())
            .zip(ps)
        {
            let d = [N, S][i];
            let y = source.step(d, f.size / 2 + 1).1;
            let mut used = BTreeSet::new();
            for &p in row {
                put(b, f.device, p, N).ok()?;
                let low = (p.0 - f.width / 2).max(source.0 - f.size / 2);
                let high = (p.0 + f.width / 2).min(source.0 + f.size / 2);
                if low > high {
                    return None;
                }
                let anchor = if p.0 < source.0 { high } else { low };
                let pads = weave::pads(b, low..=high, anchor, y);
                if pads.is_empty() || !used.insert(pads[0]) {
                    return None;
                }
                if f.store {
                    f.buffer(b, plan, policy, &pads, f.rate, d)?;
                } else {
                    hands::transfer(b, &pads, d, f.item, f.rate / f.open, policy, None)?;
                }
            }
        }
        Some(())
    }

    fn row(
        &self,
        f: &Face,
        job: &Job,
        plan: &Plan,
        base: &Block,
        copies: usize,
        gap: i32,
        through: &[rails::Rail],
        pool: Option<&pool::Pool>,
        trial: usize,
        bays: &[Block],
        repeat: bool,
    ) -> Option<Block> {
        let mut b = base.clone();
        let mut rows = self.rows.clone();
        let fill = job.design.get("infill").is_some_and(|v| v == true);
        let paired = job.design.get("opposed_banks").is_some_and(|v| v == true);
        let length = if paired { copies / 2 } else { copies };
        let align = !fill
            && self.rows[1].len() > 1
            && job.design.get("align_receivers").is_some_and(|v| v == true);
        let variable = fill
            && !paired
            && !repeat
            && self.rows[1].len() == 1
            && job.design.get("variable_pitch").is_some_and(|v| v == true);
        let mut centers = Vec::new();
        let pitch = if align {
            let fan = self.rows[1].len() as i32;
            let minimum = infill::separation(base, pool, length, fan * f.width);
            let freedom = (f.size + f.width - 2 - (fan - 1) * f.width).max(0);
            let slack = freedom / (copies as i32 - 1).max(1);
            minimum + gap % (slack + 1)
        } else if fill && self.rows[1].len() == 1 {
            let low = infill::separation(base, pool, length, f.width);
            let suggested = low + gap;
            if variable {
                centers = infill::columns(f, base, bays, copies, low, trial)?;
                low
            } else if repeat || trial % 2 == 0 {
                infill::pitch(f, bays, copies, low, suggested, trial, repeat)?
            } else {
                suggested
            }
        } else {
            b.cell.size.0 + gap
        };
        let mut series = Series {
            centers: &centers,
            pitch,
            count: copies,
            axis: None,
        };
        for i in 1..length {
            let shift = P(series.x(i, 0), 0);
            let member = pool.map_or_else(|| base.clone(), |p| p.member(base, i));
            append(&mut b, member, shift)?;
            for (points, source) in rows.iter_mut().zip(&self.rows) {
                points.extend(source.iter().map(|&p| p + shift));
            }
        }
        if paired {
            if let Some(p) = pool {
                p.distribute(&mut b, series)?;
            }
            let seam = if fill {
                infill::seam(f, bays, copies, pitch, trial)?
            } else {
                0
            };
            series.close(&mut b, &mut rows, seam, &f.device.entity)?;
        }
        if job.design.get("opposed_pipes").is_some_and(|v| v == true) {
            let sign = if trial.is_multiple_of(2) { 1 } else { -1 };
            let mut selected = None;
            for dy in [sign, -sign, 0] {
                let mut candidate = b.clone();
                let Some(header) = liquid::join(&mut candidate.cell.board, dy) else {
                    continue;
                };
                if dy != 0
                    && rows::trunk::parallel(
                        &mut candidate.cell.board,
                        "",
                        &BTreeSet::new(),
                        &header.0,
                        &header.1,
                        dy,
                    )
                    .is_none()
                {
                    continue;
                }
                if let Some(p) = pool {
                    if p.connect(&mut candidate, series, (dy == 0).then_some(&header))
                        .is_none()
                    {
                        continue;
                    }
                }
                selected = Some(candidate);
                break;
            }
            b = selected?;
        } else if let Some(p) = pool {
            p.connect(&mut b, series, None)?;
        }
        rails::extend(
            &mut b,
            through,
            series,
            trial,
            job.design.get("parallel_feeds").is_some_and(|v| v == true),
        )?;
        if fill || align {
            let policy = Policy::new(job, trial).ok()?;
            infill::place(
                &mut b, &mut rows, f, job, plan, &policy, series, trial, bays, repeat,
            )?;
        }
        let sides = rows.iter().filter(|row| !row.is_empty()).count();
        let share = 1. / sides as f64;
        let demand = f
            .device
            .inputs_s
            .iter()
            .filter(|(k, _)| k.as_str() != f.item)
            .map(|(k, q)| (k.clone(), q * share))
            .collect::<Rates>();
        for tracks in rows::tracks(plan, &demand, f64::INFINITY, None) {
            let mut staged = b.clone();
            if rows.iter().zip([N, S]).all(|(row, d)| {
                let y = if d == N { -self.outside } else { self.outside };
                row.is_empty()
                    || f.back(&mut staged, job, plan, row, &tracks, y, share, false, d)
                        .is_some()
            }) {
                staged.details = json!({"item":f.item,"count":sides*copies,"receivers":f.device.count,
                    "rate":f.rate*f64::from(f.device.count),"pitch":(!variable).then_some(pitch),"centers":centers,"infill":fill});
                return staged.finish().ok();
            }
        }
        None
    }
}

pub(super) fn bank(
    f: &Face,
    job: &Job,
    plan: &Plan,
    policy: &Policy,
    trial: usize,
    depth: usize,
) -> Option<Block> {
    if !policy.shared || f.width < 3 {
        return None;
    }
    let pool = depth > 2 && job.design.get("share_suppliers").is_some_and(|v| v == true);
    let bays = if job.design.get("infill").is_some_and(|v| v == true) {
        infill::prepare(job, plan, trial)?
    } else {
        Vec::new()
    };
    let single = job.design.get("single_bank").is_some_and(|v| v == true);
    if single
        && (!bays.is_empty()
            || ["opposed_banks", "opposed_pipes"]
                .iter()
                .any(|&k| job.design.get(k).is_some_and(|v| v == true)))
    {
        return None;
    }
    let sides = if single { 1 } else { 2 };
    let mut options = Vec::new();
    let mut seen = BTreeSet::new();
    for fan in [2, 1] {
        if (f.device.count as i32) % (sides * fan) != 0 {
            continue;
        }
        let copies = f.device.count as usize / (sides * fan) as usize;
        let paired = job.design.get("opposed_banks").is_some_and(|v| v == true);
        if paired && (!copies.is_multiple_of(2) || fan > 1 && !bays.is_empty()) {
            continue;
        }
        let members = if paired { copies / 2 } else { copies };
        let amount = 2. * f64::from(fan) * f.rate;
        for g in upstream::candidates(plan, policy, f.step, f.item, amount, 1) {
            if job
                .design
                .get("shared_branches")
                .and_then(Value::as_bool)
                .is_some_and(|v| v != (g.units.len() == 5))
            {
                continue;
            }
            for chain in chains(plan, policy, &g, depth) {
                if !seen.insert((
                    fan,
                    chain.inside,
                    chain.graph.units.iter().map(|u| u.step).collect::<Vec<_>>(),
                )) {
                    continue;
                }
                let mut forms = chain.forms(f, plan, fan);
                if job.design.get("reverse_chain").is_some_and(|v| v == true) {
                    for shape in &mut forms {
                        for p in &mut shape.positions {
                            p.0 = -p.0;
                        }
                        shape.shift = -shape.shift;
                    }
                }
                let transverse = policy.dense && pool && chain.hub.is_some();
                if transverse {
                    // Lateral transfer allows the inner branches to overlap
                    // the supplier's depth. Receiver positions are solved
                    // again for the complete row, so sample distinct cores.
                    let hub = chain.hub?;
                    let inner = chain.inside[1];
                    let mut unique = BTreeSet::new();
                    forms.retain(|v| {
                        let d = v.positions[inner] - v.positions[hub];
                        d.0.abs() > d.1.abs() && unique.insert(v.positions.clone())
                    });
                }
                if chain.inside[0] == chain.inside[1] {
                    let mut unique = BTreeSet::new();
                    forms.retain(|s| unique.insert(s.positions.clone()));
                }
                let chain = if single {
                    let Some(line) = chain.single(&mut forms) else {
                        continue;
                    };
                    line
                } else {
                    chain
                };
                let len = forms.len();
                if len == 0 {
                    continue;
                }
                let budget = if transverse { len } else { len.min(32) };
                for j in 0..budget {
                    let i = if transverse {
                        j
                    } else if j < 16 {
                        (j + trial * 16) % len
                    } else {
                        (j * len / budget + trial) % len
                    };
                    let shape = &forms[i];
                    let Some(docks) = Docks::at(f, shape, fan, chain.graph.outputs) else {
                        continue;
                    };
                    let a = &chain.graph;
                    let ps = &shape.positions;
                    let Some(mut base) = plane::receiving(plan, policy, a, ps, |b| {
                        docks.put(f, &mut b.cell.board, plan, policy, ps)
                    }) else {
                        continue;
                    };
                    f.provision(&mut base, fan as usize);
                    let mut wired = base.clone();
                    let mut allocation = a.clone();
                    if pool {
                        allocation.units[chain.hub?].feed.clear();
                    }
                    if let Some(through) =
                        rails::place(&mut wired.cell.board, &allocation, policy, ps, trial)
                    {
                        for q in 0..2 {
                            let mut unit = wired.clone();
                            let phase = (trial + q) % 4
                                + if job.design.get("opposed_pipes").is_some_and(|v| v == true) {
                                    4 * (1 + trial / 3 % 3)
                                } else {
                                    0
                                };
                            let shared = if pool {
                                let Some(span) = pool::Pool::prepare(
                                    &mut unit, plan, policy, &chain, ps, members, phase,
                                ) else {
                                    continue;
                                };
                                Some(span)
                            } else {
                                if sockets(&mut unit.cell.board, plan, &chain, ps, phase).is_none()
                                {
                                    continue;
                                }
                                None
                            };
                            let Ok(unit) = unit.finish() else { continue };
                            let Some(pads) = crate::synthesis::contact::coverage(&unit, plan)
                            else {
                                continue;
                            };
                            let size = unit.cell.size;
                            let cost = (size.area() + pads as i32 * 2) * copies as i32;
                            options.push((
                                cost,
                                unit,
                                Docks {
                                    rows: docks.rows.clone(),
                                    outside: docks.outside,
                                },
                                copies,
                                through.clone(),
                                shared,
                            ));
                        }
                    }
                    if pool || single || trial % 3 == 1 {
                        continue;
                    }
                    for j in 0..2 {
                        let Some(unit) =
                            plane::ingress(base.clone(), plan, policy, a, ps, (trial + j) % 4)
                        else {
                            continue;
                        };
                        let size = unit.cell.size;
                        let cost =
                            (size.area() + unit.cell.inputs.len() as i32 * size.1) * copies as i32;
                        options.push((
                            cost,
                            unit,
                            Docks {
                                rows: docks.rows.clone(),
                                outside: docks.outside,
                            },
                            copies,
                            vec![],
                            None,
                        ));
                    }
                }
            }
        }
    }
    options.sort_by_key(|v| v.0);
    let rank = trial % options.len().clamp(1, 6);
    let refine = job.design.get("shared_branches").is_some_and(|v| v == true)
        || job.design.get("infill").is_some_and(|v| v == true)
        || job.design.get("parallel_feeds").is_some_and(|v| v == true);
    let mut fallback = None;
    let mut seen = BTreeSet::new();
    let repeating = job.design.get("repeat_bays").is_some_and(|v| v == true);
    for j in 0..options.len() {
        let (_, base, docks, copies, through, pool) = &options[(j + rank) % options.len()];
        if repeating && docks.rows[0].len() != 1 {
            continue;
        }
        let Some(unit) = docks.row(
            f,
            job,
            plan,
            base,
            *copies,
            (trial % 3) as i32,
            through,
            pool.as_ref(),
            trial,
            &bays,
            repeating,
        ) else {
            continue;
        };
        if !refine || crate::synthesis::contact::coverage(&unit, plan).is_some() {
            return Some(unit);
        }
        // Presses, through belts and neighbouring consumers can occupy the
        // same pads. Compare the assembled row after those claims are known.
        let b = &unit.cell.board;
        let signature = (
            b.occ.keys().copied().collect::<Vec<_>>(),
            b.reserved.clone(),
            b.faces.clone(),
        );
        if !seen.insert(signature) {
            continue;
        }
        let Some((board, size, offset)) = crate::synthesis::contact::staging(&unit) else {
            continue;
        };
        let rank = crate::towers::outlook(&board, size, plan, &unit.cell, offset);
        if fallback.as_ref().is_none_or(|(best, _)| rank < *best) {
            fallback = Some((rank, unit));
        }
    }
    fallback.map(|(_, unit)| unit)
}

fn sockets(b: &mut Board, plan: &Plan, chain: &Chain, ps: &[P], trial: usize) -> Option<()> {
    use crate::geometry::oriented_sockets;
    let opposed = trial / 4;
    let trial = trial % 4;
    for (i, u) in chain.graph.units.iter().enumerate() {
        if u.fluids.is_empty() || chain.hub == Some(i) && b.get(ps[i]).is_none() {
            continue;
        }
        if u.fluids.len() != 1 {
            return None;
        }
        let (fluid, _) = u.fluids.first_key_value()?;
        let op = &plan.processes[u.step];
        let m = &data().machines[&op.machine];
        let p = ps[i];
        let normal = if p.1 > 0 { N } else { S };
        let paired = opposed != 0 && chain.along.contains(&i);
        let preferred = if paired || chain.inside.contains(&i) {
            normal
        } else if i < chain.graph.outputs && opposed > 1 {
            if opposed == 2 {
                normal
            } else {
                normal ^ 2
            }
        } else if Some(i) == chain.hub {
            if p.0 >= ps[chain.inside[0]].0 {
                E
            } else {
                W
            }
        } else {
            let outward = if ps[chain.along[0]].0 > ps[0].0 { E } else { W };
            if i < chain.graph.outputs {
                outward ^ 2
            } else {
                outward
            }
        };
        let mut offers = Vec::new();
        for d in 0..4 {
            for mirror in [false, true] {
                if mirror && !m.use_mirroring {
                    continue;
                }
                let all = oriented_sockets(&op.machine, &op.recipe, d, mirror).ok()?;
                if all.iter().any(|f| {
                    b.openings
                        .get(&(p + P(f.dx, f.dy)))
                        .is_some_and(|k| k != &f.fluid)
                }) {
                    continue;
                }
                for f in all.iter().filter(|f| f.inlet && f.fluid == *fluid) {
                    let tap = p + P(f.dx, f.dy);
                    if b.reserved.contains(&tap)
                        || b.get(tap).is_some()
                            && !b.pipes.get(fluid).is_some_and(|q| q.contains(&tap))
                    {
                        continue;
                    }
                    if tap
                        .neighbors()
                        .iter()
                        .any(|q| b.pipes.iter().any(|(k, ps)| k != fluid && ps.contains(q)))
                    {
                        continue;
                    }
                    let free = tap
                        .neighbors()
                        .iter()
                        .filter(|&&q| b.get(q).is_none() && !b.reserved.contains(&q))
                        .count();
                    if free == 0 {
                        continue;
                    }
                    let align = if (opposed == 0 || i >= 2) && trial % 2 == 0 {
                        tap.1.abs()
                    } else {
                        -tap.1.abs()
                    };
                    let distribution = if paired { p.0 - tap.0 } else { 0 };
                    let score = (
                        f.direction != preferred,
                        distribution,
                        if trial < 2 { 0 } else { 4 - free },
                        align,
                        !f.primary,
                    );
                    offers.push((score, d, mirror, tap, f.direction));
                }
            }
        }
        let (_, d, mirror, tap, direction) = offers.into_iter().min_by_key(|v| v.0)?;
        let id = b.occ[&p];
        b.entities[id].d = d;
        if mirror {
            b.entities[id].attrs["mirror"] = json!(true);
        }
        for s in oriented_sockets(&op.machine, &op.recipe, d, mirror).ok()? {
            b.openings.insert(p + P(s.dx, s.dy), s.fluid);
        }
        b.pipe(tap, fluid).ok()?;
        b.faces.push((tap, direction, fluid.clone()));
    }
    Some(())
}
