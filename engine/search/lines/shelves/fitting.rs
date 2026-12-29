//! A production strip can run along either axis. Each strip keeps a
//! common service pitch while the order and the feed direction of its
//! cells are independent of the input and output edges of the plant.
use super::*;

#[derive(Clone, Copy, Debug)]
struct Part {
    id: usize,
    length: i32,
}

#[derive(Clone)]
struct Strip {
    parts: Vec<Part>,
    used: i32,
}

impl Strip {
    fn from_iter(parts: impl Iterator<Item = Part>, gap: i32) -> Self {
        let parts = parts.collect::<Vec<_>>();
        let used = parts.iter().map(|p| p.length).sum::<i32>()
            + gap * parts.len().saturating_sub(1) as i32;
        Self { parts, used }
    }
}

struct Cells {
    graph: Graph,
    parts: Vec<Part>,
    thickness: i32,
    turnable: bool,
}

impl Cells {
    fn build(cfg: &Job, plan: &Plan, round: usize) -> Option<Self> {
        let mut graph = synthesis::lower(cfg, plan, round).ok()?;
        crate::discharge::stage(&mut graph, cfg, plan).ok()?;
        let order = placement::Outline::prepare(cfg, plan, &mut graph.clone(), round).ok()?;
        if !(2..=24).contains(&order.order().len()) {
            return None;
        }
        let thickness = graph.blocks[order.order()[0]].cell.size.1;
        let mut parts = Vec::new();
        let mut turnable = true;
        for &id in order.order() {
            let b = &graph.blocks[id];
            if b.cell.size.1 != thickness || b.cell.services.is_empty() || b.cell.size.0 < 1 {
                return None;
            }
            turnable &= placement::joint::variant(b, 1)
                .is_some_and(|rot| rot.cell.size == P(thickness, b.cell.size.0));
            parts.push(Part {
                id,
                length: b.cell.size.0,
            });
        }
        Some(Self {
            graph,
            parts,
            thickness,
            turnable,
        })
    }
}

fn pairs(parts: &[Part], gap: i32) -> Vec<Vec<Strip>> {
    if parts.len() > 12 {
        return Vec::new();
    }
    let mut masks = Vec::new();
    let total = parts.iter().map(|p| p.length).sum::<i32>();
    for mask in 1..(1usize << (parts.len() - 1)) {
        let used = parts
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, p)| p.length)
            .sum::<i32>();
        masks.push(((total - 2 * used).abs(), mask));
    }
    masks.sort_unstable();
    let mut result = Vec::new();
    for (_, mask) in masks.into_iter().take(2) {
        let take = |chosen: bool| {
            Strip::from_iter(
                parts
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| (mask & (1 << i) != 0) == chosen)
                    .map(|(_, p)| *p),
                gap,
            )
        };
        let mut rows = vec![take(false), take(true)];
        result.push(rows.clone());
        rows.reverse();
        result.push(rows);
    }
    result
}

/// Fit each cell in the strip with least residual space. Visiting the
/// longer cells first and visiting neighbours first give different cuts.
fn pack(parts: &[Part], span: i32, gap: i32, longest: bool) -> Vec<Strip> {
    let mut order = parts.to_vec();
    if longest {
        order.sort_by_key(|p| std::cmp::Reverse(p.length));
    }
    let mut rows: Vec<Strip> = Vec::new();
    for part in order {
        if part.length > span {
            return Vec::new();
        }
        let best = rows
            .iter_mut()
            .filter(|r| r.used + gap + part.length <= span)
            .max_by_key(|r| r.used);
        match best {
            Some(r) => {
                r.used += gap + part.length;
                r.parts.push(part);
            }
            None => rows.push(Strip {
                parts: vec![part],
                used: part.length,
            }),
        }
    }
    rows
}

#[derive(Clone, Copy)]
struct Frame {
    vertical: bool,
    pitch: i32,
    thickness: i32,
    gap: i32,
    along: i32,
    across: i32,
}

impl Frame {
    fn place(&self, rows: &[Strip], phase: u8, align: i32) -> Proposal {
        let length = rows.iter().map(|r| r.used).max().unwrap();
        let cross =
            (self.pitch + self.thickness) * rows.len() as i32 - self.pitch + 2 * self.across;
        let edge = length + 2 * self.along;
        let size = if self.vertical {
            P(cross + 2, edge)
        } else {
            P(edge + 2, cross)
        };
        let mut changes = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let reverse = (phase & (1 << (i % 2))) != 0;
            let code = if self.vertical {
                if reverse {
                    3
                } else {
                    1
                }
            } else if reverse {
                2
            } else {
                0
            };
            let offset = self.along + (length - r.used) * align / 2;
            let v = self.across + (self.pitch + self.thickness) * i as i32;
            let mut cursor = 0;
            for part in &r.parts {
                let u = offset
                    + if reverse {
                        r.used - cursor - part.length
                    } else {
                        cursor
                    };
                let at = if self.vertical {
                    P(1 + v, u)
                } else {
                    P(1 + u, v)
                };
                changes.push(Move {
                    id: part.id,
                    code,
                    at,
                });
                cursor += part.length + self.gap;
            }
        }
        changes.sort_by_key(|m| m.id);
        Proposal {
            size,
            changes,
            pads: Vec::new(),
            cost: 0,
        }
    }
}

fn margin(cap: Option<i32>, used: i32, pitch: i32) -> i32 {
    cap.map_or(pitch, |cap| ((cap - used) / 2).clamp(1, pitch))
}
fn frames(cells: &Cells, cfg: &Job, vertical: bool, budget: usize) -> Vec<Proposal> {
    let pitch = dimensions(BEACON, N).0;
    let (length_limit, cross_limit) = if vertical {
        (cfg.max_interface, cfg.max_depth)
    } else {
        (cfg.max_depth, cfg.max_interface)
    };
    let Some(bound) = cross_limit.or(length_limit) else {
        return Vec::new();
    };
    if bound < 1 || (vertical && !cells.turnable) {
        return Vec::new();
    }
    let mut distinct = BTreeSet::new();
    let mut groups = BTreeMap::<(usize, bool), Vec<Proposal>>::new();
    for gap in [1, 2] {
        let mut packs = Vec::new();
        let total = cells.parts.iter().map(|p| p.length + gap).sum::<i32>() - gap;
        if vertical {
            packs.extend(pairs(&cells.parts, gap));
        }
        let minimum = cells.parts.iter().map(|p| p.length).max().unwrap();
        let cap = length_limit.map_or(total, |n| (n - 2 * pitch).max(minimum).min(total));
        if cap >= minimum {
            for longest in [false, true] {
                let mut rows = pack(&cells.parts, cap, gap, longest);
                packs.push(rows.clone());
                rows.reverse();
                packs.push(rows);
            }
        }
        // The crosswise budget determines the available strip count.
        if let Some(width) = cross_limit {
            let count =
                ((width - pitch) / (pitch + cells.thickness)).clamp(1, cells.parts.len() as i32);
            if count > 2 {
                let mut left = ((total + gap + count - 1) / count - gap).max(minimum);
                let mut right = total;
                while left < right {
                    let mid = left + (right - left) / 2;
                    let test = pack(&cells.parts, mid, gap, true);
                    if test.len() as i32 > count {
                        left = mid + 1;
                    } else {
                        right = mid;
                    }
                }
                packs.push(pack(&cells.parts, left, gap, true));
            }
        }
        for strips in packs {
            if strips.is_empty() {
                continue;
            }
            let cross = (cells.thickness + pitch) * strips.len() as i32 - pitch;
            let length = strips.iter().map(|v| v.used).max().unwrap();
            if cross_limit.is_some_and(|c| cross > c + pitch)
                || length_limit.is_some_and(|c| length > c + pitch)
            {
                continue;
            }
            let frame = Frame {
                vertical,
                thickness: cells.thickness,
                pitch,
                gap,
                along: margin(length_limit, length, pitch),
                across: margin(cross_limit, cross, pitch),
            };
            let phases = if cells.turnable {
                &[3, 0, 1, 2][..]
            } else {
                &[0][..]
            };
            for &phase in phases {
                for align in if vertical { &[0][..] } else { &[0, 1, 2][..] } {
                    let sizes = [
                        frame,
                        Frame {
                            across: pitch,
                            along: pitch,
                            ..frame
                        },
                    ];
                    for (natural, f) in sizes.into_iter().enumerate() {
                        let p = f.place(&strips, phase, *align);
                        if distinct.insert((p.size, p.changes.clone())) {
                            groups
                                .entry((strips.len(), natural > 0))
                                .or_default()
                                .push(p);
                        }
                    }
                }
            }
        }
    }
    let mut all = Vec::new();
    for ((_, natural), mut group) in groups {
        group.sort_by_key(|p| {
            let x = p.size.0 - 2;
            let y = p.size.1;
            let over = cfg
                .max_depth
                .map_or(0, |v| (x - v).max(0))
                .max(cfg.max_interface.map_or(0, |v| (y - v).max(0)));
            (over, i64::from(x) * i64::from(y))
        });
        all.extend(
            group
                .into_iter()
                .take(if natural { budget.div_ceil(2) } else { budget }),
        );
    }
    all
}

#[derive(Default)]
struct Pool {
    tested: usize,
    seen: BTreeSet<u64>,
    groups: BTreeMap<(bool, usize), Vec<(i64, Job)>>,
}

impl Pool {
    fn add(
        &mut self,
        cfg: &Job,
        plan: &Plan,
        cells: &Cells,
        round: usize,
        vertical: bool,
        steps: usize,
    ) {
        let offers = frames(cells, cfg, vertical, steps.saturating_mul(4));
        for p in offers {
            self.tested += 1;
            if let Some((score, job)) =
                screen(cfg, plan, &cells.graph, round, &p, Some(&mut self.seen))
            {
                let w = p.size.0 - 2;
                let h = p.size.1;
                let excess = cfg
                    .max_depth
                    .map_or(0, |n| i64::from((w - n).max(0)) * i64::from(h))
                    + cfg
                        .max_interface
                        .map_or(0, |n| i64::from((h - n).max(0)) * i64::from(w));
                self.groups
                    .entry((vertical, (if vertical { w } else { h }) as usize))
                    .or_default()
                    .push((score + 4 * excess, job));
            }
        }
    }

    fn finish(self, budget: usize) -> (Vec<Job>, usize) {
        let mut ranked = Vec::new();
        for (_, mut group) in self.groups {
            group.sort_by_key(|r| r.0);
            for (i, (score, cfg)) in group.into_iter().take(budget).enumerate() {
                ranked.push((score, i, cfg));
            }
        }
        // Keep alternative strip counts near the head of the queue. Every
        // shortlisted shape still has to realise all of its connections.
        ranked.sort_by_key(|(score, i, cfg)| {
            let size = &cfg.floor["assignment"]["size"];
            let x = size[0].as_i64().unwrap() - 2;
            let y = size[1].as_i64().unwrap();
            let fits = cfg.max_depth.is_none_or(|cap| x <= i64::from(cap))
                && cfg.max_interface.is_none_or(|cap| y <= i64::from(cap));
            let rank = score + score * (*i as i64) / 5;
            (usize::from(!fits || *i > 0), rank)
        });
        (
            ranked.into_iter().take(budget).map(|r| r.2).collect(),
            self.tested,
        )
    }
}
pub(in crate::search) fn offers(job: &Job, plan: &Plan, round: usize) -> Option<(Vec<Job>, usize)> {
    if (job.max_depth.is_none() && job.max_interface.is_none())
        || !job.beacons
        || job.recycle_overflow
        || !plan.recycle_s.is_empty()
        || !plan.fluid_void_s.is_empty()
        || data().heating.contains(&plan.surface)
        || !crate::search::population::enabled(job, plan)
    {
        return None;
    }
    let pitch = dimensions(BEACON, N).0;
    let surface = job.for_surface(&plan.surface);
    let budget = job.joint_search_steps.unwrap_or(6);
    let chain = contact(plan);
    let solve = || -> Answer<_> {
        let mut pool = Pool::default();
        for direct in [true, false] {
            let contact = chain.map(|(w, r, s, period)| {
                (
                    w,
                    r,
                    s,
                    if round % 2 == 0 {
                        crate::weave::Front::MOST_JOINED
                    } else {
                        period
                    },
                )
            });
            let mut cfg = seeded(&surface, round, contact, direct);
            if round % 3 == 1 {
                cfg.design.insert("feed_mode".into(), json!("counter"));
            }
            if round % 3 == 2 && !direct {
                cfg.design.remove("choices");
            }
            let demand = design_plan(&cfg, plan);
            let Some(cells) = Cells::build(&cfg, &demand, round) else {
                continue;
            };
            if job.max_depth.is_some() {
                pool.add(&cfg, &demand, &cells, round, true, budget);
            }
            if job.max_interface.is_some() {
                pool.add(&cfg, &demand, &cells, round, false, budget);
            }
            if let Some(depth) = job.max_depth {
                let mut seen = Vec::new();
                for extent in [depth - 2 * pitch, depth - pitch, depth] {
                    let mut split = cfg.clone();
                    if !placement::adaptive::split(&mut split, &cells.graph, extent) {
                        if job.max_interface.is_none()
                            && extent > 0
                            && cells.parts.iter().all(|p| p.length <= extent)
                        {
                            pool.add(&cfg, &demand, &cells, round, false, budget);
                            break;
                        }
                        continue;
                    }
                    if seen.contains(&split.design) {
                        continue;
                    }
                    seen.push(split.design.clone());
                    let demand = design_plan(&split, plan);
                    if let Some(divided) = Cells::build(&split, &demand, round) {
                        pool.add(&split, &demand, &divided, round, false, budget);
                    }
                }
            }
        }
        Ok(pool.finish(budget))
    };
    job.inserters
        .scope(|| {
            job.quality
                .build(job.modules, || crate::inserters::dispatch(job, plan, solve))
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parts() -> Vec<Part> {
        [12, 7, 5, 12, 4]
            .into_iter()
            .enumerate()
            .map(|(id, length)| Part { id, length })
            .collect()
    }

    #[test]
    fn rate_cuts_can_fill_more_than_two_strips() {
        let parts = parts();
        let bins = pack(&parts, 13, 1, true);
        assert!(bins.len() > 2);
        assert!(bins.iter().all(|r| r.used <= 13));
        let mut ids = bins
            .iter()
            .flat_map(|r| r.parts.iter().map(|p| p.id))
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, (0..parts.len()).collect::<Vec<_>>());
    }

    #[test]
    fn reversing_one_strip_keeps_the_interface_edges_fixed() {
        let parts = parts();
        let rows = pairs(&parts, 1).remove(0);
        let frame = Frame {
            vertical: true,
            thickness: 6,
            pitch: 3,
            gap: 1,
            along: 3,
            across: 3,
        };
        for phase in 0..=3 {
            let p = frame.place(&rows, phase, 0);
            assert_eq!(p.size.0 - 2, 21);
            let mut sites = BTreeSet::new();
            for m in p.changes {
                assert!(matches!(m.code, 1 | 3));
                for i in 0..frame.thickness {
                    for j in 0..parts[m.id].length {
                        let at = m.at + P(i, j);
                        assert!(at.0 > 0 && at.0 < p.size.0 - 1 && at.inside(p.size));
                        assert!(sites.insert(at));
                    }
                }
            }
        }
    }
}
