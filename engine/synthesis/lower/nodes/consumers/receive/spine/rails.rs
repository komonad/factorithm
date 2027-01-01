//! Intersect inserter reach sets on both sides of a through belt. Each
//! segment owns its pickup tiles; the spans in between can travel below grade.
use super::*;
use crate::contacts::access::Site;

#[derive(Clone)]
pub(super) struct Rail {
    name: String,
    rate: f64,
    y: i32,
    taps: BTreeSet<i32>,
}

#[derive(Clone, Copy)]
struct Grip {
    site: Site,
    face: u8,
    kind: &'static str,
    paired: bool,
}

impl Grip {
    fn mirror(self) -> Self {
        let at = |p: P| P(p.0, -p.1);
        Self {
            site: Site {
                pivot: at(self.site.pivot),
                end: at(self.site.end),
            },
            face: (6 - self.face) % 4,
            ..self
        }
    }
    fn pair(self) -> impl Iterator<Item = Self> {
        std::iter::once(self).chain(self.paired.then(|| self.mirror()))
    }
    fn clear(self, b: &Board) -> bool {
        self.pair().all(|c| {
            [c.site.pivot, c.site.end]
                .iter()
                .all(|p| b.get(*p).is_none() && !b.reserved.contains(p))
        })
    }
}

fn arrangements(options: &[Vec<Grip>], path: &mut Vec<Grip>, out: &mut Vec<Vec<Grip>>) {
    let Some((first, rest)) = options.split_first() else {
        out.push(path.clone());
        return;
    };
    for &next in first {
        let tile = next.site.end;
        if path.iter().any(|g| {
            g.site.end.1 != tile.1
                || g.site.pivot == tile
                || g.site.pivot == next.site.pivot
                || g.site.end == next.site.pivot
        }) {
            continue;
        }
        path.push(next);
        arrangements(rest, path, out);
        path.pop();
    }
}

pub(super) fn place(
    b: &mut Board,
    allocation: &Allocation,
    policy: &Policy,
    ps: &[P],
    trial: usize,
) -> Option<Vec<Rail>> {
    let mut groups = BTreeMap::<(&str, bool, bool), Vec<(usize, f64)>>::new();
    for (i, unit) in allocation.units.iter().enumerate() {
        let p = ps[i];
        if p.1 < 0 {
            continue;
        }
        if allocation.outputs > 1
            && p.1 != 0
            && !ps.iter().enumerate().any(|(j, &q)| {
                q == P(p.0, -p.1)
                    && unit.step == allocation.units[j].step
                    && unit.feed == allocation.units[j].feed
            })
        {
            return None;
        }
        for (k, &rate) in &unit.feed {
            // A common supplier may need two pickups. Mirror one contact
            // and divide the load across two independently rated trunks.
            let parallel = unit.feed.len() > 1
                && ps
                    .iter()
                    .zip(&allocation.units)
                    .any(|(q, other)| q.1 != 0 && other.feed.contains_key(k));
            let twin = p.1 == 0 && (parallel || hands::pickup(&[(k, rate)], 1, policy).is_none());
            let amount = if twin { rate * 0.5 } else { rate };
            groups
                .entry((k, p.1 == 0 && !twin, twin))
                .or_default()
                .push((i, amount));
        }
    }
    let mut rails = Vec::new();
    for ((k, center, twin), parts) in groups {
        let paired = !center && (twin || allocation.outputs != 1);
        let rate = parts.iter().map(|v| v.1).sum::<f64>();
        if rate > data().belt_rate(k) + EPS || parts.len() > 3 {
            return None;
        }
        let mut offers = Vec::new();
        for (i, q) in parts {
            let hand = hands::pickup(&[(k, q)], 1, policy)?.hands[0].kind;
            let host = b.get(ps[i])?;
            let mut sites = Vec::new();
            for ((face, _), row) in data().inserters[hand].access(host, false) {
                for site in row {
                    if site.end.1 < 0
                        || twin && site.end.1 == 0
                        || center && site.end.1 != 0
                        || !center && site.pivot.1 <= 0
                    {
                        continue;
                    }
                    let grip = Grip {
                        site,
                        face,
                        kind: hand,
                        paired,
                    };
                    if grip.clear(b) {
                        sites.push(grip)
                    }
                }
            }
            offers.push(sites);
        }
        let mut sets = Vec::new();
        arrangements(&offers, &mut Vec::new(), &mut sets);
        sets.retain(|group| {
            !paired || group[0].site.end.1 != 0 || 2. * rate <= data().belt_rate(k) + EPS
        });
        sets.sort_by_key(|group| {
            let xs = group.iter().map(|g| g.site.end.0);
            let span = xs.clone().max().unwrap() - xs.min().unwrap();
            let y = group[0].site.end.1;
            let parity = group.iter().filter(|g| g.face % 2 == 1).count() as i32;
            (span * 3 + y, parity)
        });
        let pick = sets.get((trial / 2) % sets.len().clamp(1, 3))?;
        let y = pick[0].site.end.1;
        let mut taps = BTreeSet::new();
        for c in pick {
            taps.insert(c.site.end.0);
            for grip in c.pair() {
                let p = grip.site.pivot;
                let id = b.add(grip.kind, p, grip.face, json!({})).ok()?;
                let stroke = b.entities[id].stroke()?;
                if stroke.pickup.tile != grip.site.end || b.get(stroke.drop.tile).is_none() {
                    return None;
                }
                b.tag(p, k);
                b.reserved.insert(grip.site.end);
            }
        }
        if y == 0 {
            rails.push(Rail {
                name: k.into(),
                rate: if paired { 2. * rate } else { rate },
                y,
                taps,
            });
        } else {
            rails.push(Rail {
                name: k.into(),
                rate,
                y,
                taps: taps.clone(),
            });
            if paired {
                rails.push(Rail {
                    name: k.into(),
                    rate,
                    y: -y,
                    taps,
                });
            }
        }
    }
    let mut merged = Vec::<Rail>::new();
    for r in rails {
        if let Some(prior) = merged.iter_mut().find(|a| a.name == r.name && a.y == r.y) {
            prior.rate += r.rate;
            if prior.rate > data().belt_rate(&r.name) + EPS {
                return None;
            }
            prior.taps.extend(r.taps);
        } else {
            merged.push(r)
        }
    }
    Some(merged)
}

pub(super) fn extend(
    group: &mut Block,
    rails: &[Rail],
    series: Series,
    trial: usize,
    parallel: bool,
) -> Option<()> {
    let low = group.cell.board.bounds().0 .0;
    let copies = series.count;
    for r in rails {
        let cap = data().belt_rate(&r.name);
        let count = ((cap + EPS) / r.rate).floor().min(copies as f64) as usize;
        if count == 0 {
            return None;
        }
        if parallel && count < copies && r.y != 0 {
            bundle(group, r, series, count, low, trial)?;
            continue;
        }
        for i in (0..copies).step_by(count) {
            let end = copies.min(i + count);
            let taps = (i..end)
                .flat_map(|j| r.taps.iter().map(move |&x| series.x(j, x)))
                .collect::<BTreeSet<_>>();
            let b = &mut group.cell.board;
            for &x in &taps {
                b.reserved.remove(&P(x, r.y));
            }
            let first = *taps.first()?;
            let origin = if i == 0 && !trial.is_multiple_of(3) {
                low
            } else {
                (low + series.x(i, 0))
                    .min(first)
                    .max(first - crate::inserters::tiers().primary().reach())
            };
            let mut chosen = None;
            for x in origin..=first {
                let before = P(x - 1, r.y);
                if b.get(before).is_some() || b.reserved.contains(&before) {
                    continue;
                }
                if let Some(pin) = rows::trunk::run(b, &r.name, r.y, x, &taps) {
                    chosen = Some(pin);
                    break;
                }
            }
            let amount = r.rate * (end - i) as f64;
            group.inlet(&r.name, amount, chosen?, amount > cap / 2. + EPS);
        }
    }
    Some(())
}

/// Each span releases its lane after the last tap. A later span can then
/// enter from a parallel run through a single transverse connection.
fn bundle(
    group: &mut Block,
    r: &Rail,
    series: Series,
    count: usize,
    low: i32,
    phase: usize,
) -> Option<()> {
    let copies = series.count;
    let cap = data().belt_rate(&r.name);
    let direction = if r.y > 0 { S } else { N };
    let mut last = None::<i32>;
    let depth = copies.div_ceil(count);
    if depth > r.y.unsigned_abs() as usize {
        return None;
    }
    for (i, first) in (0..copies).step_by(count).enumerate() {
        let end = copies.min(first + count);
        let taps = (first..end)
            .flat_map(|j| r.taps.iter().map(move |&x| series.x(j, x)))
            .collect::<BTreeSet<_>>();
        let b = &mut group.cell.board;
        for &x in &taps {
            b.reserved.remove(&P(x, r.y));
        }
        let pin = if let Some(stop) = last {
            let separation = if (phase / 6) % 2 == 1 {
                r.y.abs() - i as i32
            } else {
                i as i32
            };
            let a = P(low, r.y).step(direction ^ 2, separation);
            let limit = *taps.first()?;
            let mut places = (stop + 2..limit).collect::<Vec<i32>>();
            places.sort_by_key(|&x| match phase % 3 {
                0 => x,
                1 => (x * 2 - stop - limit).abs(),
                _ => -x,
            });
            let mut chosen = None;
            for x in places {
                let from = P(x, a.1);
                if (0..=separation).any(|k| {
                    let p = from.step(direction, k);
                    b.get(p).is_some() || b.reserved.contains(&p)
                }) {
                    continue;
                }
                let mut trial = b.clone();
                let Some(pin) =
                    rows::trunk::run(&mut trial, &r.name, a.1, a.0, &BTreeSet::from([x - 1]))
                else {
                    continue;
                };
                trial.reserved.remove(&from);
                for k in 0..separation {
                    let p = from.step(direction, k);
                    trial.belt(p, direction).ok()?;
                    trial.tag(p, &r.name);
                }
                let bend = P(x, r.y);
                trial.belt(bend, E).ok()?;
                trial.tag(bend, &r.name);
                if rows::trunk::run(&mut trial, &r.name, r.y, x + 1, &taps).is_none() {
                    continue;
                }
                *b = trial;
                chosen = Some(pin);
                break;
            }
            chosen?
        } else {
            rows::trunk::run(b, &r.name, r.y, low, &taps)?
        };
        let amount = r.rate * (end - first) as f64;
        group.inlet(&r.name, amount, pin, amount > cap / 2. + EPS);
        last = taps.last().copied();
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::upstream::Unit;

    #[test]
    fn paired_grips_split_a_common_pickup_across_two_trunks() {
        let job = Job::parse(include_str!(
            "../../../../../../../examples/facilities/orbital-metallurgy.json"
        ))
        .unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let policy = Policy::new(&job, 0).unwrap();
        let item = "tungsten-ore";
        let mut board = Board::default();
        let p = P(0, 0);
        board.add("assembling-machine-3", p, N, json!({})).unwrap();
        let a = Allocation {
            outputs: 1,
            edges: Vec::new(),
            units: vec![Unit {
                step: 0,
                work: 48.,
                item: "tungsten-carbide".into(),
                rate: 96.,
                feed: Rates::from([(item.to_string(), 96.)]),
                fluids: Rates::new(),
            }],
        };
        let rails = job
            .inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    crate::inserters::dispatch(&job, &plan, || {
                        assert!(hands::pickup(&[(item, 96.)], 1, &policy).is_none());
                        Ok(place(&mut board, &a, &policy, &[p], 0).unwrap())
                    })
                })
            })
            .unwrap();
        assert_eq!(rails.len(), 2);
        assert_eq!(rails[0].y, -rails[1].y);
        assert_ne!(rails[0].y, 0);
        assert_eq!(rails[0].rate + rails[1].rate, 96.);
        let hands = board
            .entities
            .iter()
            .filter_map(Entity::stroke)
            .collect::<Vec<_>>();
        assert_eq!(hands.len(), 2);
        assert!(hands
            .iter()
            .all(|s| board.get(s.drop.tile).unwrap().pos == p));
    }
}
