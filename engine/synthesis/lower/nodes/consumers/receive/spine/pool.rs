//! Pool an intermediate across repeats. The first consumer pair keeps
//! its direct hands. The other pairs draw from two short parallel runs.
use super::*;

pub(super) struct Pool {
    follower: Block,
    sizes: Vec<usize>,
    step: usize,
    input: String,
    output: String,
    feed: f64,
    grips: [i32; 2],
    runs: Vec<(P, P)>,
}

impl Pool {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        unit: &mut Block,
        plan: &Plan,
        policy: &Policy,
        chain: &Chain,
        ps: &[P],
        copies: usize,
        phase: usize,
    ) -> Option<Self> {
        let id = chain.hub?;
        let hub = &chain.graph.units[id];
        let p = ps[id];
        let op = &plan.processes[hub.step];
        let (input, &feed) = hub.feed.first_key_value()?;
        if hub.feed.len() != 1 || hub.rate <= EPS || copies < 2 || feed <= EPS {
            return None;
        }
        let edges = chain
            .graph
            .edges
            .iter()
            .filter(|e| e.src == id)
            .collect::<Vec<_>>();
        let outputs = chain.graph.outputs;
        if edges.len() != outputs
            || edges
                .iter()
                .any(|e| (e.rate * outputs as f64 - hub.rate).abs() > EPS)
        {
            return None;
        }
        let item = &hub.item;
        let half = hub.rate / outputs as f64;
        let max = (2..=copies).rev().find(|&n| {
            let extra = half * (n - 1) as f64;
            feed * n as f64 <= data().belt_rate(input) + EPS
                && hub.work * n as f64 * policy.margin <= op.capacity(policy.towers) + EPS
                && extra <= data().belt_rate(item) / 2. + EPS
                && hands::pickup(&[(input, feed * n as f64)], 2, policy).is_some()
                && hands::choose("extract", &[(item, extra)], 1, policy).is_some()
        })?;
        let groups = copies.div_ceil(max);
        let sizes = (0..groups)
            .map(|i| (copies + groups - 1 - i) / groups)
            .collect::<Vec<_>>();
        let most = sizes[0];
        let mut follower = unit.clone();
        let b = &mut unit.cell.board;
        let c = &mut follower.cell.board;
        let r = b.get(p)?.size.0 / 2;
        let mut grips = [0; 2];
        let intake = hands::pickup(&[(input, feed * most as f64 / 2.)], 1, policy)?;
        for (i, d) in [W, E].into_iter().enumerate() {
            let hand = p.step(d, r + 1);
            let tap = hand.step(d, 1);
            if !reserve(b, tap) {
                return None;
            }
            hands::place(b, &[hand], d ^ 2, &intake, &[input])?;
            grips[i] = tap.0;
        }
        let mut runs = Vec::new();
        for edge in edges {
            let dest = ps[edge.dst];
            let mut arms = c.entities.iter().filter_map(|e| {
                let s = e.stroke()?;
                (c.get(s.pickup.tile)?.pos == p && c.get(s.drop.tile)?.pos == dest).then_some((
                    e.pos,
                    e.d,
                    s.pickup.tile,
                ))
            });
            let (pivot, d, tap) = arms.next()?;
            if arms.next().is_some() || tap.1 == p.1 || (tap.1 - p.1).abs() != r {
                return None;
            }
            // Direct insertion and a belt outlet may need the same face.
            // Search the remaining edge for the closest free output contact.
            let side = (tap.1 - p.1).signum();
            let start = (1..=r)
                .rev()
                .map(|distance| P(grips[1], p.1 + distance * side))
                .find(|&q| {
                    let hand = q.step(W, 1);
                    b.get(hand).is_none()
                        && !b.reserved.contains(&hand)
                        && b.get(q).is_none()
                        && !b.reserved.contains(&q)
                })?;
            reserve(b, start).then_some(())?;
            hands::transfer(
                b,
                &[start.step(W, 1)],
                E,
                item,
                half * (most - 1) as f64,
                policy,
                Some(plan),
            )?;
            let arm = hands::pickup(&[(item, half)], 1, policy)?;
            c.remove_unwired(&BTreeSet::from([pivot]));
            hands::place(c, &[pivot], d ^ 2, &arm, &[item])?;
            c.reserved.insert(tap);
            runs.push((start, tap));
        }
        if runs.len() == 2 && runs[0].0 .1 == runs[1].0 .1 {
            return None;
        }
        c.remove_unwired(&BTreeSet::from([p]));
        follower.cell.services.retain(|s| s.step != hub.step);
        let service = unit.cell.services.iter_mut().find(|s| s.step == hub.step)?;
        service.required *= most as f64;
        sockets(b, plan, chain, ps, phase)?;
        sockets(c, plan, chain, ps, phase)?;
        Some(Self {
            follower: follower.finish().ok()?,
            sizes,
            step: hub.step,
            input: input.clone(),
            output: item.clone(),
            feed,
            grips,
            runs,
        })
    }

    pub(super) fn member(&self, lead: &Block, index: usize) -> Block {
        let mut at = 0;
        for &size in &self.sizes {
            if index == at {
                let mut cell = lead.clone();
                for s in &mut cell.cell.services {
                    if s.step == self.step {
                        s.required *= size as f64 / self.sizes[0] as f64;
                    }
                }
                return cell;
            }
            at += size;
        }
        self.follower.clone()
    }

    pub(super) fn distribute(&self, group: &mut Block, series: Series) -> Option<()> {
        let mut offset = 0;
        let b = &mut group.cell.board;
        for &n in &self.sizes {
            let x = series.x(offset, 0);
            for &(start, tap) in &self.runs {
                let y = start.1;
                let first = x + start.0;
                let taps = std::iter::once(first)
                    .chain((1..n).map(|j| series.x(offset + j, tap.0)))
                    .collect::<BTreeSet<_>>();
                b.reserved.remove(&P(first, y));
                for &at in taps.iter().filter(|&&x| x != first) {
                    b.reserved.remove(&P(at, tap.1));
                }
                if y == tap.1 || n == 1 {
                    rows::trunk::run(b, &self.output, y, first, &taps)?;
                } else {
                    let mut targets = taps;
                    targets.remove(&first);
                    cross(b, &self.output, P(first, y), tap.1, &targets)?;
                }
            }
            offset += n;
        }
        Some(())
    }

    pub(super) fn connect(
        &self,
        group: &mut Block,
        series: Series,
        header: Option<&(String, BTreeSet<i32>)>,
    ) -> Option<()> {
        if series.axis.is_none() {
            self.distribute(group, series)?;
        }
        let b = &mut group.cell.board;
        let mut offset = 0;
        let mut groups = Vec::new();
        for &n in &self.sizes {
            let points = self.grips.map(|dx| series.x(offset, dx));
            groups.push((points, n));
            if let Some(end) = series.axis {
                groups.push((points.map(|x| end - x), n));
            }
            offset += n;
        }
        if offset != series.first_half() {
            return None;
        }
        groups.sort_by_key(|(xy, _)| xy[0].min(xy[1]));
        let cap = data().belt_rate(&self.input);
        let per_track = ((cap + EPS) / self.feed).floor() as usize;
        let ends = breaks(&groups, per_track)?;
        for &(points, _) in &groups {
            for x in points {
                b.reserved.remove(&P(x, 0));
            }
        }
        if ends.len() > 1 {
            let mut begin = 0;
            let mut inputs = Vec::new();
            for end in ends {
                let part = &groups[begin..end];
                let taps = part
                    .iter()
                    .flat_map(|&(pair, _)| pair)
                    .collect::<BTreeSet<_>>();
                let first = *taps.first()?;
                let before = P(first - 1, 0);
                if b.get(before).is_some() || b.reserved.contains(&before) {
                    return None;
                }
                let pin = rows::trunk::run(b, &self.input, 0, first, &taps)?;
                let q = self.feed * part.iter().map(|(_, n)| n).sum::<usize>() as f64;
                inputs.push((pin, q));
                begin = end;
            }
            for (pin, q) in inputs {
                group.inlet(&self.input, q, pin, q > cap / 2. + EPS);
            }
            return Some(());
        }
        let inlet_taps = groups
            .into_iter()
            .flat_map(|(pair, _)| pair)
            .collect::<BTreeSet<_>>();
        let pin = if let Some((fluid, taps)) = header {
            let mut staged = b.clone();
            if let Some(start) =
                rows::trunk::parallel(&mut staged, &self.input, &inlet_taps, fluid, taps, 0)
            {
                *b = staged;
                start
            } else {
                rows::trunk::run(b, &self.input, 0, *inlet_taps.first()?, &inlet_taps)?
            }
        } else {
            rows::trunk::run(b, &self.input, 0, *inlet_taps.first()?, &inlet_taps)?
        };
        let q = self.feed * series.count as f64;
        if q > data().belt_rate(&self.input) + EPS {
            return None;
        }
        group.inlet(
            &self.input,
            q,
            pin,
            q > data().belt_rate(&self.input) / 2. + EPS,
        );
        Some(())
    }
}

/// A supplier takes both grips from one belt. Minimize the number of
/// contiguous spans, then balance their loads to leave routing headroom.
fn breaks(groups: &[([i32; 2], usize)], capacity: usize) -> Option<Vec<usize>> {
    let widths = groups.iter().map(|pair| pair.1).collect::<Vec<_>>();
    crate::synthesis::spans::cuts(&widths, 0, capacity)
}

fn reserve(b: &mut Board, p: P) -> bool {
    b.get(p).is_none() && b.reserved.insert(p)
}

/// The first column unloads at the free edge of a shared producer. The
/// following columns keep their pickup arms. Change rows in the clear
/// interval before their first pickup, allowing tunnels on either side.
fn cross(b: &mut Board, item: &str, start: P, y: i32, taps: &BTreeSet<i32>) -> Option<()> {
    let end = *taps.first()?;
    let d = if y > start.1 { S } else { N };
    let span = (y - start.1).abs();
    for x in (start.0 + 1..=end).rev() {
        let bend = P(x, start.1);
        if (0..=span).any(|i| {
            let p = bend.step(d, i);
            b.get(p).is_some() || b.reserved.contains(&p)
        }) {
            continue;
        }
        let mut trial = b.clone();
        if rows::trunk::run(
            &mut trial,
            item,
            start.1,
            start.0,
            &BTreeSet::from([start.0, x - 1]),
        )
        .is_none()
        {
            continue;
        }
        trial.reserved.remove(&bend);
        for i in 0..span {
            let p = bend.step(d, i);
            trial.belt(p, d).ok()?;
            trial.tag(p, item);
        }
        trial.belt(P(x, y), E).ok()?;
        trial.tag(P(x, y), item);
        if x < *taps.last()? && rows::trunk::run(&mut trial, item, y, x + 1, taps).is_none() {
            continue;
        }
        *b = trial;
        return Some(());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contiguous_suppliers_keep_grips_together_and_balance_mirrored_load() {
        let groups = [3, 2, 2, 3].map(|n| ([0, 0], n));
        assert_eq!(breaks(&groups, 10).unwrap(), [4]);
        assert_eq!(breaks(&groups, 7).unwrap(), [2, 4]);
        assert_eq!(breaks(&groups, 4).unwrap(), [1, 3, 4]);
        assert_eq!(breaks(&groups, 2), None);
    }
}
