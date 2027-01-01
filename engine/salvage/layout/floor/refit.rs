//! Resolve both coordinates of a cell in one decision. A tap opposite a
//! long building can clear its corner by moving one row across the edge.
//! The router assigns fresh beacon footprints to the resulting placement.
use super::*;
use crate::solver::finite::{Model, BLOCKED, WIDTH};

struct Body {
    lo: P,
    hi: P,
    points: BTreeSet<P>,
    faces: BTreeMap<(P, u8), usize>,
    outlets: Vec<(P, P)>,
    service_cost: i32,
    pad_mask: Vec<bool>,
    contacts: Vec<P>,
}

impl Body {
    fn of(s: &Shape) -> Self {
        let tiles = s.solid.iter().chain(&s.clear).copied().collect::<Vec<_>>();
        let (lo, hi) = frame(&tiles);
        let faces = s.sockets.iter().map(|&(p, d, k)| ((p, d), k)).collect();
        Self {
            lo,
            hi,
            points: tiles.into_iter().collect(),
            faces,
            outlets: Vec::new(),
            service_cost: 0,
            pad_mask: Vec::new(),
            contacts: Vec::new(),
        }
    }

    fn mounted(s: &Shape, c: &crate::cell::Cell, shift: P) -> Self {
        let mut b = Self::of(s);
        b.lo = b.lo + shift;
        b.hi = b.hi + shift;
        b.points = b.points.into_iter().map(|p| p + shift).collect();
        b.faces = b
            .faces
            .into_iter()
            .map(|((p, d), k)| ((p + shift, d), k))
            .collect();
        for &(p, d, _) in &c.board.faces {
            let q = (p + shift).step(d, 1);
            if !b.points.contains(&q) {
                b.outlets.push((p + shift, q));
            }
        }
        b
    }

    // Expanding the equipment by one tile turns each 3×3 pad query
    // into a single lookup. Each client contributes its own contacts, so
    // obstructing a shared site affects all receivers within reach.
    fn index_pads(&mut self) {
        let span = self.hi - self.lo + P(2, 2);
        let origin = self.lo - P(1, 1);
        self.pad_mask.resize(span.area() as usize, false);
        for &p in &self.points {
            for q in square(p - origin, 3) {
                self.pad_mask[q.index(span.0)] = true;
            }
        }
    }

    fn support(&mut self, plan: &Plan, cell: &crate::cell::Cell, shift: P) {
        self.index_pads();
        let r = data().beacon.reach + 1;
        for work in &cell.services {
            let Some(op) = plan.processes.get(work.step) else {
                continue;
            };
            if !op.beacons || op.capacity(0) * work.centers.len() as f64 >= work.required {
                continue;
            }
            for &p in &work.centers {
                let Some(e) = cell.board.get(p) else { continue };
                let lo = p + shift - P(e.size.0 / 2, e.size.1 / 2);
                for q in rect(lo - P(r, r), lo + e.size + P(r, r)) {
                    if !self.obstructs(q) {
                        self.contacts.push(q);
                    }
                }
            }
        }
    }

    fn obstructs(&self, p: P) -> bool {
        let q = p - self.lo + P(1, 1);
        let span = self.hi - self.lo + P(2, 2);
        q.inside(span) && self.pad_mask[q.index(span.0)]
    }

    fn interrupted(&self, other: &Self, d: P) -> i32 {
        self.contacts
            .iter()
            .filter(|&&p| other.obstructs(p - d))
            .count() as i32
    }

    fn exposure(&self, other: &Self, d: P) -> i32 {
        self.outlets
            .iter()
            .filter(|&&(tap, face)| {
                other.points.contains(&(face - d))
                    && !other
                        .outlets
                        .iter()
                        .any(|&(a, z)| a + d == face && z + d == tap)
            })
            .count() as i32
    }
    fn fits(&self, offset: P, mask: &[Slot], size: P, right: i32) -> bool {
        let a = offset + self.lo;
        let z = offset + self.hi;
        if a.0 < 1 || a.1 < 0 || z.0 > right || z.1 > size.1 {
            return false;
        }
        if self.points.iter().any(|&q| {
            let s = mask[(offset + q).index(size.0)];
            s.solid != 0 || s.clear != 0
        }) {
            return false;
        }
        self.faces.iter().all(|(&(p, d), &k)| {
            let q = (p + offset).step(d, 1);
            if !q.inside(size) {
                return true;
            }
            let item = mask[q.index(size.0)].liquid[(d ^ 2) as usize];
            item == 0 || item == k
        })
    }
    fn compatible(&self, next: &Self, relative: P) -> bool {
        let a = relative + next.lo;
        let z = relative + next.hi;
        if a.0 > self.hi.0 || a.1 > self.hi.1 || z.0 < self.lo.0 || z.1 < self.lo.1 {
            return true;
        }
        if self.points.len() < next.points.len() {
            if self
                .points
                .iter()
                .any(|&p| next.points.contains(&(p - relative)))
            {
                return false;
            }
        } else if next
            .points
            .iter()
            .any(|&p| self.points.contains(&(p + relative)))
        {
            return false;
        }
        self.faces.iter().all(|(&(p, d), k)| {
            next.faces
                .get(&(p.step(d, 1) - relative, d ^ 2))
                .is_none_or(|name| k == name)
        })
    }
}

#[derive(Clone, Copy)]
struct Pose {
    at: P,
    turn: usize,
}

fn solve(
    variants: &[Vec<Body>],
    fixed: &[Slot],
    size: P,
    offsets: &[P],
    cut: i32,
    choice: usize,
    reach: i32,
) -> Option<Vec<Pose>> {
    if variants.is_empty() || variants.len() != offsets.len() || cut <= 0 {
        return None;
    }
    let end = variants
        .iter()
        .zip(offsets)
        .map(|(options, p)| p.0 + options[0].hi.0)
        .max()?;
    let right = end - cut;
    if right <= 1 {
        return None;
    }
    let dx = (cut + 2).min(WIDTH as i32 - 1);
    let mut model = Model::default();
    let mut domains = Vec::new();
    let band = variants.iter().map(|v| v[0].hi.0 - v[0].lo.0).max()?;
    let width = band * reach.clamp(0, 4);
    let vertical = if width == 0 { 3 } else { 6 };
    for (options, &at) in variants.iter().zip(offsets) {
        let mut candidates = Vec::new();
        let outside = |body: &Body, at: P| {
            body.contacts
                .iter()
                .filter(|&&p| {
                    let center = at + p;
                    center.0 <= 1
                        || center.1 < 1
                        || center.0 + 1 >= right.min(size.0)
                        || center.1 + 1 >= size.1
                        || square(center, 3).any(|tile| {
                            let s = fixed[tile.index(size.0)];
                            s.solid > 0 || s.clear > 0
                        })
                })
                .count() as i32
        };
        let previous = outside(&options[0], at);
        let slack = end - (at.0 + options[0].hi.0);
        let near = slack <= cut + band + dx + width;
        // A displacement field lets rigid neighbours yield together. A
        // short edge displacement can otherwise cost less than preserving
        // the service strip between a row and the consumers behind it.
        let shift = if width > 0 {
            ((width - slack).max(0) * cut + width / 2) / width
        } else {
            0
        };
        for (turn, body) in options.iter().enumerate() {
            let span = body.hi - body.lo;
            for p in rect(at - P(dx, vertical), at + P(1, vertical + 1)) {
                let same = p == at && turn == 0;
                if !near && !same {
                    continue;
                }
                if p.0 + body.hi.0 > right || (!same && !body.fits(p, fixed, size, right)) {
                    continue;
                }
                let delta = p - at;
                let released = (options[0].hi.0 - body.hi.0).max(0);
                let advance = (shift - released).max(0);
                let travel = (delta.0 + advance).abs() * span.1 + delta.1.abs() * span.0;
                let side = if choice % 2 == 0 {
                    delta.1.max(0)
                } else {
                    (-delta.1).max(0)
                };
                let fringe = if same {
                    0
                } else {
                    body.points
                        .iter()
                        .filter(|&&u| fixed[(p + u).index(size.0)].fringe > 0)
                        .count() as i32
                };
                let edge_loss = if width > 0 {
                    let a = p + body.lo;
                    let z = p + body.hi;
                    let before = (at.1 + options[0].lo.1)
                        .min(size.1 - at.1 - options[0].hi.1)
                        .min(3);
                    (before - a.1.min(size.1 - z.1)).max(0) * span.0
                } else {
                    0
                };
                let cost = 4 * travel
                    + side
                    + fringe
                    + i32::from(turn != 0) * span.0
                    + 8 * edge_loss
                    + (outside(body, p) - previous).max(0)
                    + body.service_cost;
                candidates.push((cost, turn, p));
            }
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_unstable();
        if width > 0 && candidates.len() > WIDTH {
            // Keep a representative of each reachable orientation and
            // horizontal offset before filling the mask with nearby poses.
            let mut seen = BTreeSet::new();
            let mut alternatives = Vec::new();
            candidates.retain(|&pose| {
                if seen.insert((pose.1, pose.2 .0)) {
                    true
                } else {
                    alternatives.push(pose);
                    false
                }
            });
            candidates.extend(alternatives);
        }
        candidates.truncate(WIDTH);
        model.variable(candidates.iter().map(|q| q.0).collect());
        domains.push(
            candidates
                .into_iter()
                .map(|(_, turn, at)| Pose { at, turn })
                .collect::<Vec<_>>(),
        );
    }
    for (i, row) in domains.iter().enumerate() {
        for (j, col) in domains.iter().enumerate().take(i) {
            let start = offsets[j] - offsets[i];
            let halo = if width > 0 {
                data().beacon.reach + 2
            } else {
                0
            };
            let reach = P(dx + halo, vertical * 2 + halo);
            let near = variants[i].iter().any(|a| {
                variants[j].iter().any(|b| {
                    let dist = start + b.lo - a.hi;
                    let rev = a.lo - start - b.hi;
                    dist.0 <= reach.0 && dist.1 <= reach.1 && rev.0 <= reach.0 && rev.1 <= reach.1
                })
            });
            if !near {
                continue;
            }
            let mut prices = Vec::with_capacity(row.len() * col.len());
            let mut seen = BTreeMap::new();
            let first = &variants[i][0];
            let second = &variants[j][0];
            let reference =
                first.interrupted(second, start) + second.interrupted(first, P::default() - start);
            let before =
                first.exposure(second, start) + second.exposure(first, P::default() - start);
            for x in row {
                for y in col {
                    let d = y.at - x.at;
                    let price = *seen.entry((d, x.turn, y.turn)).or_insert_with(|| {
                        if d == start && x.turn == 0 && y.turn == 0 {
                            return 0;
                        }
                        let a = &variants[i][x.turn];
                        let b = &variants[j][y.turn];
                        if !a.compatible(b, d) {
                            return BLOCKED;
                        }
                        let blocked = a.exposure(b, d) + b.exposure(a, P::default() - d);
                        let lost = a.interrupted(b, d) + b.interrupted(a, P::default() - d);
                        (blocked - before).max(0) * 32 + (lost - reference).max(0)
                    });
                    prices.push(price);
                }
            }
            model.pair(i, j, prices);
        }
    }
    let mut result = model.project(choice + 1, 4096, domains.len());
    if width > 0 && !result.exhausted {
        let (_, extra) = model.relax(&result.ranked, choice as u32, domains.len());
        result.ranked.extend(extra);
        result.ranked.sort_unstable();
        result.ranked.dedup_by(|a, b| a.values == b.values);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("FBG_TRACE_REFIT").is_some() {
        eprintln!(
            "boundary {right} cut {cut} reach {reach} poses {} visited {} complete {}",
            result.ranked.len(),
            result.visited,
            result.exhausted
        );
    }
    let assignment = result
        .ranked
        .get(choice)
        .or_else(|| result.ranked.first())?;
    Some(
        domains
            .iter()
            .zip(&assignment.values)
            .map(|(row, &index)| row[index])
            .collect(),
    )
}

/// A shorter row frees tiles but may need additional beacon contacts.
/// Compare marginal contact area before the joint coverage allocator
/// checks the actual sites, shared pads and inserter capacities.
fn service_cost(plan: &Plan, block: &crate::synthesis::Block, count: usize) -> Option<i32> {
    let [work] = block.cell.services.as_slice() else {
        return None;
    };
    let op = plan.processes.get(work.step)?;
    let hits = |n: usize| {
        let limit = if op.beacons {
            data().beacon.profile.len()
        } else {
            0
        };
        let towers =
            (0..=limit).find(|&k| op.capacity(k) * n as f64 + crate::plan::EPS >= work.required)?;
        i32::try_from(towers * n).ok()
    };
    let extra = hits(count)? - hits(work.centers.len())?;
    Some(extra.max(0) * 9)
}

pub(super) fn tighten(
    job: &Job,
    plan: &Plan,
    trial: usize,
    g: &mut Graph,
    placement: &mut Placement,
    ends: &[(usize, usize)],
    shapes: &mut [Shape],
    grid: &[Slot],
    size: P,
    offsets: &mut [P],
    cut: i32,
    choice: usize,
    reach: i32,
) -> Option<P> {
    let mut fixed = grid.to_vec();
    let mut variants = Vec::new();
    let mut swaps = BTreeMap::new();
    for (i, (s, &at)) in shapes.iter().zip(offsets.iter()).enumerate() {
        s.write(&mut fixed, size, at, -1);
        let block = &g.blocks[i];
        let mut bodies = vec![Body::mounted(s, &block.cell, P::default())];
        if reach > 0 {
            bodies[0].support(plan, &block.cell, P::default());
        }
        let mut install = |other: crate::synthesis::Block, turn: bool, service_cost: i32| {
            let c = &other.cell;
            let old = &block.cell;
            let origin = placement.offsets[i];
            if c.inputs.len() != old.inputs.len()
                || c.outputs.len() != old.outputs.len()
                || placement.links.iter().zip(ends).any(|(link, &(from, to))| {
                    from == i && !old.outputs.iter().any(|f| f.pin.shift(origin) == link.from)
                        || to == i && !old.inputs.iter().any(|f| f.pin.shift(origin) == link.to)
                })
            {
                return;
            }
            let free = c
                .inputs
                .iter()
                .map(|f| f.pin.before())
                .chain(c.outputs.iter().map(|f| f.pin.next()));
            let shape = Shape::new(&c.board, free, std::iter::empty());
            let delta = if turn { s.lo - shape.lo } else { P::default() };
            let key = (i, bodies.len());
            let mut body = Body::mounted(&shape, c, delta);
            body.service_cost = service_cost;
            if reach > 0 {
                body.support(plan, c, delta);
            }
            bodies.push(body);
            swaps.insert(key, (other, shape, delta));
        };
        if block.kind == "row" {
            if let Some(cell) = crate::placement::orientation::exchange(&block.cell) {
                let mut next = block.clone();
                next.cell = cell;
                install(next, false, 0);
            }
            if reach > 1 && block.cell.count > 1 && !job.design.contains_key("machine_counts") {
                let count = block.cell.count - 1;
                if let Some(cost) = service_cost(plan, block, count) {
                    if let Some(next) = crate::synthesis::resized(job, plan, trial, block, count) {
                        install(next, true, cost);
                    }
                }
            }
        }
        if matches!(block.kind, "row" | "fluid")
            && !block.cell.board.faces.is_empty()
            && block
                .cell
                .services
                .iter()
                .map(|v| v.centers.len())
                .sum::<usize>()
                == 1
        {
            for rotation in 1..=3 {
                if let Some(other) = crate::placement::joint::variant(block, rotation) {
                    install(other, true, 0);
                }
            }
        }
        variants.push(bodies);
    }
    let poses = solve(&variants, &fixed, size, offsets, cut, choice, reach)?;
    for (i, pose) in poses.into_iter().enumerate() {
        offsets[i] = pose.at;
        if pose.turn == 0 {
            continue;
        }
        let (other, shape, delta) = swaps.remove(&(i, pose.turn))?;
        let original = &g.blocks[i].cell;
        for (link, &(from, to)) in placement.links.iter_mut().zip(ends) {
            let at = placement.offsets[i];
            if to == i {
                for (a, b) in original.inputs.iter().zip(&other.cell.inputs) {
                    if link.to == a.pin.shift(at) {
                        link.to = b.pin.shift(at);
                        break;
                    }
                }
            }
            if from == i {
                for (a, b) in original.outputs.iter().zip(&other.cell.outputs) {
                    if link.from == a.pin.shift(at) {
                        link.from = b.pin.shift(at);
                        break;
                    }
                }
            }
        }
        g.blocks[i] = other;
        offsets[i] = offsets[i] + delta;
        shapes[i] = shape;
    }
    Some(P::default())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pad_projection_respects_corners_and_shared_clients() -> Answer<()> {
        let mut b = Board::default();
        b.belt(P(-3, 1), E)?;
        b.belt(P(1, 2), E)?;
        let shape = Shape::new(&b, [P(0, -2)].into_iter(), std::iter::empty());
        let mut fixed = Body::of(&shape);
        fixed.index_pads();
        let mut owner = Body::of(&shape);
        for p in rect(P(-7, -5), P(6, 6)) {
            assert_eq!(
                fixed.obstructs(p),
                square(p, 3).any(|v| fixed.points.contains(&v))
            );
        }
        owner.contacts = vec![P(-4, 0), P(-4, 0), P(0, 0)];
        assert_eq!(owner.interrupted(&fixed, P(0, 0)), 2);
        assert_eq!(owner.interrupted(&fixed, P(0, 2)), 1);
        Ok(())
    }

    #[test]
    fn a_corner_can_be_cleared_on_the_other_axis() {
        let size = P(12, 9);
        let mut mask = vec![Slot::default(); size.area() as usize];
        for y in 0..9 {
            for x in 0..5 {
                mask[P(x, y).index(size.0)].solid = 1;
            }
        }
        let mut post = Board::default();
        post.add("assembling-machine-2", P(1, 1), N, json!({}))
            .unwrap();
        let mut tap = Board::default();
        tap.belt(P(0, 0), E).unwrap();
        tap.belt(P(1, 0), E).unwrap();
        let shapes = [
            Shape::new(&post, std::iter::empty(), std::iter::empty()),
            Shape::new(&tap, std::iter::empty(), std::iter::empty()),
        ];
        let mut offsets = [P(5, 1), P(8, 3)];
        let bodies = shapes.map(|s| vec![Body::of(&s)]);
        let choices = solve(&bodies, &mask, size, &offsets, 2, 0, 0).unwrap();
        for (at, pose) in offsets.iter_mut().zip(choices) {
            *at = pose.at;
        }
        assert_eq!(offsets, [P(5, 1), P(6, 4)]);
    }
}
